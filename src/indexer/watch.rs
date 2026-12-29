//! Notices changes in the folders that are watched, and says when to look.
//!
//! The system only says that something changed. Looking is what "Check for
//! changes" does, for that folder alone. A look waits until the changes have
//! stopped for a moment, and a new or changed file is only taken in once it
//! has stayed the same for a while and can be opened, so that one still being
//! copied or downloaded is not read in half.
//!
//! On a network drive the system does not hear of what other computers do, so
//! a folder there is also looked through now and then. See [`super::poll`].

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use notify::event::{Event, EventKind, ModifyKind};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use super::Mark;
use super::network::is_remote;
use super::poll::{Contents, LONGEST_REST, Poller, Seen};
use super::walk::Walked;
use crate::library::{Folder, FolderId, RelativePath};
use crate::scan::is_image_name;

/// A folder is looked at once it has been quiet for this long.
const QUIET: Duration = Duration::from_millis(500);
/// Or this long after the first change, while changes keep coming.
const LONGEST: Duration = Duration::from_secs(3);
/// How long a file stays the same before it is taken to be whole.
const SETTLE: Duration = Duration::from_secs(1);
/// Longer on a network drive, where a copy can pause.
const SETTLE_REMOTE: Duration = Duration::from_secs(3);
/// The longest between two looks for a file that does not settle.
const SLOWEST: Duration = Duration::from_secs(60);
/// A folder is left alone after a look for this many times as long as the look
/// took, and no less than `REST`, so that a large folder that keeps changing
/// does not keep a core busy.
const RESTS: u32 = 10;
const REST: Duration = Duration::from_secs(1);
/// How often to see whether a watched folder has gone, or come back.
const TICK: Duration = if cfg!(test) {
    Duration::from_millis(200)
} else {
    Duration::from_secs(10)
};

/// What is told of a change: the folder, and whether its watch may have been
/// lost.
type Tell = Arc<dyn Fn(FolderId, bool) + Send + Sync>;

pub struct Watching {
    folders: BTreeMap<FolderId, Watched>,
    tell: Tell,
    tick: Instant,
    /// Whether a folder is on a network drive.
    remote: fn(&Path) -> bool,
}

struct Watched {
    path: PathBuf,
    state: State,
    /// When the first change not yet looked at came, and when to look.
    due: Option<(Instant, Instant)>,
    /// Not looked at before this.
    rest_until: Instant,
    /// Files that were new or changed, and not yet taken in.
    unsettled: HashMap<RelativePath, Unsettled>,
    /// What was in it when last looked at.
    seen: Seen,
}

