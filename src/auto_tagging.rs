//! Tags the pictures that wait in the library, in the background: see
//! `library/queue.rs` for which those are.
//!
//! One thread takes them in turn: those the user asked for, then those in the
//! grid now, then the rest. A second reads and shrinks the next picture while
//! the tagger works on this one, and the tagger itself is another process (see
//! [`crate::autotag`]). What it finds is written a few pictures at a time, so
//! that stopping loses at most the last few.
//!
//! It waits while thumbnails that are on screen are being made.

mod queue;
mod reader;
#[cfg(test)]
mod tests;
mod threshold;

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::autotag::{Device, Model, Prepared, Runner, Scores};
use crate::library::{FolderId, Library, PictureId, Records, Result, TaggerResult, TaggingRun};
use crate::messages::{Message, Of};
use crate::number::grouped;
use crate::searcher::Changes;
use crate::settings::NORMAL;
use crate::taggers::{Store, Tagger as Offered};
use crate::tagging::pictures_in;

use queue::Queue;
use reader::{Job, Reader, Unread};
use threshold::adjusted;

/// Results are written after this many pictures, or this long after the last
/// time, whichever comes first.
const BATCH: usize = 8;
const BATCH_AGE: Duration = Duration::from_secs(1);
/// The longest it waits for the grid before it tags a picture anyway.
const HELD: Duration = Duration::from_secs(5);
/// The tagger has failed this many pictures in a row: something is wrong with
/// it, not with them.
const FAILURES: u32 = 3;
/// How many of the last pictures the time left is judged by, and how few are
/// too few.
const TIMED: usize = 20;
const TOO_FEW: usize = 3;
/// How soon the window shows news.
const NEWS: Duration = Duration::from_millis(200);
/// While it tags, the pictures still to tag are counted this often.
const COUNT_AGE: Duration = Duration::from_secs(1);

/// Runs the tagger on one picture. An error is the tagger's.
pub type Tag = Box<dyn FnMut(&Prepared) -> std::result::Result<Scores, String>>;
/// Gets a tagger ready.
pub type Start = Box<dyn FnMut(&Arc<Model>) -> std::result::Result<Tag, String> + Send>;

/// The tagger in a process of its own. `processor` is told whether it had to
/// run without the graphics card.
fn run_in_a_process(processor: Arc<AtomicBool>) -> Start {
    Box::new(move |model| {
        let runner = Runner::new(Arc::clone(model))
            .map_err(|error| format!("the tagger could not be started: {error}"))?;
        let processor = Arc::clone(&processor);
        Ok(Box::new(move |picture| {
            let scores = runner.tag(picture);
            processor.store(
                runner.device() == Some(Device::Processor),
                Ordering::Relaxed,
            );
            scores
        }))
    })
}

enum Command {
    Use {
        folder: Option<PathBuf>,
        threshold: u8,
        apply: bool,
    },
    Threshold(u8),
    Delete(Store, &'static Offered),
    Forget(PathBuf),
    Lend(bool),
    Changed,
    Finish,
    RetagAll,
    Ask(Vec<PictureId>),
    SetFolder(FolderId, bool),
    OnScreen(Vec<PathBuf>),
    Hold(bool),
    Pause(bool),
    Resume,
    Stop,
    Close,
}

/// What a tagger that was asked to be deleted came to: why it could not be, if
/// it could not.
pub type Deleted = (&'static Offered, Option<String>);

/// How far the run that is going on has got.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub retagging: bool,
    /// The tagger failed too often, and waits to be told to go on.
    pub failed: bool,
    /// Unknown until a few pictures have been timed.
    pub left: Option<Duration>,
    /// How many that the user chose during a pause wait. It does not hold
    /// them.
    pub chosen: usize,
}

impl Progress {
    /// Whether the button beside it says "Pause", and not "Resume": it pauses,
    /// or during a pause holds what was chosen since.
    pub fn pauses(&self, paused: bool) -> bool {
        !self.failed && (!paused || self.chosen > 0)
    }

