//! Looks now and then at a watched folder on a network drive, since the system
//! does not hear of what another computer puts there.
//!
//! Each such folder has a thread of its own, so that asking a server that does
//! not answer holds up nothing else. What it finds is looked at and read by the
//! library's thread, as for any folder, which does wait for a server that stops
//! answering meanwhile (issue #120). Mostly this one only asks whether a folder inside
//! has a new date, which it has once something is added to it, removed or
//! renamed. Now and then it lists everything, for what that misses, such as a
//! file edited where it is.
//!
//! The system may keep an old listing of a network folder for a while after it
//! tells the new date, so after a change everything is listed a few more times.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use super::walk::{self, Walked};

/// How often the folders' dates are asked for.
const LOOK: Duration = if cfg!(test) {
    Duration::from_millis(100)
} else {
    Duration::from_secs(15)
};
/// How often everything is listed when nothing stirs.
const LIST: Duration = if cfg!(test) {
    Duration::from_secs(2)
} else {
    Duration::from_secs(5 * 60)
};
/// After a change, everything is listed again after [`LOOK`], then after twice
/// as long, and so on, this many times.
const FOLLOW_UPS: u32 = 4;
/// A drive that is slow to answer is asked less often: these many times as long
/// as the asking took goes by before the next.
const LOOK_REST: u32 = 10;
const LIST_REST: u32 = 20;
/// But no longer than this, except between listings when nothing stirs. An
/// answer is also long in coming when a server stops for a while, which says
/// nothing of how long the next will take.
pub const LONGEST_REST: Duration = if cfg!(test) {
    Duration::from_millis(400)
} else {
    Duration::from_secs(60)
};

/// What a folder held when it was listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contents {
    /// It could not be listed.
    Gone,
    /// How many pictures, and a sum over their names, sizes and dates that does
    /// not depend on the order they were listed in.
    Files(usize, u64),
}

impl Contents {
    pub fn of(walked: Option<&Walked>) -> Self {
        let Some(walked) = walked else {
            return Self::Gone;
        };
        let sum = walked.files.iter().fold(0u64, |sum, (path, mark)| {
            let mut hasher = DefaultHasher::new();
            (path.as_os_str(), mark.size, mark.modified).hash(&mut hasher);
            sum.wrapping_add(hasher.finish())
        });
        Self::Files(walked.files.len(), sum)
    }
}

/// What the library last found in the folder, once it has looked.
pub type Seen = Arc<Mutex<Option<Contents>>>;

/// The thread stops, in its own time, when this is dropped.
pub struct Poller {
    _stop: Sender<()>,
}

impl Poller {
    /// Calls `tell` when `root` no longer holds what was `seen`, saying whether
    /// it had been gone and is back. `hear` sets up what the system can tell of
    /// the folder, which is kept as long as the thread runs.
    pub fn start<W>(
        root: PathBuf,
        seen: Seen,
        tell: impl Fn(bool) + Send + 'static,
        hear: impl FnOnce() -> W + Send + 'static,
    ) -> Self {
        let (stop, stopped) = mpsc::channel();
        let started = thread::Builder::new()
            .name("network folder".to_owned())
            .spawn(move || {
                let _heard = hear();
                run(&root, &seen, &stopped, &tell);
            });
        if let Err(error) = started {
            eprintln!("could not watch a network folder: {error}");
        }
        Self { _stop: stop }
    }
}

/// When to list everything again.
#[derive(Default)]
struct Pace {
    /// How many of the [`FOLLOW_UPS`] are still to come.
    left: u32,
}

impl Pace {
    /// How long until the next listing, after one that `took` this long.
    /// `stirred` is whether it showed a change, or a new date led to it.
    fn after(&mut self, stirred: bool, took: Duration) -> Duration {
        if stirred {
            self.left = FOLLOW_UPS;
        }
        let rest = took * LIST_REST;
        match self.left {
            0 => LIST.max(rest),
            left => {
                self.left -= 1;
                let gap = LOOK * (1 << (FOLLOW_UPS - left));
                gap.max(rest.min(LONGEST_REST))
            }
        }
    }
}

/// How long until the dates are asked for again, after asking or listing
/// `took` this long.
fn look_wait(took: Duration) -> Duration {
    LOOK.max((took * LOOK_REST).min(LONGEST_REST))
}