enum State {
    /// To be watched.
    New,
    /// Watched. The watcher stops when it is dropped.
    On(#[allow(dead_code)] Box<RecommendedWatcher>, Identity),
    /// Watched, on a network drive. Its thread sees to everything, so that
    /// nothing here waits for the server.
    Polled(#[allow(dead_code)] Poller),
    /// The folder is not there.
    Away,
    /// The system would not watch it, which the user has been told.
    Refused,
}

#[derive(Clone, Copy)]
struct Unsettled {
    mark: Mark,
    since: Instant,
    /// Whether it was in the last look.
    seen: bool,
}

impl Watching {
    /// `tell` is called, on a thread of the watcher's, when a folder changes.
    pub fn new(tell: impl Fn(FolderId, bool) + Send + Sync + 'static) -> Self {
        Self {
            folders: BTreeMap::new(),
            tell: Arc::new(tell),
            tick: Instant::now() + TICK,
            remote: is_remote,
        }
    }

    /// Says which folders are to be watched. [`Self::start`] starts on the new
    /// ones.
    pub fn want(&mut self, folders: Vec<Folder>) {
        self.folders.retain(|id, watched| {
            folders
                .iter()
                .any(|f| f.id == *id && f.path == watched.path)
        });
        for folder in folders {
            self.folders.entry(folder.id).or_insert_with(|| Watched {
                path: folder.path,
                state: State::New,
                due: None,
                rest_until: Instant::now(),
                unsettled: HashMap::new(),
                seen: Seen::default(),
            });
        }
    }

    /// Starts watching what is not watched yet. Returns what could not be.
    pub fn start(&mut self) -> Vec<String> {
        let mut problems = Vec::new();
        for (&id, watched) in &mut self.folders {
            if !matches!(watched.state, State::New) {
                continue;
            }
            if (self.remote)(&watched.path) {
                watched.state = State::Polled(poll(id, watched, &self.tell));
                continue;
            }
            watched.state = match watch(id, &watched.path, &self.tell) {
                Ok(watcher) => State::On(Box::new(watcher), identity(&watched.path)),
                Err(_) if !watched.path.is_dir() => State::Away,
                Err(error) => {
                    problems.push(format!(
                        "Could not watch {} for new pictures: {error}",
                        watched.path.display()
                    ));
                    State::Refused
                }
            };
        }
        problems
    }

    /// Tries again those the system would not watch.
    pub fn retry(&mut self) {
        for watched in self.folders.values_mut() {
            if matches!(watched.state, State::Refused) {
                watched.state = State::New;
            }
        }
    }

    pub fn has(&self, folder: FolderId) -> bool {
        self.folders.contains_key(&folder)
    }

    /// Takes note of a change in `folder`.
    pub fn changed(&mut self, folder: FolderId, lost: bool, now: Instant) {
        if let Some(watched) = self.folders.get_mut(&folder) {
            let first = watched.due.map_or(now, |(first, _)| first);
            watched.due = Some((first, (now + QUIET).min(first + LONGEST)));
            if lost && matches!(watched.state, State::On(..) | State::Polled(_)) {
                watched.state = State::New;
            }
        }
    }

    /// Has `folder` looked at, at `at` or sooner.
    pub fn look_at(&mut self, folder: FolderId, at: Instant) {
        if let Some(watched) = self.folders.get_mut(&folder) {
            let (first, due) = watched.due.unwrap_or((at, at));
            watched.due = Some((first, due.min(at)));
        }
    }

    /// Sees, now and then, whether a folder has gone, come back, or been
    /// replaced by another, which the system does not always say.
    pub fn tick(&mut self, now: Instant) {
        if now < self.tick {
            return;
        }
        self.tick = now + TICK;
        for watched in self.folders.values_mut() {
            let changed = match &watched.state {
                State::On(_, then) => !watched.path.is_dir() || identity(&watched.path) != *then,
                State::Away => watched.path.is_dir(),
                State::New | State::Polled(_) | State::Refused => false,
            };
            if changed {
                watched.state = State::New;
                watched.due.get_or_insert((now, now));
            }
        }
    }

    /// When there is next something to do, if nothing changes.
    pub fn next_wake(&self) -> Option<Instant> {
        let due = self
            .folders
            .values()
            .filter_map(|watched| Some(watched.due?.1.max(watched.rest_until)));
        let tick = (!self.folders.is_empty()).then_some(self.tick);
        due.chain(tick).min()
    }

    /// The folders to look at now.
    pub fn take_due(&mut self, now: Instant) -> Vec<FolderId> {
        let mut due = Vec::new();
        for (&id, watched) in &mut self.folders {
            if watched
                .due
                .is_some_and(|(_, at)| at.max(watched.rest_until) <= now)
            {
                watched.due = None;
                due.push(id);
            }
        }
        due
    }

    /// `folder` could not be listed.
    pub fn away(&mut self, folder: FolderId) {
        if let Some(watched) = self.folders.get_mut(&folder)
            // Its own thread sees it come back.
            && !matches!(watched.state, State::Polled(_))
        {
            watched.state = State::Away;
        }
    }

    /// Takes note of what a look at `folder` found, `None` if it could not be
    /// listed.
    pub fn saw(&mut self, folder: FolderId, walked: Option<&Walked>) {
        if let Some(watched) = self.folders.get(&folder)
            && matches!(watched.state, State::Polled(_))
        {
            let contents = Contents::of(walked);
            *watched
                .seen
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = Some(contents);
        }
    }

    /// Whether `file` in `folder`, listed as `mark`, has been so for long
    /// enough to be read.
    pub fn settled(
        &mut self,
        folder: FolderId,
        path: &RelativePath,
        file: &Path,
        mark: Mark,
        now: Instant,
    ) -> bool {
        let Some(watched) = self.folders.get_mut(&folder) else {
            return true;
        };
        // Windows does not let a file be opened while it is being copied, and
        // lists an old size and date for one that is being written. Asking the
        // open file gets the true ones.
        let opened = fs::File::open(file).and_then(|file| file.metadata());
        let true_mark = opened.as_ref().map_or(mark, Mark::of);
        let new = Unsettled {
            mark: true_mark,
            since: now,
            seen: true,
        };
        let entry = watched.unsettled.entry(path.clone()).or_insert(new);
        if entry.mark != true_mark {
            *entry = new;
        }
        entry.seen = true;
        let settle = match watched.state {
            State::Polled(_) => SETTLE_REMOTE,
            _ => SETTLE,
        };
        opened.is_ok()
            && true_mark == mark
            && mark.size > 0
            && now.duration_since(entry.since) >= settle
    }

    /// A look at every folder takes in everything, settled or not.
    pub fn looked_at_everything(&mut self) {
        for watched in self.folders.values_mut() {
            watched.unsettled.clear();
        }
    }

    /// Call after each look at `folder`, which began at `began`.
    pub fn looked(&mut self, folder: FolderId, began: Instant, now: Instant) {
        let Some(watched) = self.folders.get_mut(&folder) else {
            return;
        };
        let mut rest = (now.duration_since(began) * RESTS).max(REST);
        // On a network drive a long look may only mean that the server stopped
        // answering for a while.
        if matches!(watched.state, State::Polled(_)) {
            rest = rest.min(LONGEST_REST);
        }
        watched.rest_until = now + rest;
        // What the look did not ask about is gone or taken in.
        watched.unsettled.retain(|_, entry| entry.seen);
        // Look again for what has not settled, less often as time goes by. An
        // empty file is left until it changes, but not on a network drive,
        // where nothing may say that it did.
        let polled = matches!(watched.state, State::Polled(_));
        let again = watched
            .unsettled
            .values()
            .filter(|entry| entry.mark.size > 0 || polled)
            .map(|entry| began.duration_since(entry.since).clamp(SETTLE, SLOWEST))
            .min();
        for entry in watched.unsettled.values_mut() {
            entry.seen = false;
        }
        if let Some(again) = again {
            self.look_at(folder, now + again);
        }
    }
}

/// Starts the thread of a folder on a network drive. The system is asked to
/// watch it too, for what this computer does, and what some servers tell.
fn poll(id: FolderId, watched: &Watched, tell: &Tell) -> Poller {
    let (root, theirs) = (watched.path.clone(), Arc::clone(tell));
    let tell = Arc::clone(tell);
    Poller::start(
        watched.path.clone(),
        Arc::clone(&watched.seen),
        move |back| tell(id, back),
        // Not being able to is no problem here.
        move || watch(id, &root, &theirs).ok(),
    )
}

fn watch(id: FolderId, root: &Path, tell: &Tell) -> notify::Result<RecommendedWatcher> {
    let tell = Arc::clone(tell);
    // Some systems report paths with the links in them followed.
    let real = fs::canonicalize(root)?;
    let roots = [root.to_owned(), real];
    let mut watcher =
        notify::recommended_watcher(move |event: notify::Result<Event>| match event {
            Ok(event) => {
                if let Some(lost) = matters(&roots, &event) {
                    tell(id, lost);
                }
            }
            Err(_) => tell(id, false),
        })?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok(watcher)
}

/// Whether an event in the folder known by `roots` can change what is in the
/// library, and if so whether the watch may have been lost with it.
fn matters(roots: &[PathBuf], event: &Event) -> Option<bool> {
    // The system lost track, so anything may have happened.
    if event.need_rescan() {
        return Some(false);
    }
    // Reading a file changes nothing, and looking reads.
    if matches!(event.kind, EventKind::Access(_)) {
        return None;
    }
    let root_itself = event.paths.iter().any(|path| roots.contains(path));
    if root_itself {
        let gone = matches!(
            event.kind,
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
        );
        return Some(gone);
    }
    let any = event.paths.is_empty() || event.paths.iter().any(|path| seen(roots, path));
    any.then_some(false)
}

/// Whether what happens at `path` can show in the grid.
fn seen(roots: &[PathBuf], path: &Path) -> bool {
    let hidden = |name: &OsStr| name.as_encoded_bytes().starts_with(b".");
    // Nothing in a hidden folder is listed.
    let inside = roots.iter().find_map(|root| path.strip_prefix(root).ok());
    if inside.is_some_and(|inside| inside.iter().any(hidden)) {
        return false;
    }
    match path.file_name() {
        Some(name) if hidden(name) => false,
        Some(name) if is_image_name(name) => true,
        // It may be a folder of pictures. A file that is not a picture, such
        // as a download on its way, is not of interest.
        _ => !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()),
    }
}

/// What tells a folder from another put in its place.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity(u64, u64);

#[cfg(unix)]
fn identity(folder: &Path) -> Identity {
    use std::os::unix::fs::MetadataExt;

    fs::metadata(folder).map_or(Identity(0, 0), |m| Identity(m.dev(), m.ino()))
}

#[cfg(windows)]
fn identity(folder: &Path) -> Identity {
    use std::os::windows::fs::MetadataExt;

    fs::metadata(folder).map_or(Identity(0, 0), |m| Identity(m.creation_time(), 0))
}

#[cfg(test)]
mod tests {
    use notify::event::{AccessKind, CreateKind, DataChange, RemoveKind};