    /// What the bottom bar says.
    pub fn text(&self, paused: bool) -> String {
        let name = if self.retagging {
            "retagging"
        } else {
            "tagging"
        };
        let count = format!("{} of {}", grouped(self.done), grouped(self.total));
        if self.failed {
            format!("{name} failed, {count}")
        } else if paused && self.chosen > 0 {
            let chosen = grouped(self.chosen);
            if self.total - self.done > self.chosen {
                format!("tagging {chosen} you chose, the rest paused")
            } else {
                format!("tagging {chosen} you chose")
            }
        } else if paused {
            format!("{name} paused, {count}")
        } else if let Some(left) = self.left {
            format!("{name} {count}, about {} left", duration(left))
        } else {
            format!("{name} {count}")
        }
    }
}

/// In minutes, and hours when there are any.
fn duration(left: Duration) -> String {
    let minutes = left.as_secs().div_ceil(60).max(1);
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{} hr", grouped(hours as usize)),
        (hours, minutes) => format!("{} hr {minutes} min", grouped(hours as usize)),
    }
}

/// What the thread has for the window.
#[derive(Default)]
struct News {
    progress: Option<Progress>,
    /// Tags have been written since this was last taken.
    written: bool,
    notices: Vec<String>,
    /// How many pictures in folders that are on no tagger has looked at.
    untagged: Option<usize>,
    /// The folders whose new pictures are not to be tagged.
    folders_off: Vec<FolderId>,
    /// How far a new threshold has got through what was tagged before.
    applying: Option<(usize, usize)>,
    /// The taggers' folders and thresholds that have been applied to all.
    applied: Vec<(PathBuf, u8)>,
    deleted: Vec<Deleted>,
}

fn lock(news: &Mutex<News>) -> MutexGuard<'_, News> {
    // Only ever replaced a field at a time, so it stays usable.
    news.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// The window's end of the background tagging.
pub struct AutoTagging {
    commands: Sender<Command>,
    news: Arc<Mutex<News>>,
    #[cfg(test)]
    thread: Option<JoinHandle<()>>,
    /// What the thread was last told, so as not to tell it every frame.
    held: bool,
    lent: bool,
    on_screen: Vec<PathBuf>,
    /// The news, as of the last [`Self::update`].
    progress: Option<Progress>,
    notices: Vec<String>,
    untagged: Option<usize>,
    folders_off: Vec<FolderId>,
    applying: Option<(usize, usize)>,
    applied: Vec<(PathBuf, u8)>,
    deleted: Vec<Deleted>,
    /// Set while the tagger runs on the processor.
    processor: Arc<AtomicBool>,
}

impl AutoTagging {
    /// Tags the pictures of the library in `file`, and tells `changes` of what
    /// it writes. It does nothing until it has a tagger
    /// ([`Self::use_tagger`]) and has heard that the library is there
    /// ([`Self::library_changed`]).
    pub fn start(file: PathBuf, changes: Changes, ctx: &egui::Context) -> Self {
        let ctx = ctx.clone();
        let wake = move || ctx.request_repaint_after(NEWS);
        let processor = Arc::new(AtomicBool::new(false));
        let start = run_in_a_process(Arc::clone(&processor));
        let mut tagging = Self::with(file, changes, wake, start);
        tagging.processor = processor;
        tagging
    }

    fn with(
        file: PathBuf,
        changes: Changes,
        wake: impl Fn() + Send + 'static,
        start: Start,
    ) -> Self {
        let (commands, received) = mpsc::channel();
        let news = Arc::new(Mutex::new(News::default()));
        let theirs = Arc::clone(&news);
        let thread: JoinHandle<()> = thread::Builder::new()
            .name("auto tagging".to_owned())
            .spawn(move || Worker::new(file, changes, theirs, Box::new(wake), start).run(&received))
            .expect("the system can start a thread");
        #[cfg(not(test))]
        drop(thread);
        Self {
            commands,
            news,
            #[cfg(test)]
            thread: Some(thread),
            held: false,
            lent: false,
            on_screen: Vec::new(),
            progress: None,
            notices: Vec::new(),
            untagged: None,
            folders_off: Vec::new(),
            applying: None,
            applied: Vec::new(),
            deleted: Vec::new(),
            processor: Arc::default(),
        }
    }

    /// The tagger in `folder` from now on, or none, with the slider at
    /// `threshold`. With `apply`, the tags it gave before are chosen again with
    /// that.
    pub fn use_tagger(&self, folder: Option<PathBuf>, threshold: u8, apply: bool) {
        self.processor.store(false, Ordering::Relaxed);
        self.send(Command::Use {
            folder,
            threshold,
            apply,
        });
    }