fn run(root: &Path, seen: &Seen, stopped: &Receiver<()>, tell: &dyn Fn(bool)) {
    // The folders of the last listing, with their dates.
    let mut folders: Vec<(PathBuf, Option<SystemTime>)> = Vec::new();
    let mut wait = LOOK;
    let mut list_at = Instant::now();
    let mut pace = Pace::default();
    while stopped.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
        let last = || *seen.lock().unwrap_or_else(|poison| poison.into_inner());
        if last().is_none() {
            continue;
        }
        let began = Instant::now();
        let unchanged = !folders.is_empty()
            && folders
                .iter()
                .all(|(folder, then)| then.is_some() && date(folder) == *then);
        if began < list_at && unchanged {
            wait = look_wait(began.elapsed());
            continue;
        }
        // The first listing, which has no dates to go by, is not a change.
        let dated = !folders.is_empty() && !unchanged;
        folders.clear();
        // Each date is asked for before the folder is listed, so that what
        // comes in between is noticed the next time.
        let walked = walk::walk_noting(
            root,
            |folder| folders.push((folder.to_owned(), date(folder))),
            || (),
        );
        if walked.is_err() {
            folders.clear();
        }
        let found = Contents::of(walked.ok().as_ref());
        let took = began.elapsed();
        // Asked again, as the library may have looked meanwhile.
        let known = last();
        let changed = known != Some(found);
        if changed {
            tell(known == Some(Contents::Gone));
        }
        wait = look_wait(took);
        list_at = Instant::now() + pace.after(changed || dated, took);
    }
}

fn date(folder: &Path) -> Option<SystemTime> {
    fs::metadata(folder).and_then(|data| data.modified()).ok()
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;
    use crate::testing::TempDir;

    /// A poller that hears nothing from the system, as for what another
    /// computer does.
    struct Test {
        dir: TempDir,
        seen: Seen,
        told: Receiver<bool>,
        _poller: Poller,
    }

    impl Test {
        fn new(label: &str) -> Self {
            let dir = TempDir::new(label);
            fs::create_dir_all(dir.path().join("pictures/sub")).unwrap();
            fs::write(dir.path().join("pictures/a.png"), "a").unwrap();
            let seen = Seen::default();
            let (tell, told) = mpsc::channel();
            let poller = Poller::start(
                dir.path().join("pictures"),
                Arc::clone(&seen),
                move |back| {
                    let _ = tell.send(back);
                },
                || (),
            );
            Self {
                dir,
                seen,
                told,
                _poller: poller,
            }
        }

        fn path(&self, path: &str) -> PathBuf {
            self.dir.path().join(path)
        }

        /// What the library does when told.
        fn look(&self) {
            let walked = walk::walk(&self.path("pictures"), || ()).ok();
            *self.seen.lock().unwrap() = Some(Contents::of(walked.as_ref()));
        }

        fn told(&self) -> bool {
            self.told.recv_timeout(Duration::from_secs(30)).unwrap()
        }

        /// Nothing is said over a few looks and a listing.
        fn quiet(&self) {
            while self.told.try_recv().is_ok() {}
            assert!(self.told.recv_timeout(LIST * 2).is_err());
        }
    }

    #[test]
    fn a_change_is_followed_up_in_case_the_listing_lags_behind() {
        let mut pace = Pace::default();
        let quick = Duration::ZERO;
        assert_eq!(pace.after(false, quick), LIST);
        // A new date, though the listing may not show why yet.
        assert_eq!(pace.after(true, quick), LOOK);
        for times in [2, 4, 8] {
            assert_eq!(pace.after(false, quick), LOOK * times);
        }
        assert_eq!(pace.after(false, quick), LIST);
        assert_eq!(pace.after(false, quick), LIST);
        // A slow drive is listed less often.
        assert_eq!(pace.after(false, LIST), LIST * LIST_REST);
    }

    #[test]
    fn a_server_that_stopped_for_a_while_is_not_left_alone_for_long_after() {
        let stall = Duration::from_secs(600);
        assert_eq!(look_wait(Duration::ZERO), LOOK);
        assert_eq!(look_wait(stall), LONGEST_REST);
        let mut pace = Pace::default();
        assert_eq!(pace.after(true, stall), LONGEST_REST);
    }

    #[test]
    fn what_appears_and_goes_is_noticed_without_the_system_saying() {
        let test = Test::new("poll-new");
        test.look();
        test.quiet();

        fs::write(test.path("pictures/sub/b.png"), "b").unwrap();
        assert!(!test.told());
        test.look();
        test.quiet();

        fs::remove_file(test.path("pictures/a.png")).unwrap();
        assert!(!test.told());
    }

    #[test]
    fn a_file_edited_where_it_is_is_noticed_in_the_end() {
        let test = Test::new("poll-edit");
        test.look();
        test.quiet();
        // No folder gets a new date from this.
        let mut file = File::options()
            .append(true)
            .open(test.path("pictures/a.png"))
            .unwrap();
        std::io::Write::write_all(&mut file, b"more").unwrap();
        drop(file);
        assert!(!test.told());
    }

    #[test]
    fn nothing_is_said_before_the_library_has_looked() {
        let test = Test::new("poll-unseen");
        assert!(test.told.recv_timeout(LOOK * 5).is_err());
    }

    #[test]
    fn a_folder_that_goes_and_comes_back_is_noticed() {
        let test = Test::new("poll-gone");
        test.look();
        fs::rename(test.path("pictures"), test.path("elsewhere")).unwrap();
        assert!(!test.told());
        test.look();
        test.quiet();

        fs::rename(test.path("elsewhere"), test.path("pictures")).unwrap();
        assert!(test.told(), "back");
    }
}