    use super::*;
    use crate::testing::TempDir;

    fn watching(path: &Path) -> (Watching, FolderId) {
        watching_telling(path, |_, _| {})
    }

    fn watching_telling(
        path: &Path,
        tell: impl Fn(FolderId, bool) + Send + Sync + 'static,
    ) -> (Watching, FolderId) {
        let mut watching = Watching::new(tell);
        let id = FolderId(1);
        watching.want(vec![Folder {
            id,
            path: path.to_owned(),
        }]);
        (watching, id)
    }

    #[test]
    fn a_look_waits_for_quiet_but_not_for_ever() {
        let dir = TempDir::new("watch-quiet");
        let (mut watching, id) = watching(dir.path());
        let start = Instant::now() + Duration::from_secs(1);
        watching.changed(id, false, start);
        assert!(watching.take_due(start).is_empty());
        assert_eq!(watching.take_due(start + QUIET), [id]);
        assert!(watching.take_due(start + LONGEST).is_empty());

        let mut now = start;
        for _ in 0..20 {
            watching.changed(id, false, now);
            if !watching.take_due(now).is_empty() {
                break;
            }
            now += QUIET / 2;
        }
        assert_eq!(now - start, LONGEST);
    }

    #[test]
    fn a_file_settles_once_it_stops_changing() {
        let dir = TempDir::new("watch-settle");
        let file = dir.path().join("a.png");
        let path = RelativePath::new(Path::new("a.png")).unwrap();
        let write = |contents: &str| {
            fs::write(&file, contents).unwrap();
            Mark::of(&fs::metadata(&file).unwrap())
        };
        let (mut watching, id) = watching(dir.path());
        let start = Instant::now();
        let look = |watching: &mut Watching, mark, after| {
            let now = start + after;
            let settled = watching.settled(id, &path, &file, mark, now);
            watching.looked(id, now, now);
            settled
        };

        let half = write("12");
        assert!(!look(&mut watching, half, Duration::ZERO));
        // Looked at again soon after, without any event.
        assert!(watching.next_wake().is_some());
        let whole = write("1234");
        assert!(!look(&mut watching, whole, SETTLE));
        assert!(!look(&mut watching, whole, SETTLE * 3 / 2));
        // Listed as it was, as Windows may for a file that is being written.
        assert!(!look(&mut watching, half, SETTLE * 2));
        assert!(look(&mut watching, whole, SETTLE * 2));

        // An empty one is not looked for again until something happens.
        let empty = write("");
        let mut watching = self::watching(dir.path()).0;
        assert!(!look(&mut watching, empty, Duration::ZERO));
        assert!(!look(&mut watching, empty, SETTLE * 5));
        assert_eq!(watching.take_due(start + SLOWEST * 2), []);
    }

