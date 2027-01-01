//! Keeps the library in step with the folders that were added to it, on a
//! thread of its own.
//!
//! A pass over the folders first lists them all, which opens no file: what is
//! there goes to the grid at once, and what is gone is marked as missing. Then
//! the new and changed files are read and recorded, a batch at a time.
//!
//! A file that moved is read at its new place and found to be a picture the
//! library has, so its tags are still on it. A file that was edited is a new
//! picture, which is given what was said about the old one.
//!
//! A server may stop answering at any time, and then asking it about a file
//! does not come back for as long as that lasts. So each folder on a network
//! drive is looked through and read on a thread of its own, by the same code,
//! and the library's thread does not ask about what is in it. See [`apart`].

mod apart;
mod network;
mod poll;
mod probe;
#[cfg(test)]
mod tests;
pub mod walk;
mod watch;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::library::{
    Edit, Error, Folder, FolderId, Library, NewPicture, PictureId, Records, RelativePath, Result,
    UNVERIFIED,
};
use crate::searcher::Changes;
use crate::video;
use apart::Apart;
pub use walk::Mark;
use watch::Watching;

/// The most files recorded in one change to the database, and the longest one
/// waits to be recorded.
const BATCH: usize = 256;
const BATCH_AGE: Duration = Duration::from_millis(500);
/// How many files are found between two progress reports.
const PROGRESS_STEP: usize = 256;

/// The files for the grid, in the order to show them.
#[derive(Debug, Default, PartialEq)]
pub struct Listing {
    pub files: Arc<[PathBuf]>,
    /// The size and date of each.
    pub marks: Vec<Mark>,
}