    /// Moves the slider of the tagger in use, for what it tags from now on and
    /// all that it has tagged.
    pub fn set_threshold(&self, threshold: u8) {
        self.send(Command::Threshold(threshold));
    }

    /// Deletes a downloaded tagger from `store`, once it is not running. If it
    /// is the one in use, the run that is going on ends.
    pub fn delete(&self, store: Store, tagger: &'static Offered) {
        self.send(Command::Delete(store, tagger));
    }

    /// The tagger in `folder` is about to be removed. If it is the one in use,
    /// the run that is going on ends.
    pub fn forget(&self, folder: PathBuf) {
        self.send(Command::Forget(folder));
    }

    /// While `lent`, the graphics card is left to someone else: no picture is
    /// tagged, and the tagger's process is stopped.
    pub fn lend(&mut self, lent: bool) {
        if self.lent != lent {
            self.lent = lent;
            self.send(Command::Lend(lent));
        }
    }

    /// Pictures or their files may have been added or changed.
    pub fn library_changed(&self) {
        self.send(Command::Changed);
    }

    /// "Finish tagging": the pictures in folders that are on that no tagger
    /// has looked at.
    pub fn finish(&self) {
        self.send(Command::Finish);
    }

    /// "Retag all pictures".
    pub fn retag_all(&self) {
        self.send(Command::RetagAll);
    }

    /// Tags these pictures first, also ones tagged before. During a pause they
    /// are tagged all the same, until it is paused again.
    pub fn ask(&self, pictures: Vec<PictureId>) {
        self.send(Command::Ask(pictures));
    }

    /// "Tag new pictures automatically", of one folder.
    pub fn set_folder(&mut self, folder: FolderId, on: bool) {
        // Shown at once, though the thread may be busy.
        self.folders_off.retain(|&off| off != folder);
        if !on {
            self.folders_off.push(folder);
        }
        self.send(Command::SetFolder(folder, on));
    }

    /// The files in the grid now, or the one shown large. Theirs come before
    /// the rest.
    pub fn on_screen<'a>(&mut self, files: impl Iterator<Item = &'a PathBuf> + Clone) {
        if !files.clone().eq(self.on_screen.iter()) {
            self.on_screen = files.cloned().collect();
            self.send(Command::OnScreen(self.on_screen.clone()));
        }
    }

    /// Whether to wait, because what is on screen is still being made.
    pub fn hold(&mut self, held: bool) {
        if self.held != held {
            self.held = held;
            self.send(Command::Hold(held));
        }
    }

    pub fn pause(&self, paused: bool) {
        self.send(Command::Pause(paused));
    }

    /// Goes on after the tagger failed too often.
    pub fn resume(&self) {
        self.send(Command::Resume);
    }

    /// "Stop": gives up the run that is going on, and ends a pause. What is
    /// tagged stays.
    pub fn stop(&mut self) {
        // The run is not to be shown meanwhile, as if it went on.
        self.progress = None;
        lock(&self.news).progress = None;
        self.send(Command::Stop);
    }

    /// Call once a frame. Returns whether tags have been written.
    pub fn update(&mut self) -> bool {
        let mut news = lock(&self.news);
        self.progress = news.progress;
        self.untagged = news.untagged;
        self.folders_off.clone_from(&news.folders_off);
        self.applying = news.applying;
        self.applied.append(&mut news.applied);
        self.deleted.append(&mut news.deleted);
        for notice in news.notices.drain(..) {
            if !self.notices.contains(&notice) {
                self.notices.push(notice);
            }
        }
        std::mem::take(&mut news.written)
    }

    pub fn progress(&self) -> Option<Progress> {
        self.progress
    }

    /// How many pictures in folders that are on no tagger has looked at.
    /// `None` until the library has been read.
    pub fn untagged(&self) -> Option<usize> {
        self.untagged
    }

    /// The folders with "Tag new pictures automatically" off.
    pub fn folders_off(&self) -> &[FolderId] {
        &self.folders_off
    }

    /// How far a new threshold has got through what was tagged before.
    pub fn applying(&self) -> Option<(usize, usize)> {
        self.applying
    }

    /// The thresholds that have been applied to all since the last call, with
    /// their taggers' folders.
    pub fn take_applied(&mut self) -> Vec<(PathBuf, u8)> {
        std::mem::take(&mut self.applied)
    }

    /// The taggers deleted since the last call.
    pub fn take_deleted(&mut self) -> Vec<Deleted> {
        std::mem::take(&mut self.deleted)
    }

    /// Whether the tagger could not use the graphics card.
    pub fn on_processor(&self) -> bool {
        self.processor.load(Ordering::Relaxed)
    }

    /// What could not be done and is not yet dismissed.
    pub fn notices(&self) -> &[String] {
        &self.notices
    }

    /// What could not be done, for the card, until it is dismissed.
    pub fn messages(&self, messages: &mut Vec<Message>) {
        let notices = self.notices.iter().enumerate();
        messages.extend(notices.map(|(place, text)| Message::Notice {
            text: text.clone(),
            problem: true,
            of: Of::Tagging,
            place,
        }));
    }

    pub fn dismiss(&mut self, notice: usize) {
        if notice < self.notices.len() {
            self.notices.remove(notice);
        }
    }

    fn send(&self, command: Command) {
        // The thread is only gone when the app is closing.
        let _ = self.commands.send(command);
    }

    /// Stops the thread and waits for it, as closing the app does without
    /// waiting.
    #[cfg(test)]
    fn close(mut self) {
        let thread = self.thread.take();
        drop(self);
        if let Some(thread) = thread {
            thread.join().unwrap();
        }
    }
}

