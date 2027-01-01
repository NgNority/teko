//! Where Teko keeps its things inside the system's folders, and the move from
//! the folders of booru-manager, which the app was called up to version 0.1.0.
//!
//! Each thing is moved by one rename, so it is never half moved, copied or
//! written over. Whatever cannot be moved, such as while booru-manager is open,
//! is used where it is and moved at a later start. Files in the old folders that
//! are not the app's stay there.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::library::Library;

/// The app's folder inside each of the system's folders.
const FOLDER: &str = "teko";
/// What it was before the app was renamed.
const OLD_FOLDER: &str = "booru-manager";

/// The names of what is kept.
pub const SETTINGS: &str = "settings.txt";
pub const SEARCHES: &str = "searches.txt";
pub const LIBRARY: &str = "library.db";
pub const TAGGERS: &str = "taggers";
pub const THUMBNAILS: &str = "thumbnails";

/// Whether there is anything at `path`, also a link that leads nowhere.
fn there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// The place of `name` inside `base`, one of the system's folders: in Teko's
/// folder, unless it is still in the old one.
pub fn place(base: &Path, name: &str) -> PathBuf {
    let new = base.join(FOLDER).join(name);
    let old = base.join(OLD_FOLDER).join(name);
    if !there(&new) && there(&old) {
        old
    } else {
        new
    }
}

/// Moves what booru-manager kept into Teko's folders. To be called before any
/// of it is read.
pub fn carry_over() {
    if let (Some(config), Some(data), Some(cache)) = (
        dirs::config_dir(),
        dirs::data_local_dir(),
        dirs::cache_dir(),
    ) && let Err(error) = move_over(&config, &data, &cache)
    {
        eprintln!("booru-manager's files are used where they are: {error}");
    }
}

/// [`carry_over`] between the given folders for settings, data and caches, which
/// may be the same ones.
fn move_over(config: &Path, data: &Path, cache: &Path) -> crate::library::Result<()> {
    let old_folders = [config, data, cache].map(|base| base.join(OLD_FOLDER));
    if !old_folders.iter().any(|folder| folder.is_dir()) {
        return Ok(());
    }
    // Two copies of the app starting at once take turns, so that neither looks
    // for a thing while the other is moving it. Closing the file unlocks it.
    fs::create_dir_all(data.join(FOLDER))?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join(FOLDER).join("moving.lock"))?;
    lock.lock()?;

    let old_library = data.join(OLD_FOLDER).join(LIBRARY);
    // While booru-manager is open, nothing is moved from under it. This fails
    // then.
    let ours = old_library.is_file() && Library::settle(&old_library)?;
    // A log that could not be folded in is part of the library, and one rename
    // moves one file.
    let log = old_library.with_extension("db-wal");
    if ours && fs::metadata(&log).map_or(true, |log| log.len() == 0) {
        move_one(data, LIBRARY);
        // An index of the log that a crash can leave, of no use by itself.
        if !there(&old_library) {
            let _ = fs::remove_file(old_library.with_extension("db-shm"));
        }
    }
    // What lies beside the library goes only once no library is left there.
    if !there(&old_library) {
        move_one(data, "backups");
        move_one(data, crate::tag_files::DECLINED);
    }
    move_one(data, TAGGERS);
    move_one(config, SETTINGS);
    move_one(config, SEARCHES);
    move_one(cache, THUMBNAILS);
    // Only an empty folder can be removed this way.
    for folder in &old_folders {
        let _ = fs::remove_dir(folder);
    }
    Ok(())
}