    #[test]
    fn a_large_folder_is_left_alone_for_a_while() {
        let dir = TempDir::new("watch-rest");
        let (mut watching, id) = watching(dir.path());
        let began = Instant::now();
        let took = Duration::from_millis(400);
        watching.looked(id, began, began + took);
        watching.changed(id, false, began + took);
        assert!(watching.take_due(began + took + QUIET).is_empty());
        assert_eq!(watching.take_due(began + took + took * RESTS), [id]);
    }

    #[test]
    fn a_folder_on_a_network_drive_has_a_thread_of_its_own() {
        let dir = TempDir::new("watch-remote");
        let (tell, told) = std::sync::mpsc::channel();
        let (mut watching, id) = watching_telling(dir.path(), move |id, _| {
            let _ = tell.send(id);
        });
        watching.remote = |_| true;
        assert!(watching.start().is_empty());
        assert!(matches!(watching.folders[&id].state, State::Polled(_)));

        // The library looked, and found nothing there.
        let walked = crate::indexer::walk::walk(dir.path(), || ()).unwrap();
        watching.saw(id, Some(&walked));
        fs::write(dir.path().join("a.png"), "a").unwrap();
        assert_eq!(told.recv_timeout(Duration::from_secs(30)), Ok(id));

        // Its own thread sees it go and come back, not the tick.
        watching.away(id);
        assert!(matches!(watching.folders[&id].state, State::Polled(_)));
        watching.changed(id, true, Instant::now());
        assert!(matches!(watching.folders[&id].state, State::New));
    }