impl Drop for AutoTagging {
    fn drop(&mut self) {
        self.send(Command::Close);
    }
}

/// The tagger in use.
struct Tagger {
    model: Arc<Model>,
    /// `None` until the first picture.
    tag: Option<Tag>,
}

/// Results not yet written.
#[derive(Default)]
struct Batch {
    results: Vec<TaggerResult>,
    unreadable: Vec<PictureId>,
}

impl Batch {
    fn len(&self) -> usize {
        self.results.len() + self.unreadable.len()
    }
}

struct Worker {
    file: PathBuf,
    /// Opened once there is something to do.
    library: Option<Library>,
    changes: Changes,
    news: Arc<Mutex<News>>,
    wake: Box<dyn Fn() + Send>,
    start: Start,
    tagger: Option<Tagger>,
    reader: Reader,
    /// The picture being read.
    reading: Option<PictureId>,
    queue: Queue,
    batch: Batch,
    written: Instant,
    run_so_far: TaggingRun,
    /// The pictures counted as done in this run, since the app started, so
    /// that one chosen again is not in the total twice.
    counted_done: HashSet<PictureId>,
    /// The files on screen, and whether they are still to be looked up.
    on_screen: Vec<PathBuf>,
    scrolled: bool,
    paused: bool,
    /// Someone else is running a tagger.
    lent: bool,
    held: Option<Instant>,
    /// Nothing is tagged until told to go on.
    failed: bool,
    failures: u32,
    /// Pictures of this run that could not be read.
    unreadable: usize,
    /// How long each of the last pictures took, and when the last was done.
    times: VecDeque<Duration>,
    last: Option<Instant>,
    /// The queue is to be read again.
    stale: bool,
    closing: bool,
    /// Where the slider of the tagger in use is.
    threshold: u8,
    /// The tags it gave before are to be chosen again.
    apply_due: bool,
    /// Commands that came while that was being done.
    pending: VecDeque<Command>,
    untagged: Option<usize>,
    folders_off: Vec<FolderId>,
    counted: Instant,
}

impl Worker {
    fn new(
        file: PathBuf,
        changes: Changes,
        news: Arc<Mutex<News>>,
        wake: Box<dyn Fn() + Send>,
        start: Start,
    ) -> Self {
        Self {
            file,
            library: None,
            changes,
            news,
            wake,
            start,
            tagger: None,
            reader: Reader::start(),
            reading: None,
            queue: Queue::default(),
            batch: Batch::default(),
            written: Instant::now(),
            run_so_far: TaggingRun::default(),
            counted_done: HashSet::new(),
            on_screen: Vec::new(),
            scrolled: false,
            paused: false,
            lent: false,
            held: None,
            failed: false,
            failures: 0,
            unreadable: 0,
            times: VecDeque::new(),
            last: None,
            stale: false,
            closing: false,
            threshold: NORMAL,
            apply_due: false,
            pending: VecDeque::new(),
            untagged: None,
            folders_off: Vec::new(),
            counted: Instant::now(),
        }
    }