/// Moves `name` from the old folder in `base` to the new one, unless there is
/// something of that name there already.
fn move_one(base: &Path, name: &str) {
    let old = base.join(OLD_FOLDER).join(name);
    let new = base.join(FOLDER).join(name);
    if !there(&old) || there(&new) {
        return;
    }
    let moved = fs::create_dir_all(base.join(FOLDER)).and_then(|()| fs::rename(&old, &new));
    if let Err(error) = moved
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!("{} is used where it is: {error}", old.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Records;
    use crate::testing::TempDir;

    /// The three folders of a system that keeps them apart, as Linux does.
    struct System {
        dir: TempDir,
    }

    impl System {
        fn new(label: &str) -> Self {
            Self {
                dir: TempDir::new(label),
            }
        }

        fn base(&self, which: &str) -> PathBuf {
            self.dir.path().join(which)
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn read(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.dir.path().join(path)).ok()
        }

        fn has(&self, path: &str) -> bool {
            self.dir.path().join(path).exists()
        }

        fn carry_over(&self) {
            let [config, data, cache] = ["config", "data", "cache"].map(|name| self.base(name));
            let _ = move_over(&config, &data, &cache);
        }

        /// Makes an old library that remembers `search`.
        fn library(&self, search: &str) -> Library {
            let mut library = Library::open(&self.base("data/booru-manager/library.db")).unwrap();
            library
                .edit(|edit| edit.save_search("mine", search))
                .unwrap();
            library
        }
    }

    fn searches(file: &Path) -> Vec<String> {
        let library = Library::open(file).unwrap();
        let saved = library.saved_searches().unwrap();
        saved.into_iter().map(|saved| saved.search).collect()
    }

    #[test]
    fn everything_is_moved_to_the_new_folders() {
        let system = System::new("carry-over");
        drop(system.library("sky"));
        system.write("config/booru-manager/settings.txt", "muted = 1\n");
        system.write("config/booru-manager/searches.txt", "sea\n");
        system.write("data/booru-manager/backups/daily-1.db", "a copy");
        system.write("data/booru-manager/declined-text-files.txt", "a.txt");
        system.write("data/booru-manager/taggers/one/tags.csv", "sky");
        system.write("cache/booru-manager/thumbnails/ab/cd", "a picture");

        system.carry_over();

        assert_eq!(searches(&system.base("data/teko/library.db")), ["sky"]);
        for (path, text) in [
            ("config/teko/settings.txt", "muted = 1\n"),
            ("config/teko/searches.txt", "sea\n"),
            ("data/teko/backups/daily-1.db", "a copy"),
            ("data/teko/declined-text-files.txt", "a.txt"),
            ("data/teko/taggers/one/tags.csv", "sky"),
            ("cache/teko/thumbnails/ab/cd", "a picture"),
        ] {
            assert_eq!(system.read(path).as_deref(), Some(text), "{path}");
        }
        for gone in [
            "config/booru-manager",
            "data/booru-manager",
            "cache/booru-manager",
        ] {
            assert!(!system.has(gone), "{gone}");
        }
        // A second start finds nothing to do.
        system.carry_over();
        assert_eq!(searches(&system.base("data/teko/library.db")), ["sky"]);
    }

    #[test]
    fn a_new_computer_gets_no_folders_from_it() {
        let system = System::new("carry-over-new");
        system.carry_over();
        assert!(!system.has("data"));
        assert_eq!(
            place(&system.base("data"), LIBRARY),
            system.base("data/teko/library.db")
        );
    }

    #[test]
    fn files_of_other_apps_stay_where_they_are() {
        let system = System::new("carry-over-others");
        system.write("data/booru-manager/notes.txt", "not ours");
        system.write("data/booru-manager/settings.txt", "muted = 1\n");
        // As on a Mac, where the settings and the data share a folder.
        let shared = system.base("data");
        move_over(&shared, &shared, &system.base("cache")).unwrap();
        assert_eq!(
            system.read("data/booru-manager/notes.txt").as_deref(),
            Some("not ours")
        );
        assert!(system.has("data/teko/settings.txt"));
        assert!(!system.has("data/teko/notes.txt"));
    }

    #[test]
    fn a_library_that_is_not_ours_stays() {
        let system = System::new("carry-over-foreign");
        let file = system.base("data/booru-manager/library.db");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let other = rusqlite::Connection::open(&file).unwrap();
        other.execute_batch("CREATE TABLE theirs (a)").unwrap();
        drop(other);
        let before = fs::read(&file).unwrap();
        system.carry_over();
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(!system.has("data/teko/library.db"));
    }

    #[test]
    fn nothing_is_moved_while_the_library_is_open() {
        let system = System::new("carry-over-open");
        let open = system.library("sky");
        system.write("config/booru-manager/settings.txt", "muted = 1\n");

        system.carry_over();

        assert!(system.has("data/booru-manager/library.db"));
        assert!(!system.has("data/teko/library.db"));
        assert!(!system.has("config/teko/settings.txt"));
        // Meanwhile it is used where it is.
        assert_eq!(
            place(&system.base("data"), LIBRARY),
            system.base("data/booru-manager/library.db")
        );
        assert_eq!(open.saved_searches().unwrap().len(), 1);

        drop(open);
        system.carry_over();
        assert_eq!(searches(&system.base("data/teko/library.db")), ["sky"]);
        assert!(system.has("config/teko/settings.txt"));
    }

    #[test]
    fn what_was_still_in_the_log_comes_along() {
        let system = System::new("carry-over-log");
        // As a crash leaves it: the latest change only in the log.
        let mut running = Library::open(&system.base("running/library.db")).unwrap();
        running
            .edit(|edit| edit.save_search("mine", "sky"))
            .unwrap();
        fs::create_dir_all(system.base("data/booru-manager")).unwrap();
        for name in ["library.db", "library.db-wal", "library.db-shm"] {
            fs::copy(
                system.base("running").join(name),
                system.base("data/booru-manager").join(name),
            )
            .unwrap();
        }
        assert!(
            fs::metadata(system.base("data/booru-manager/library.db-wal"))
                .unwrap()
                .len()
                > 0
        );

        system.carry_over();

        assert_eq!(searches(&system.base("data/teko/library.db")), ["sky"]);
        assert!(!system.has("data/booru-manager"));
    }

    #[test]
    fn nothing_is_written_over() {
        let system = System::new("carry-over-both");
        drop(system.library("old"));
        let mut new = Library::open(&system.base("data/teko/library.db")).unwrap();
        new.edit(|edit| edit.save_search("mine", "new")).unwrap();
        drop(new);
        system.write("config/booru-manager/settings.txt", "old");
        system.write("config/teko/settings.txt", "new");
        system.write("data/booru-manager/backups/daily-1.db", "the old one's");

        system.carry_over();

        assert_eq!(searches(&system.base("data/teko/library.db")), ["new"]);
        assert_eq!(
            searches(&system.base("data/booru-manager/library.db")),
            ["old"]
        );
        assert_eq!(
            system.read("config/teko/settings.txt").as_deref(),
            Some("new")
        );
        assert_eq!(
            system.read("config/booru-manager/settings.txt").as_deref(),
            Some("old")
        );
        assert!(system.has("data/booru-manager/backups/daily-1.db"));
    }
}