impl Listing {
    /// Where each file of `before` is in this listing. Mostly only a few files
    /// differ, so only what is between the first and the last change is looked
    /// up one by one.
    pub fn places_of<'a>(&'a self, before: &'a Self) -> impl Fn(usize) -> Option<usize> + 'a {
        let (old, new) = (&before.files, &self.files);
        // Byte for byte, which is much quicker than comparing paths in parts.
        let same = |(a, b): &(&PathBuf, &PathBuf)| a.as_os_str() == b.as_os_str();
        let start = old.iter().zip(new.iter()).take_while(same).count();
        let ends = old[start..].iter().rev().zip(new[start..].iter().rev());
        let end = ends.take_while(same).count();
        let between: HashMap<&Path, usize> = (start..new.len() - end)
            .map(|place| (new[place].as_path(), place))
            .collect();
        move |place| {
            if place < start {
                Some(place)
            } else if place >= old.len() {
                None
            } else if place >= old.len() - end {
                Some(place + new.len() - old.len())
            } else {
                between.get(old[place].as_path()).copied()
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FolderStatus {
    pub id: FolderId,
    pub path: PathBuf,
    /// Files that are there.
    pub files: usize,
    /// Files that were there and are not. Their tags are kept.
    pub missing: usize,
    /// Whether the folder itself could be listed.
    pub found: bool,
    /// "Watch this folder for new pictures".
    pub watched: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Activity {
    #[default]
    Idle,
    /// Listing the folders.
    Looking { found: usize },
    /// Reading new and changed files.
    Adding { done: usize, total: usize },
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    /// `None` until the library has been read.
    pub listing: Option<Arc<Listing>>,
    /// In the order they were added.
    pub folders: Arc<[FolderStatus]>,
    pub activity: Activity,
    /// Why there is no library.
    pub failed: Option<String>,
    /// Things that could not be done, for the user. See [`Indexer::notices`].
    notices: Vec<String>,
    /// Files whose contents have been read since the start.
    pub read: usize,
    /// One more than the number of requests the last whole pass came after.
    settled: usize,
}

impl Status {
    /// Whether a whole pass has been made since the request `ticket`.
    pub fn has_done(&self, ticket: usize) -> bool {
        self.settled > ticket
    }
}

enum Command {
    Add(Vec<PathBuf>),
    Remove(FolderId),
    Relocate(FolderId, PathBuf),
    Rescan,
    Watch(FolderId, bool),
    /// From the library's thread to one of a folder on a network drive: look
    /// at it, as after this many requests.
    Follow(usize),
    /// And: whether the folder is watched has changed.
    Rewatch,
    /// Work on the library that has to wait its turn.
    Run(Task),
    /// A watched folder changed, and whether its watch may have been lost.
    /// Unlike the rest, this asks for nothing to be done at once.
    Changed(FolderId, bool),
    /// The window has gone.
    Close,
}

type Task = Box<dyn FnOnce(&mut Library, &Changes) + Send>;

struct Shared {
    status: Mutex<Status>,
    shown: Mutex<Shown>,
    /// The folders that are watched. Apart from `shown`, so that the window can
    /// change it without waiting.
    watched: Mutex<HashSet<FolderId>>,
    closing: AtomicBool,
    /// Called when there is something new in `status`.
    wake: Box<dyn Fn() + Send + Sync>,
}

/// What the threads each know a part of, to be put together for [`Status`].
/// Locked before `watched` and `status`, where more than one is.
#[derive(Default)]
struct Shown {
    views: BTreeMap<FolderId, View>,
    /// How far each thread has got. The library's own is under `None`, and that
    /// of a folder on a network drive under the folder.
    threads: BTreeMap<Option<FolderId>, Progress>,
    /// Pictures that any thread found at a new path since a look at every
    /// folder was last begun.
    moved: HashSet<PictureId>,
}

#[derive(Clone, Copy, Default)]
struct Progress {
    activity: Activity,
    /// See [`Status::settled`].
    settled: usize,
}

impl Shown {
    /// What the threads together are busy with, and how far all have got.
    fn tally(&self, status: &mut Status) {
        let mut adding = None;
        let mut looking = None;
        for progress in self.threads.values() {
            match progress.activity {
                Activity::Idle => {}
                Activity::Looking { found } => *looking.get_or_insert(0) += found,
                Activity::Adding { done, total } => {
                    let sum = adding.get_or_insert((0, 0));
                    *sum = (sum.0 + done, sum.1 + total);
                }
            }
        }
        status.activity = match (adding, looking) {
            (Some((done, total)), _) => Activity::Adding { done, total },
            (None, Some(found)) => Activity::Looking { found },
            (None, None) => Activity::Idle,
        };
        let settled = self.threads.values().map(|progress| progress.settled);
        status.settled = settled.min().unwrap_or(0);
    }
}

impl Shared {
    fn status(&self) -> MutexGuard<'_, Status> {
        // Only ever replaced a field at a time, so it stays usable.
        self.status
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn shown(&self) -> MutexGuard<'_, Shown> {
        // Each entry is replaced as a whole.
        self.shown
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn watched(&self) -> MutexGuard<'_, HashSet<FolderId>> {
        self.watched
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// How the drives are asked about. Tests stand in for both.
#[derive(Clone, Copy)]
struct Drives {
    /// Whether a folder is on a network drive.
    remote: fn(&Path) -> bool,
    /// Called before a folder or file is asked for. Tests have it wait, as for
    /// a server that has stopped answering.
    answer: fn(&Path),
}

impl Default for Drives {
    fn default() -> Self {
        Self {
            remote: network::is_remote,
            answer: |_| (),
        }
    }
}

/// The thread that looks after the folders. It stops when this is dropped.
pub struct Indexer {
    commands: Sender<Command>,
    shared: Arc<Shared>,
    #[cfg(test)]
    thread: Option<JoinHandle<()>>,
    /// Requests sent so far.
    sent: std::cell::Cell<usize>,
}

impl Indexer {
    /// Opens the library in `file`, adds the folders in `add` to it and looks
    /// at them all. `wake` is called when there is something new in
    /// [`Self::status`], and `changes` told of the records that changed.
    pub fn start(
        file: PathBuf,
        add: Vec<PathBuf>,
        changes: Changes,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::start_on(Drives::default(), file, add, changes, wake)
    }

    fn start_on(
        drives: Drives,
        file: PathBuf,
        add: Vec<PathBuf>,
        changes: Changes,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (commands, received) = mpsc::channel();
        let shared = Arc::new(Shared {
            status: Default::default(),
            shown: Default::default(),
            watched: Default::default(),
            closing: Default::default(),
            wake: Box::new(wake),
        });
        shared.shown().threads.insert(None, Progress::default());
        let theirs = Arc::clone(&shared);
        let watchers = commands.clone();
        let thread = thread::Builder::new()
            .name("library".to_owned())
            .spawn(move || run(file, add, theirs, (watchers, received), drives, changes))
            .expect("the system can start a thread");
        #[cfg(not(test))]
        drop(thread);
        Self {
            commands,
            shared,
            #[cfg(test)]
            thread: Some(thread),
            sent: Default::default(),
        }
    }

    pub fn status(&self) -> Status {
        self.shared.status().clone()
    }

    /// What could not be done since the last call.
    pub fn notices(&self) -> Vec<String> {
        std::mem::take(&mut self.shared.status().notices)
    }

    /// Adds folders, with their subfolders.
    pub fn add(&self, folders: Vec<PathBuf>) {
        self.send(Command::Add(folders));
    }

    /// Takes a folder out of the library. Its files are left as they are, and
    /// their tags are kept.
    pub fn remove(&self, folder: FolderId) {
        self.send(Command::Remove(folder));
    }

    /// Says where a folder is now.
    pub fn relocate(&self, folder: FolderId, to: PathBuf) {
        self.send(Command::Relocate(folder, to));
    }

    /// Switches "Watch this folder for new pictures" of a folder.
    pub fn watch(&self, folder: FolderId, on: bool) {
        // Shown at once, though the thread may be busy.
        let mut watched = self.shared.watched();
        if on {
            watched.insert(folder);
        } else {
            watched.remove(&folder);
        }
        let mut status = self.shared.status();
        let mut folders = status.folders.to_vec();
        for status in folders.iter_mut().filter(|status| status.id == folder) {
            status.watched = on;
        }
        status.folders = folders.into();
        drop(status);
        drop(watched);
        self.send(Command::Watch(folder, on));
    }

    /// Looks at every folder again.
    pub fn rescan(&self) -> usize {
        self.send(Command::Rescan)
    }

    /// Runs `task` on the library between two files, and then looks at every
    /// folder again. The task says through [`Changes`] what it changed.
    pub fn run(&self, task: impl FnOnce(&mut Library, &Changes) + Send + 'static) -> usize {
        self.send(Command::Run(Box::new(task)))
    }

    /// Stops the thread and waits for it, so that its folder can be removed.
    #[cfg(test)]
    fn close(mut self) {
        let thread = self.thread.take();
        drop(self);
        if let Some(thread) = thread {
            thread.join().unwrap();
        }
    }

    /// Returns the request's number, for [`Status::has_done`].
    fn send(&self, command: Command) -> usize {
        self.sent.set(self.sent.get() + 1);
        // The thread is only gone if the library could not be opened.
        let _ = self.commands.send(command);
        self.sent.get()
    }
}

impl Drop for Indexer {
    fn drop(&mut self) {
        // Not waited for: a huge file or a drive that has stopped answering
        // must not keep the window open. A change cut short is not made at all.
        self.shared.closing.store(true, Ordering::Relaxed);
        // The watchers can still send, so the channel does not close by itself.
        let _ = self.commands.send(Command::Close);
    }
}

/// What is shown of one folder.
struct View {
    path: PathBuf,
    /// Sorted as they are shown.
    files: Vec<(RelativePath, Mark)>,
    missing: usize,
    found: bool,
}

/// A file to read.
struct Job {
    folder: FolderId,
    path: RelativePath,
    file: PathBuf,
    mark: Mark,
    /// The picture it held when last read.
    before: Option<PictureId>,
}

struct Worker {
    library: Library,
    shared: Arc<Shared>,
    commands: Receiver<Command>,
    changes: Changes,
    drives: Drives,
    /// Requests not yet acted on.
    waiting: VecDeque<Command>,
    /// Requests received so far.
    received: usize,
    /// Pictures found at a path that did not hold them, since the last whole
    /// pass.
    arrived: HashSet<PictureId>,
    watching: Watching,
    /// The one folder this thread looks after, on a network drive. `None` for
    /// the library's own thread, which has all the others.
    own: Option<Folder>,
    /// Set when the folder of this thread is no longer its to look after.
    dropped: Arc<AtomicBool>,
    /// The folders that have threads of their own. Only the library's own
    /// thread has any.
    apart: BTreeMap<FolderId, Apart>,
}

fn run(
    file: PathBuf,
    add: Vec<PathBuf>,
    shared: Arc<Shared>,
    (sender, commands): (Sender<Command>, Receiver<Command>),
    drives: Drives,
    changes: Changes,
) {
    let library = match Library::open(&file) {
        Ok(library) => library,
        Err(error) => {
            shared.status().failed = Some(error.to_string());
            (shared.wake)();
            return;
        }
    };
    let mut worker = Worker::new(library, shared, (sender, commands), drives, changes);
    let shared_out = worker.share_out();
    worker.report(shared_out);
    let wanted = worker.want_watched();
    worker.report(wanted);
    // What was there last time is shown before any folder is looked at.
    let shown = worker.show_recorded();
    worker.report(shown);
    let backup = back_up(file);
    if !add.is_empty() {
        let added = worker.add(add);
        worker.report(added);
    }
    worker.serve(true);
    worker.dismiss_all();
    // A copy being written is finished, unless the app has already gone.
    let _ = backup.join();
}

/// Takes the day's copy of the library, which can take a while.
fn back_up(file: PathBuf) -> JoinHandle<()> {
    thread::spawn(move || {
        if let Err(error) = Library::open(&file).and_then(|library| library.backup_if_due()) {
            eprintln!("could not back up the library: {error}");
        }
    })
}

impl Worker {
    fn new(
        library: Library,
        shared: Arc<Shared>,
        (sender, commands): (Sender<Command>, Receiver<Command>),
        drives: Drives,
        changes: Changes,
    ) -> Self {
        let mut watching = Watching::new(move |folder, lost| {
            // Nobody is listening if the window has closed.
            let _ = sender.send(Command::Changed(folder, lost));
        });
        watching.remote = drives.remote;
        Self {
            library,
            shared,
            commands,
            changes,
            drives,
            waiting: VecDeque::new(),
            received: 0,
            arrived: HashSet::new(),
            watching,
            own: None,
            dropped: Default::default(),
            apart: BTreeMap::new(),
        }
    }

    /// Looks after its folders until it is closed. `everything` is whether to
    /// begin with a look at all of them.
    fn serve(&mut self, mut everything: bool) {
        while !self.closed() {
            if everything {
                if self.own.is_none() {
                    self.shared.shown().moved.clear();
                    let shared_out = self.share_out();
                    self.report(shared_out);
                }
                // Watched before they are looked at, so that nothing falls
                // between.
                self.start_watching();
                let whole = match self.pass() {
                    Ok(whole) => whole,
                    Err(error) => {
                        self.report(Err(error));
                        self.follow();
                        true
                    }
                };
                // One that came in as the pass ended must not wait for another.
                if whole && self.waiting.is_empty() {
                    everything = false;
                    self.watching.looked_at_everything();
                    self.settled();
                }
            } else {
                let looked = self.look_at_changed();
                self.report(looked);
            }
            if !everything && self.waiting.is_empty() && !self.sleep() {
                break;
            }
            self.interrupted();
            while let Some(command) = self.waiting.pop_front() {
                // A switch for watching has its folder looked at by itself.
                everything |= !matches!(command, Command::Watch(..) | Command::Rewatch);
                let done = self.act(command);
                self.report(done);
            }
        }
    }

    fn closed(&self) -> bool {
        self.shared.closing.load(Ordering::Relaxed) || self.dropped.load(Ordering::Relaxed)
    }

    /// The folders this thread looks after.
    fn folders(&self) -> Result<Vec<Folder>> {
        let mut folders = self.library.folders()?;
        folders.retain(|folder| match &self.own {
            Some(own) => folder == own,
            None => !self.apart.contains_key(&folder.id),
        });
        Ok(folders)
    }

    fn take(&mut self, command: Command) {
        match command {
            Command::Changed(folder, lost) => {
                self.watching.changed(folder, lost, Instant::now());
            }
            Command::Close => {}
            // Counted by the library's thread, which passes it on.
            Command::Follow(requests) => {
                self.received = requests;
                self.waiting.push_back(command);
            }
            Command::Rewatch => self.waiting.push_back(command),
            command => {
                self.received += 1;
                self.waiting.push_back(command);
            }
        }
    }

    /// Waits for something to do. Returns whether the window is still there.
    fn sleep(&mut self) -> bool {
        let received = match self.watching.next_wake() {
            Some(at) => {
                let wait = at.saturating_duration_since(Instant::now());
                match self.commands.recv_timeout(wait) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return false,
                }
            }
            None => match self.commands.recv() {
                Ok(command) => Some(command),
                Err(_) => return false,
            },
        };
        if let Some(command) = received {
            self.take(command);
        }
        true
    }

    /// Takes from the library which folders are to be watched.
    fn want_watched(&mut self) -> Result<()> {
        let watched = self.library.watched_folders()?;
        let mut folders = self.folders()?;
        folders.retain(|folder| watched.contains(&folder.id));
        self.watching.want(folders);
        if self.own.is_none() {
            *self.shared.watched() = watched.into_iter().collect();
        }
        Ok(())
    }

    fn start_watching(&mut self) {
        let wanted = self.want_watched();
        self.report(wanted);
        for problem in self.watching.start() {
            self.report(refused(problem));
        }
    }

    /// Looks at the watched folders that have changed.
    fn look_at_changed(&mut self) -> Result<()> {
        self.watching.tick(Instant::now());
        for problem in self.watching.start() {
            self.report(refused(problem));
        }
        let due = self.watching.take_due(Instant::now());
        let looked = if due.is_empty() {
            Ok(true)
        } else {
            self.look_again(&due)
        };
        if matches!(looked, Ok(false)) {
            let now = Instant::now();
            for &folder in &due {
                self.watching.look_at(folder, now);
            }
        }
        // Whatever happened, it is over, also when the folder it was cut short
        // for is no longer watched.
        if self.busy() != Activity::Idle && self.waiting.is_empty() {
            self.activity(Activity::Idle);
        }
        looked.map(drop)
    }

    /// [`Self::pass`] for only these folders, taking in only what has settled.
    /// Returns whether it got to the end.
    fn look_again(&mut self, due: &[FolderId]) -> Result<bool> {
        let mut jobs = Vec::new();
        for folder in self.folders()? {
            if !due.contains(&folder.id) {
                continue;
            }
            if self.interrupted() {
                return Ok(false);
            }
            let began = Instant::now();
            (self.drives.answer)(&folder.path);
            let walked = walk::walk(&folder.path, || ()).ok();
            if walked.is_none() {
                self.watching.away(folder.id);
            }
            self.look(folder.id, folder.path, walked, &mut jobs, true)?;
            self.watching.looked(folder.id, began, Instant::now());
        }
        self.publish();
        self.read_and_count(&jobs)
    }

    /// Whether to leave the pass, to do something that was asked for.
    fn interrupted(&mut self) -> bool {
        while let Ok(command) = self.commands.try_recv() {
            self.take(command);
        }
        !self.waiting.is_empty() || self.closed()
    }

    /// Tells the user of something that could not be done.
    fn report(&self, done: Result<()>) {
        // What became of a folder that is gone is of no interest.
        if let Err(error) = done
            && !self.dropped.load(Ordering::Relaxed)
        {
            let text = error.to_string();
            eprintln!("{text}");
            self.shared.status().notices.push(text);
            (self.shared.wake)();
        }
    }

    /// Changes what is shown of this thread's progress.
    fn progress(&self, change: impl FnOnce(&mut Progress)) {
        let mut shown = self.shared.shown();
        let own = self.own.as_ref().map(|folder| folder.id);
        // Gone if the folder was taken from this thread.
        if !self.dropped.load(Ordering::Relaxed)
            && let Some(progress) = shown.threads.get_mut(&own)
        {
            change(progress);
            shown.tally(&mut self.shared.status());
            drop(shown);
            (self.shared.wake)();
        }
    }

    fn busy(&self) -> Activity {
        let own = self.own.as_ref().map(|folder| folder.id);
        let progress = self.shared.shown().threads.get(&own).copied();
        progress.unwrap_or_default().activity
    }

    fn activity(&self, activity: Activity) {
        self.progress(|progress| progress.activity = activity);
    }

    /// A look at all of this thread's folders is over.
    fn settled(&self) {
        let settled = self.received + 1;
        self.progress(|progress| {
            *progress = Progress {
                activity: Activity::Idle,
                settled,
            };
        });
    }

    /// Takes note of what is now in a folder of this thread's.
    fn view(&self, id: FolderId, view: View) {
        let mut shown = self.shared.shown();
        // Asked with the lock held, so that a folder taken from this thread is
        // not put back.
        if !self.dropped.load(Ordering::Relaxed) {
            shown.views.insert(id, view);
        }
    }

    /// Hands what is in the folders to the window.
    fn publish(&self) {
        // Held to the end, so that an older state never replaces a newer one.
        let shown = self.shared.shown();
        let watched = self.shared.watched().clone();
        let (mut files, mut marks) = (Vec::new(), Vec::new());
        let mut folders = Vec::with_capacity(shown.views.len());
        for (&id, view) in &shown.views {
            for (path, mark) in &view.files {
                files.push(path.under(&view.path));
                marks.push(*mark);
            }
            folders.push(FolderStatus {
                id,
                path: view.path.clone(),
                files: view.files.len(),
                missing: view.missing,
                found: view.found,
                watched: watched.contains(&id),
            });
        }
        let before = self.shared.status().listing.clone();
        let same = before.is_some_and(|before| *before.files == *files && before.marks == marks);
        let mut status = self.shared.status();
        if !same {
            status.listing = Some(Arc::new(Listing {
                files: files.into(),
                marks,
            }));
        }
        status.folders = folders.into();
        shown.tally(&mut status);
        drop(status);
        drop(shown);
        (self.shared.wake)();
    }

    /// Shows the folders as they were last recorded, without looking through
    /// them.
    fn show_recorded(&mut self) -> Result<()> {
        for folder in self.folders()? {
            (self.drives.answer)(&folder.path);
            let found = folder.path.is_dir();
            let view = self.recorded(folder.id, folder.path, found)?;
            self.view(folder.id, view);
        }
        self.publish();
        Ok(())
    }

    /// A folder as it was last recorded. `found` is whether it is there.
    fn recorded(&self, id: FolderId, path: PathBuf, found: bool) -> Result<View> {
        let records = self.library.files_in(id)?;
        let missing = records.iter().filter(|record| record.missing).count();
        let mut files: Vec<_> = records
            .into_iter()
            .filter(|record| found && !record.missing)
            .map(|record| {
                let mark = Mark {
                    size: record.size,
                    modified: record.modified,
                };
                (record.path, mark)
            })
            .collect();
        sort(&mut files);
        Ok(View {
            path,
            files,
            missing,
            found,
        })
    }

    fn act(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Add(folders) => self.add(folders)?,
            Command::Remove(folder) => {
                self.library.edit(|edit| edit.remove_folder(folder))?;
                self.changes.files();
                self.forget_view(folder);
                self.publish();
            }
            Command::Relocate(folder, to) => self.relocate(folder, &to)?,
            Command::Rescan => self.watching.retry(),
            Command::Watch(folder, on) => {
                self.library.edit(|edit| edit.set_watch(folder, on))?;
                self.start_watching();
                // For what came before it was watched.
                self.watching.look_at(folder, Instant::now());
                if let Some(apart) = self.apart.get(&folder) {
                    apart.tell(Command::Rewatch);
                }
                self.publish();
            }
            Command::Follow(_) => self.watching.retry(),
            Command::Rewatch => {
                self.start_watching();
                if let Some(folder) = &self.own {
                    self.watching.look_at(folder.id, Instant::now());
                }
            }
            Command::Run(task) => task(&mut self.library, &self.changes),
            // Not kept waiting. See `take`.
            Command::Changed(..) | Command::Close => {}
        }
        Ok(())
    }

    fn add(&mut self, folders: Vec<PathBuf>) -> Result<()> {
        for folder in folders {
            let added = self.add_one(&folder);
            self.report(added);
        }
        Ok(())
    }

    /// Records a folder. Its files are read by the next pass.
    fn add_one(&mut self, folder: &Path) -> Result<()> {
        let placed = self.library.edit(|edit| {
            let placed = place(edit, folder)?;
            if !placed.inside.as_os_str().is_empty() {
                let path = folder.display();
                return refused(format!(
                    "{path} is already in the library, as part of {}",
                    placed.path.display()
                ));
            }
            Ok(placed)
        })?;
        if !placed.absorbed.is_empty() {
            self.changes.files();
        }
        for other in placed.absorbed {
            self.forget_view(other);
        }
        let mut shown = self.shared.shown();
        shown.views.entry(placed.folder).or_insert_with(|| View {
            path: placed.path,
            files: Vec::new(),
            missing: 0,
            found: true,
        });
        Ok(())
    }

    fn relocate(&mut self, folder: FolderId, to: &Path) -> Result<()> {
        let (path, real) = usable(to)?;
        for other in self.library.folders()? {
            let theirs = real_path(&other.path);
            if other.id != folder && (theirs.starts_with(&real) || real.starts_with(&theirs)) {
                return refused(format!(
                    "{} overlaps {}, which is already in the library",
                    path.display(),
                    other.path.display()
                ));
            }
        }
        self.library.edit(|edit| edit.move_folder(folder, &path))?;
        self.changes.files();
        self.forget_view(folder);
        Ok(())
    }

    /// Brings the library up to date with every folder. Returns whether it got
    /// to the end: a request stops it, and the next pass carries on.
    fn pass(&mut self) -> Result<bool> {
        if self.own.is_none() {
            let all = self.library.folders()?;
            let mut shown = self.shared.shown();
            shown
                .views
                .retain(|id, _| all.iter().any(|folder| folder.id == *id));
        }
        let folders = self.folders()?;
        let mut jobs = Vec::new();
        let mut found = 0;
        for folder in folders {
            if self.interrupted() {
                return Ok(false);
            }
            self.activity(Activity::Looking { found });
            (self.drives.answer)(&folder.path);
            let walked = walk::walk(&folder.path, || {
                found += 1;
                if found.is_multiple_of(PROGRESS_STEP) {
                    self.activity(Activity::Looking { found });
                }
            });
            self.look(folder.id, folder.path, walked.ok(), &mut jobs, false)?;
            self.publish();
        }
        // Now that what is gone from these is marked, so that what moved from
        // them to a network drive is not left as missing.
        self.follow();
        self.read_and_count(&jobs)
    }

    /// [`Self::read`], then counts again what is missing.
    fn read_and_count(&mut self, jobs: &[Job]) -> Result<bool> {
        let whole = self.read(jobs)?;
        if whole {
            // What moved is no longer counted as missing from where it was,
            // which may be another thread's folder. The lock is held while
            // counting, so that no thread puts back an older count.
            let mut shown = self.shared.shown();
            for (&id, view) in &mut shown.views {
                if view.missing > 0 {
                    let records = self.library.files_in(id)?;
                    view.missing = records.iter().filter(|record| record.missing).count();
                }
            }
            drop(shown);
            self.publish();
        }
        Ok(whole)
    }

    /// Takes in what a folder holds now, without opening any file, and notes
    /// which have to be read. `walked` is `None` if it could not be listed.
    /// With `wait`, a new or changed file is left as it was until it has
    /// settled.
    fn look(
        &mut self,
        id: FolderId,
        root: PathBuf,
        walked: Option<walk::Walked>,
        jobs: &mut Vec<Job>,
        wait: bool,
    ) -> Result<()> {
        let records = self.library.files_in(id)?;
        self.watching.saw(id, walked.as_ref());
        let Some(mut walked) = walked else {
            // The drive may be unplugged. Nothing is known about its files, so
            // nothing is changed.
            let view = View {
                path: root,
                files: Vec::new(),
                missing: records.iter().filter(|record| record.missing).count(),
                found: false,
            };
            self.view(id, view);
            return Ok(());
        };
        sort(&mut walked.files);

        let mut known: HashMap<_, _> = records
            .into_iter()
            .map(|record| (record.path.clone(), record))
            .collect();
        let (mut back, mut gone, mut missing) = (Vec::new(), Vec::new(), 0);
        let mut changed = Vec::new();
        for (path, mark) in &walked.files {
            let record = known.remove(path);
            let unchanged = record
                .as_ref()
                .is_some_and(|record| (record.size, record.modified) == (mark.size, mark.modified));
            match record {
                Some(record) if unchanged => {
                    if record.missing {
                        back.push(record);
                    }
                }
                record => changed.push((path.clone(), *mark, record)),
            }
        }
        // A file that only moved is whole: one that is gone had its size and
        // date.
        let moved: HashSet<_> = known
            .values()
            .filter(|record| !record.missing)
            .map(|record| (record.size, record.modified))
            .collect();
        // Not yet taken in, with what is shown of them meanwhile.
        let mut unsettled: HashMap<RelativePath, Option<Mark>> = HashMap::new();
        let now = Instant::now();
        for (path, mark, record) in changed {
            let file = path.under(&root);
            if wait
                && !moved.contains(&(mark.size, mark.modified))
                && record
                    .as_ref()
                    .is_none_or(|record| record.modified != UNVERIFIED)
                && !{
                    (self.drives.answer)(&file);
                    self.watching.settled(id, &path, &file, mark, now)
                }
            {
                let before = record.filter(|record| !record.missing).map(|record| Mark {
                    size: record.size,
                    modified: record.modified,
                });
                unsettled.insert(path, before);
                continue;
            }
            jobs.push(Job {
                folder: id,
                path,
                file,
                mark,
                // One taken on trust from another library was never read here,
                // so a different picture was not edited into it.
                before: record
                    .filter(|record| record.modified != UNVERIFIED)
                    .map(|record| record.picture),
            });
        }
        if !unsettled.is_empty() {
            walked.files.retain_mut(|(path, mark)| {
                match unsettled.get(path) {
                    Some(Some(before)) => *mark = *before,
                    Some(None) => return false,
                    None => {}
                }
                true
            });
        }
        for record in known.into_values() {
            if record.missing {
                missing += 1;
            } else if !walked.hides(&record.path) {
                missing += 1;
                gone.push(record);
            }
        }
        if !back.is_empty() || !gone.is_empty() {
            let (own, shared) = (self.own.as_ref(), &self.shared);
            // Another thread may have read, a moment ago, a file that moved
            // from here.
            let another_reads = own.is_some() && !wait;
            self.library.edit(|edit| {
                if !kept(edit, own)? {
                    return Ok(());
                }
                for record in &back {
                    edit.set_missing(id, &record.path, false)?;
                }
                for record in &gone {
                    if another_reads && shared.shown().moved.contains(&record.picture) {
                        edit.forget_file(id, &record.path)?;
                        missing -= 1;
                    } else {
                        edit.set_missing(id, &record.path, true)?;
                    }
                }
                Ok(())
            })?;
            let changed = back.iter().chain(&gone);
            self.changes
                .pictures(changed.map(|record| record.picture).collect());
        }
        let view = View {
            path: root,
            files: walked.files,
            missing,
            found: true,
        };
        self.view(id, view);
        Ok(())
    }

    /// Reads the files and records them. Returns whether it got to the end.
    fn read(&mut self, jobs: &[Job]) -> Result<bool> {
        let total = jobs.len();
        if total > 0 {
            self.activity(Activity::Adding { done: 0, total });
        }
        let cores = thread::available_parallelism().map_or(2, usize::from);
        // Half the cores: the pictures on screen are being made at the same
        // time.
        let threads = (cores / 2).clamp(1, 4).min(total);
        let next = AtomicUsize::new(0);
        let stop = AtomicBool::new(false);
        let answer = self.drives.answer;
        // Edited files, which are recorded together at the end: what is carried
        // over depends on where the other pictures turned up.
        let mut edited = Vec::new();
        let whole = thread::scope(|scope| {
            let (sender, results) = mpsc::sync_channel(BATCH);
            for _ in 0..threads {
                let sender = sender.clone();
                let (next, stop) = (&next, &stop);
                scope.spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let number = next.fetch_add(1, Ordering::Relaxed);
                        let Some(job) = jobs.get(number) else { break };
                        answer(&job.file);
                        if sender.send((number, read_file(job))).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(sender);
            let result = self.record(jobs, &results, &mut edited);
            // Lets the readers go.
            stop.store(true, Ordering::Relaxed);
            drop(results);
            result
        })?;
        if whole {
            self.record_edited(&edited)?;
            self.arrived.clear();
        }
        Ok(whole)
    }

    fn record<'j>(
        &mut self,
        jobs: &'j [Job],
        results: &Receiver<(usize, Option<NewPicture>)>,
        edited: &mut Vec<(&'j Job, NewPicture)>,
    ) -> Result<bool> {
        let mut batch = Vec::new();
        let mut since = Instant::now();
        let mut done = 0;
        loop {
            let received = results.recv_timeout(BATCH_AGE);
            let over = matches!(received, Err(RecvTimeoutError::Disconnected));
            if let Ok((number, picture)) = received {
                done += 1;
                // One that cannot be opened is tried again next time.
                if let Some(picture) = picture {
                    self.shared.status().read += 1;
                    batch.push((&jobs[number], picture));
                }
            }
            let interrupted = self.interrupted();
            if over || interrupted || batch.len() >= BATCH || since.elapsed() >= BATCH_AGE {
                self.record_batch(&batch, edited)?;
                batch.clear();
                since = Instant::now();
                if !jobs.is_empty() {
                    self.activity(Activity::Adding {
                        done,
                        total: jobs.len(),
                    });
                }
            }
            if over {
                return Ok(true);
            }
            if interrupted {
                return Ok(false);
            }
        }
    }

    fn record_batch<'j>(
        &mut self,
        batch: &[(&'j Job, NewPicture)],
        edited: &mut Vec<(&'j Job, NewPicture)>,
    ) -> Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let arrived = &mut self.arrived;
        let (own, shared) = (self.own.as_ref(), &self.shared);
        let mut recorded = Vec::with_capacity(batch.len());
        self.library.edit(|edit| {
            if !kept(edit, own)? {
                return Ok(());
            }
            for (job, picture) in batch {
                let known = edit
                    .picture_by_hash(picture.hash)?
                    .map(|picture| picture.id);
                if job.before.is_some() && known != job.before {
                    edited.push((job, picture.clone()));
                    continue;
                }
                let id = edit.add_picture(picture)?;
                edit.record_file(job.folder, &job.path, id, job.mark.modified)?;
                recorded.push(id);
                if job.before.is_none() {
                    arrived.insert(id);
                    shared.shown().moved.insert(id);
                    forget_old_places(edit, id)?;
                }
            }
            Ok(())
        })?;
        self.changes.pictures(recorded);
        Ok(())
    }

    /// Records the files whose contents changed. The new picture is given what
    /// was said about the old one, unless the old one has moved elsewhere.
    fn record_edited(&mut self, edited: &[(&Job, NewPicture)]) -> Result<()> {
        if edited.is_empty() {
            return Ok(());
        }
        let arrived = &mut self.arrived;
        let own = self.own.as_ref();
        let mut recorded = Vec::with_capacity(2 * edited.len());
        self.library.edit(|edit| {
            if !kept(edit, own)? {
                return Ok(());
            }
            let mut changes = Vec::with_capacity(edited.len());
            for (job, picture) in edited {
                let id = edit.add_picture(picture)?;
                edit.record_file(job.folder, &job.path, id, job.mark.modified)?;
                arrived.insert(id);
                forget_old_places(edit, id)?;
                recorded.push(id);
                recorded.extend(job.before);
                changes.extend(job.before.map(|before| (before, id)));
            }
            for (before, after) in changes {
                if !arrived.contains(&before) {
                    edit.carry_over(before, after)?;
                }
            }
            Ok(())
        })?;
        self.changes.pictures(recorded);
        Ok(())
    }
}

/// Whether the folder of a thread of its own is still in the library, where it
/// was. The library's thread moves and removes folders, so it need not ask.
fn kept(edit: &Edit, own: Option<&Folder>) -> Result<bool> {
    Ok(match own {
        Some(own) => edit.folders()?.contains(own),
        None => true,
    })
}

/// Where a folder's files are recorded.
pub struct Placed {
    pub folder: FolderId,
    /// The path of `folder`.
    pub path: PathBuf,
    /// Where the folder asked for is inside `folder`. Empty if it is `folder`.
    pub inside: PathBuf,
    /// Folders that are now part of `folder`.
    pub absorbed: Vec<FolderId>,
}

/// Makes `folder` part of the library. It may already be, on its own or inside
/// another. Folders inside it become part of it.
pub fn place(edit: &Edit, folder: &Path) -> Result<Placed> {
    let (path, real) = usable(folder)?;
    // Folders that are inside the new one.
    let mut within = Vec::new();
    for other in edit.folders()? {
        let theirs = real_path(&other.path);
        let inside = if theirs == real {
            Some(Path::new(""))
        } else {
            let inside = real.strip_prefix(&theirs).ok();
            inside.filter(|inside| walk::reaches(&theirs, inside))
        };
        if let Some(inside) = inside {
            return Ok(Placed {
                folder: other.id,
                path: other.path,
                inside: inside.to_owned(),
                absorbed: Vec::new(),
            });
        }
        if let Ok(inside) = theirs.strip_prefix(&real)
            && walk::reaches(&real, inside)
        {
            within.push((other.id, inside.to_owned()));
        }
    }
    // What they held is now held by the new folder, so that no file is listed
    // twice, and none is read again.
    let id = edit.add_folder(&path)?;
    // What was not to be tagged still is not.
    let tagged = edit.tagged_folders()?;
    if within.iter().any(|(other, _)| !tagged.contains(other)) {
        edit.set_tag_new(id, false)?;
    }
    // And what was watched still is.
    let watched = edit.watched_folders()?;
    if within.iter().any(|(other, _)| watched.contains(other)) {
        edit.set_watch(id, true)?;
    }
    for (other, inside) in &within {
        for record in edit.files_in(*other)? {
            let under = inside.join(record.path.as_os_str());
            let Some(under) = RelativePath::new(&under) else {
                continue;
            };
            edit.record_file(id, &under, record.picture, record.modified)?;
            edit.set_missing(id, &under, record.missing)?;
        }
        edit.remove_folder(*other)?;
    }
    Ok(Placed {
        folder: id,
        path,
        inside: PathBuf::new(),
        absorbed: within.into_iter().map(|(id, _)| id).collect(),
    })
}

/// Drops the records of where a picture was before it turned up elsewhere.
fn forget_old_places(edit: &Edit, picture: PictureId) -> Result<()> {
    for file in edit.files_of(picture)? {
        if file.missing {
            edit.forget_file(file.folder, &file.path)?;
        }
    }
    Ok(())
}

/// Reads one file. `None` if it cannot be opened.
fn read_file(job: &Job) -> Option<NewPicture> {
    let picture = if video::is_video(&job.file) {
        probe::describe_video(&job.file)
    } else {
        fs::read(&job.file).and_then(|data| {
            // A decoder that panics on a damaged file must not end the pass.
            panic::catch_unwind(AssertUnwindSafe(|| probe::describe(&job.file, &data)))
                .map_err(|_| io::Error::other("it could not be decoded"))
        })
    };
    picture
        .inspect_err(|error| eprintln!("could not read {}: {error}", job.file.display()))
        .ok()
}

/// By name, without regard to case, with what is in a folder kept together.
fn sort(files: &mut [(RelativePath, Mark)]) {
    files.sort_by_cached_key(|(path, _)| {
        let name = path.as_os_str();
        let folded = name.to_string_lossy().to_lowercase().replace('/', "\0");
        (folded, name.to_os_string())
    });
}

/// The path to keep for a folder the user chose, and where it really is.
fn usable(folder: &Path) -> Result<(PathBuf, PathBuf)> {
    if !folder.is_dir() {
        return refused(format!("{} is not a folder", folder.display()));
    }
    let real = real_path(folder);
    // `..` cannot be taken out of a path by looking at its text.
    let up = folder.components().any(|part| part == Component::ParentDir);
    let path = if up {
        real.clone()
    } else {
        std::path::absolute(folder)?.components().collect()
    };
    Ok((path, real))
}

/// Where a folder is once links are followed, to tell whether two overlap. As
/// it is written, if its drive does not answer.
fn real_path(folder: &Path) -> PathBuf {
    let asked = folder.to_owned();
    let answer = apart::soon(move || fs::canonicalize(asked));
    match answer.recv_timeout(apart::PATIENCE) {
        Ok(Ok(real)) => real,
        _ => folder.to_owned(),
    }
}

fn refused<T>(why: String) -> Result<T> {
    Err(Error::Refused(why))
}