    #[test]
    fn a_long_look_at_a_network_drive_does_not_put_off_the_next_for_long() {
        let dir = TempDir::new("watch-remote-rest");
        let (mut watching, id) = watching(dir.path());
        watching.remote = |_| true;
        assert!(watching.start().is_empty());
        let began = Instant::now();
        let ended = began + Duration::from_secs(600);
        watching.looked(id, began, ended);
        watching.changed(id, false, ended);
        assert_eq!(watching.take_due(ended + LONGEST_REST.max(QUIET)), [id]);
    }

    #[test]
    fn an_empty_file_on_a_network_drive_is_looked_for_again() {
        let dir = TempDir::new("watch-remote-empty");
        let file = dir.path().join("a.png");
        fs::write(&file, "").unwrap();
        let path = RelativePath::new(Path::new("a.png")).unwrap();
        let mark = Mark::of(&fs::metadata(&file).unwrap());
        let (mut watching, id) = watching(dir.path());
        watching.remote = |_| true;
        assert!(watching.start().is_empty());
        let now = Instant::now();
        assert!(!watching.settled(id, &path, &file, mark, now));
        watching.looked(id, now, now);
        assert_eq!(watching.take_due(now + SLOWEST), [id]);
    }

    #[test]
    fn only_what_can_show_is_of_interest() {
        let dir = TempDir::new("watch-matters");
        let root = dir.path().to_owned();
        fs::write(root.join("notes.txt"), b"").unwrap();
        fs::create_dir(root.join("more.pictures")).unwrap();
        let roots = [root.clone()];
        let event = |kind, name: &str| Event::new(kind).add_path(root.join(name));
        let created = EventKind::Create(CreateKind::File);
        let written = EventKind::Modify(ModifyKind::Data(DataChange::Content));

        for name in ["a.png", "sub/b.GIF", "more.pictures", "gone.tmp"] {
            assert_eq!(
                matters(&roots, &event(created, name)),
                Some(false),
                "{name}"
            );
        }
        for name in ["notes.txt", ".a.png", ".hidden/a.png", "sub/.DS_Store"] {
            assert_eq!(matters(&roots, &event(written, name)), None, "{name}");
        }
        let read = EventKind::Access(AccessKind::Any);
        assert_eq!(matters(&roots, &event(read, "a.png")), None);
        let removed = Event::new(EventKind::Remove(RemoveKind::Folder)).add_path(root.clone());
        assert_eq!(matters(&roots, &removed), Some(true));
    }
}