    fn run(mut self, commands: &Receiver<Command>) {
        loop {
            while let Some(command) = self
                .pending
                .pop_front()
                .or_else(|| commands.try_recv().ok())
            {
                self.take(command);
            }
            if self.closing {
                break;
            }
            if self.stale {
                let read = self.reload();
                self.check(read);
            }
            // Once, however far the grid has scrolled meanwhile.
            if std::mem::take(&mut self.scrolled) {
                let found = self.find_on_screen();
                self.check(found);
            }
            if self.apply_due && self.library.is_some() {
                self.apply(commands);
                continue;
            }
            let able = self.able();
            let wait = self.held.map(|since| HELD.saturating_sub(since.elapsed()));
            if able && wait.is_none_or(|wait| wait.is_zero()) {
                // One picture each time it has waited long enough.
                self.held = self.held.map(|_| Instant::now());
                let done = self.step();
                self.check(done);
                if self.batch.len() >= BATCH || self.written.elapsed() >= BATCH_AGE {
                    let written = self.write();
                    self.check(written);
                    if self.counted.elapsed() >= COUNT_AGE {
                        let counted = self.count();
                        self.check(counted);
                    }
                }
                self.publish();
                continue;
            }
            let written = self.write();
            self.check(written);
            let ended = self.end_run();
            self.check(ended);
            self.publish();
            self.last = None;
            let command = match wait {
                Some(wait) if able => commands.recv_timeout(wait),
                _ => commands.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match command {
                Ok(command) => self.take(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        let written = self.write();
        self.check(written);
    }

    /// Whether there is a picture that could be tagged now.
    fn able(&self) -> bool {
        let waits = if self.paused {
            self.queue.chosen() > 0
        } else {
            !self.queue.is_empty()
        };
        self.tagger.is_some() && !self.lent && !self.failed && waits
    }

    fn take(&mut self, command: Command) {
        match command {
            Command::Use {
                folder,
                threshold,
                apply,
            } => {
                self.use_tagger(folder.as_deref());
                self.threshold = threshold;
                self.apply_due = apply && self.tagger.is_some();
            }
            Command::Threshold(threshold) => {
                // With the threshold they were tagged by, before it changes.
                let written = self.write();
                self.check(written);
                self.threshold = threshold;
                self.apply_due = self.tagger.is_some();
            }
            Command::Delete(store, tagger) => self.delete(&store, tagger),
            Command::Forget(folder) => self.forget(&folder),
            Command::Lend(lent) => {
                self.lent = lent;
                if let Some(tagger) = &mut self.tagger {
                    tagger.tag = None;
                }
            }
            Command::Changed => {
                // Also what could not be opened before.
                self.queue.try_again();
                self.stale = true;
                if self.library.is_none() {
                    match Library::open(&self.file) {
                        Ok(library) => self.library = Some(library),
                        Err(error) => self.fail(&error.to_string()),
                    }
                }
            }
            Command::Finish => self.change(|library| library.edit(|edit| edit.finish_tagging())),
            Command::RetagAll => {
                self.counted_done.clear();
                self.change(|library| library.edit(|edit| edit.retag_all()));
                self.unreadable = 0;
            }
            Command::Ask(pictures) => {
                // Also those whose files could not be opened before.
                self.queue.try_again();
                if self.paused {
                    self.queue.choose(&pictures);
                }
                // What is done is written, and so counted, before it is asked
                // which of these were.
                let written = self.write();
                self.check(written);
                let again = pictures
                    .iter()
                    .filter(|&picture| self.counted_done.remove(picture))
                    .count();
                self.change(|library| {
                    library.edit(|edit| {
                        edit.ask_to_tag(&pictures)?;
                        edit.uncount_done(again)
                    })
                });
                // So that these are next, not the one that was read ahead.
                self.forget_reading();
            }
            Command::SetFolder(folder, on) => {
                self.change(|library| library.edit(|edit| edit.set_tag_new(folder, on)));
            }
            Command::OnScreen(files) => {
                self.on_screen = files;
                self.scrolled = true;
            }
            Command::Hold(held) => self.held = held.then(Instant::now),
            Command::Pause(paused) => {
                self.paused = paused;
                if paused {
                    self.queue.hold_chosen();
                }
            }
            Command::Resume => self.go_on(),
            Command::Stop => {
                // Over before anything else is tagged.
                self.paused = false;
                self.queue.hold_chosen();
                self.give_up();
            }
            Command::Close => self.closing = true,
        }
    }

    /// Ends the run that is going on: nothing waits any more, and the next one
    /// counts from nothing.
    fn give_up(&mut self) {
        // What has been tagged stays, also what is not yet written.
        let written = self.write();
        self.check(written);
        self.forget_reading();
        let Some(library) = &mut self.library else {
            return;
        };
        match library.edit(|edit| edit.stop_run()) {
            Ok(()) => {
                self.go_on();
                self.counted_done.clear();
                self.times.clear();
                self.report_unreadable();
            }
            // What waits still does, and must not be tagged by itself.
            Err(error) => self.fail(&error.to_string()),
        }
    }

    /// Makes a change the user asked for to what waits. It also gets a failed
    /// run going.
    fn change(&mut self, change: impl FnOnce(&mut Library) -> Result<()>) {
        // What has been done must not be queued again by this.
        let written = self.write();
        self.check(written);
        if let Some(library) = &mut self.library {
            let changed = change(library);
            self.check(changed);
            self.go_on();
        }
    }

    fn go_on(&mut self) {
        self.failed = false;
        self.failures = 0;
        // What an error lost is still in the library's queue.
        self.stale = true;
    }

    fn use_tagger(&mut self, folder: Option<&Path>) {
        // With the name of the tagger that found it.
        let written = self.write();
        self.check(written);
        self.forget_reading();
        // Stopped before another starts: one at a time holds the graphics card.
        self.tagger = None;
        self.go_on();
        self.times.clear();
        match folder.map(Model::open) {
            Some(Ok(model)) => {
                let threshold = self.threshold;
                let noted = self.library.as_mut().map_or(Ok(()), |library| {
                    library.edit_in_background(|edit| {
                        edit.note_thresholds(model.name(), |name, category| {
                            adjusted(model.needed(name, category), threshold)
                        })
                    })
                });
                self.check(noted);
                self.tagger = Some(Tagger {
                    model: Arc::new(model),
                    tag: None,
                });
            }
            Some(Err(why)) => self.fail(&why),
            None => {}
        }
    }

    /// Stops using the tagger in `folder`, if that is the one in use.
    fn forget(&mut self, folder: &Path) {
        let used = self.tagger.as_ref();
        if used.is_some_and(|used| used.model.folder() == folder) {
            self.use_tagger(None);
            self.apply_due = false;
            self.give_up();
        }
    }

    fn delete(&mut self, store: &Store, tagger: &'static Offered) {
        // Stopped first: Windows does not delete files that are open.
        if let Some(folder) = store.path(tagger) {
            self.forget(&folder);
        }
        let failed = store.delete(tagger).err().map(|why| why.to_string());
        lock(&self.news).deleted.push((tagger, failed));
        (self.wake)();
    }

    /// Chooses again the tags that the tagger in use gave, at the threshold
    /// there is now. A command that changes what that is stops it part way.
    fn apply(&mut self, commands: &Receiver<Command>) {
        self.apply_due = false;
        let written = self.write();
        self.check(written);
        let (Some(library), Some(tagger)) = (&mut self.library, &self.tagger) else {
            return;
        };
        let model = Arc::clone(&tagger.model);
        let threshold = self.threshold;
        let (news, changes) = (&self.news, &self.changes);
        let (wake, pending) = (&self.wake, &mut self.pending);
        let applied = library.apply_threshold(
            model.name(),
            |name, category| adjusted(model.needed(name, category), threshold),
            |applying| {
                changes.pictures(applying.changed.to_vec());
                let mut shown = lock(news);
                shown.applying = Some((applying.done, applying.total));
                shown.written |= !applying.changed.is_empty();
                drop(shown);
                wake();
                while let Ok(command) = commands.try_recv() {
                    let stops = matches!(
                        command,
                        Command::Use { .. }
                            | Command::Threshold(_)
                            | Command::Delete(..)
                            | Command::Close
                    );
                    pending.push_back(command);
                    if stops {
                        return false;
                    }
                }
                true
            },
        );
        lock(&self.news).applying = None;
        match applied {
            Ok(true) => {
                let applied = (model.folder().to_owned(), threshold);
                lock(&self.news).applied.push(applied);
            }
            // Unless what stopped it says otherwise, it is to be done again.
            Ok(false) => self.apply_due = true,
            Err(error) => self.fail(&error.to_string()),
        }
        (self.wake)();
    }

    /// Counts the pictures still to tag, and notes which folders are off.
    fn count(&mut self) -> Result<()> {
        self.counted = Instant::now();
        let Some(library) = &self.library else {
            return Ok(());
        };
        let on = library.tagged_folders()?;
        self.untagged = Some(library.not_looked_at(Some(&on))?.len());
        let folders = library.folders()?.into_iter().map(|folder| folder.id);
        self.folders_off = folders.filter(|folder| !on.contains(folder)).collect();
        Ok(())
    }

    /// Stops until told to go on, and says why.
    fn fail(&mut self, why: &str) {
        self.failed = true;
        let why = format!("Automatic tagging stopped: {why}");
        eprintln!("{why}");
        lock(&self.news).notices.push(why);
    }

    /// Stops on an error.
    fn check(&mut self, done: Result<()>) {
        if let Err(error) = done {
            self.fail(&error.to_string());
        }
    }

    /// Reads the queue from the library again.
    fn reload(&mut self) -> Result<()> {
        self.read_queue()?;
        self.count()
    }

    fn read_queue(&mut self) -> Result<()> {
        self.stale = false;
        // What has been done must not be queued again.
        self.write()?;
        let Some(library) = &mut self.library else {
            return Ok(());
        };
        if self.tagger.is_none() {
            library.edit_in_background(|edit| edit.forget_new())?;
            self.queue.clear();
            return Ok(());
        }
        library.edit_in_background(|edit| edit.queue_new())?;
        self.queue.fill(library.waiting_for_tagger()?);
        self.run_so_far = library.tagging_run()?;
        self.find_on_screen()
    }

    fn find_on_screen(&mut self) -> Result<()> {
        if let Some(library) = &self.library
            && !self.queue.is_empty()
        {
            let (pictures, _) = pictures_in(library, self.on_screen.iter())?;
            self.queue.on_screen(pictures);
        }
        Ok(())
    }

    /// Starts reading the next picture but `not`. Returns whether there was
    /// one.
    fn read_next(&mut self, not: Option<PictureId>) -> Result<bool> {
        let (Some(library), Some(tagger)) = (&self.library, &self.tagger) else {
            return Ok(false);
        };
        loop {
            let next = if self.paused {
                self.queue.next_chosen(not)
            } else {
                self.queue.next(not)
            };
            let Some(picture) = next else {
                break;
            };
            match Job::find(library, picture, &tagger.model)? {
                Some(job) => {
                    self.reader.read(job);
                    self.reading = Some(picture);
                    return Ok(true);
                }
                None => self.queue.not_now(picture),
            }
        }
        Ok(false)
    }

    /// Waits for the picture being read and drops it.
    fn forget_reading(&mut self) {
        if self.reading.take().is_some() {
            let _ = self.reader.wait();
        }
    }

    /// Tags one picture, and starts reading the one after it.
    fn step(&mut self) -> Result<()> {
        // One read ahead before a pause is not one to tag during it.
        if self.paused
            && self
                .reading
                .is_some_and(|picture| !self.queue.is_chosen(picture))
        {
            self.forget_reading();
        }
        if self.reading.is_none() && !self.read_next(None)? {
            return Ok(());
        }
        let Some(picture) = self.reading.take() else {
            return Ok(());
        };
        let read = self.reader.wait();
        self.read_next(Some(picture))?;
        // It may have left the queue while it was read.
        if !self.queue.contains(picture) {
            return Ok(());
        }
        let prepared = match read {
            Ok(prepared) => prepared,
            Err(Unread::NotNow) => {
                self.queue.not_now(picture);
                return Ok(());
            }
            Err(Unread::Broken(why)) => {
                eprintln!("could not tag a picture: {why}");
                self.batch.unreadable.push(picture);
                self.unreadable += 1;
                self.queue.done(picture);
                return Ok(());
            }
        };
        // Shown before the tagger is waited for, which can be long the first
        // time.
        self.publish();
        let Some(tagger) = &mut self.tagger else {
            return Ok(());
        };
        let tag = match &mut tagger.tag {
            Some(tag) => Ok(tag),
            none => (self.start)(&tagger.model).map(|tag| none.insert(tag)),
        };
        match tag.and_then(|tag| tag(&prepared)) {
            Ok(scores) => {
                self.failures = 0;
                self.batch.results.push(TaggerResult {
                    picture,
                    tags: scores.tags,
                    ratings: scores.ratings,
                });
                self.queue.done(picture);
                self.time();
            }
            Err(why) => {
                // It gets another turn after the others.
                self.queue.put_back(picture);
                self.failures += 1;
                if self.failures >= FAILURES {
                    self.fail(&format!(
                        "the tagger failed {FAILURES} times in a row. {why}"
                    ));
                } else {
                    eprintln!("the tagger failed: {why}");
                }
            }
        }
        Ok(())
    }

    fn time(&mut self) {
        let now = Instant::now();
        // The first after a wait took however long the wait was.
        if let Some(last) = self.last.replace(now) {
            self.times.push_back(now - last);
            if self.times.len() > TIMED {
                self.times.pop_front();
            }
        }
    }

    /// Writes the results there are.
    fn write(&mut self) -> Result<()> {
        self.written = Instant::now();
        let batch = std::mem::take(&mut self.batch);
        if batch.len() == 0 {
            return Ok(());
        }
        let (Some(library), Some(tagger)) = (&mut self.library, &self.tagger) else {
            return Ok(());
        };
        let (model, threshold) = (&tagger.model, self.threshold);
        let (recorded, unreadable, run) = library.edit_in_background(|edit| {
            // Not those that were taken out of the queue meanwhile.
            let mut results = Vec::with_capacity(batch.results.len());
            for result in batch.results {
                if edit.is_waiting(result.picture)? {
                    results.push(result);
                }
            }
            let recorded =
                edit.record_results(model.name(), model.version(), &results, |n, c| {
                    adjusted(model.needed(n, c), threshold)
                })?;
            let mut unreadable = Vec::new();
            for picture in batch.unreadable {
                if edit.is_waiting(picture)? {
                    edit.set_unreadable(picture)?;
                    unreadable.push(picture);
                }
            }
            edit.count_done(recorded.pictures.len() + unreadable.len())?;
            Ok((recorded, unreadable, edit.tagging_run()?))
        })?;
        self.run_so_far = run;
        self.counted_done.extend(&recorded.pictures);
        self.counted_done.extend(unreadable);
        if !recorded.pictures.is_empty() {
            self.changes.pictures(recorded.pictures);
            lock(&self.news).written = true;
        }
        Ok(())
    }

    /// Once nothing waits, the next run counts from nothing.
    fn end_run(&mut self) -> Result<()> {
        let over = self.tagger.is_some() && self.queue.is_empty() && !self.stale;
        let Some(library) = &mut self.library else {
            return Ok(());
        };
        if !over || self.run_so_far == TaggingRun::default() {
            return Ok(());
        }
        library.edit_in_background(|edit| edit.end_run())?;
        self.run_so_far = TaggingRun::default();
        self.counted_done.clear();
        self.count()?;
        self.report_unreadable();
        Ok(())
    }

    /// Says how many pictures of the run that is over could not be read.
    fn report_unreadable(&mut self) {
        match std::mem::take(&mut self.unreadable) {
            0 => {}
            1 => lock(&self.news)
                .notices
                .push("1 picture could not be read, so it was not tagged.".to_owned()),
            count => lock(&self.news).notices.push(format!(
                "{} pictures could not be read, so they were not tagged.",
                grouped(count)
            )),
        }
    }

    fn progress(&self) -> Option<Progress> {
        if self.tagger.is_none() || self.queue.is_empty() {
            return None;
        }
        let done = self.run_so_far.done + self.batch.len();
        let waiting = self.queue.len();
        let left = (self.times.len() >= TOO_FEW).then(|| {
            let timed: Duration = self.times.iter().sum();
            timed.mul_f64(waiting as f64 / self.times.len() as f64)
        });
        Some(Progress {
            done,
            total: done + waiting,
            retagging: self.run_so_far.retagging,
            failed: self.failed,
            left,
            chosen: if self.paused { self.queue.chosen() } else { 0 },
        })
    }

    fn publish(&mut self) {
        let progress = self.progress();
        let mut news = lock(&self.news);
        let before = std::mem::replace(&mut news.progress, progress);
        let counted = news.untagged != self.untagged || news.folders_off != self.folders_off;
        news.untagged = self.untagged;
        news.folders_off.clone_from(&self.folders_off);
        let news_to_show =
            before != progress || counted || news.written || !news.notices.is_empty();
        drop(news);
        if news_to_show {
            (self.wake)();
        }
    }
}
