//! The library: every picture the user has added, and what they have said about
//! it, kept in one SQLite file.
//!
//! A picture is known by a hash of its contents, so its tags stay with it when
//! the file is renamed or moved, and identical files share them. Where the
//! files are is recorded apart from that: each added folder's location once,
//! and every file relative to it, so that a library can move between computers.
//!
//! Tags cannot be made again, so the file belongs in the data folder, not the
//! cache. It is copied before its layout is upgraded, and [`Library::backup_if_due`]
//! copies it once a day.
//!
//! Changes are made through [`Library::edit`], all or nothing. Reading is done
//! through [`Records`], on the library or in the middle of an edit.
//!
//! A `Library` is one connection. A thread that needs one opens its own.

mod automatic;
mod backup;
mod deleted;
mod edit;
mod merged;
mod path;
mod portable;
mod queue;
mod read;
mod schema;
#[cfg(test)]
mod tests;
mod types;

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use crate::data_folders;

// Some are for the tagger runs still to be built.
#[allow(unused_imports)]
pub use automatic::{
    Applying, Automatic, Recorded, SCORE_FLOOR, TagScore, TaggedBy, TaggerResult, UNSURE_MARGIN,
};
pub use deleted::{DeletedImplication, DeletedRecord, DeletedTag};
pub use edit::Edit;
pub use merged::{MergeRecord, MergedImplication, MergedName, MergedTagging, NameScores, Score};
pub use path::RelativePath;
pub use portable::{ExportedFile, ExportedFolder, Merged, UNVERIFIED};
pub use read::{Records, TaggerLook, TaggingRun, Waiting};
pub use types::{
    Alias, Category, ContentHash, FileRecord, Folder, FolderId, Implication, Kind, NewPicture,
    Picture, PictureId, PictureTag, Rating, SavedSearch, Source, Tag, TagId, TaggerId, Tagging,
    tag_name,
};

/// How long a write waits for another connection to finish its own.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);
/// Held while a library is opened. Making or upgrading one takes several steps,
/// and at first launch the app's threads all want it at once. Another of them
/// would see it half made, or be turned away without waiting.
static OPENING: Mutex<()> = Mutex::new(());
/// How many edits are waiting for their turn to write. A long job made of many
/// short ones lets them in between: see [`let_others_write`].
static WAITING: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug)]
pub enum Error {
    Database(rusqlite::Error),
    Io(io::Error),
    /// The file is a database, but not one of this app's.
    NotALibrary,
    /// The library was written by a newer version of the app.
    Newer {
        found: u32,
        supported: u32,
    },
    /// What was asked for cannot be done. Says why, for the user.
    Refused(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "the library database failed: {error}"),
            Self::Io(error) => write!(f, "the library could not be read or written: {error}"),
            Self::NotALibrary => write!(f, "this file is not a Teko library"),
            Self::Newer { found, supported } => write!(
                f,
                "this library was made by a newer version of Teko \
                 (layout {found}, this version knows {supported}); update the app to open it"
            ),
            Self::Refused(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub struct Library {
    db: Connection,
    file: PathBuf,
}

impl Library {
    /// The library's place inside the system's folder for data.
    pub fn default_file() -> Option<PathBuf> {
        // The local folder: on Windows the other one may be copied between
        // computers while the database is in use.
        Some(data_folders::place(
            &dirs::data_local_dir()?,
            data_folders::LIBRARY,
        ))
    }

    /// Writes all of the library in `file` into that one file, so that it can
    /// be moved. Fails while anything else has it open. Returns false, and
    /// leaves it alone, if it is not one of this app's.
    pub fn settle(file: &Path) -> Result<bool> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Connection::open_with_flags(file, flags)?;
        db.busy_timeout(Duration::ZERO)?;
        // Set before anything is read, so that reading takes the file for this
        // connection alone.
        db.pragma_update_and_check(None, "locking_mode", "EXCLUSIVE", |_| Ok(()))?;
        match schema::version(&db, schema::MIGRATIONS) {
            Ok(_) | Err(Error::Newer { .. }) => {}
            Err(Error::NotALibrary) => return Ok(false),
            Err(error) => return Err(error),
        }
        // Closing removes the log, once all of it is in the file.
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        db.close().map_err(|(_, error)| error)?;
        Ok(true)
    }

    /// Opens the library in `file`, making an empty one if there is none, and
    /// upgrading an older one after making a copy of it.
    pub fn open(file: &Path) -> Result<Self> {
        Self::open_with(file, schema::MIGRATIONS)
    }

    fn open_with(file: &Path, migrations: &[&str]) -> Result<Self> {
        // It guards no data, so a panic elsewhere does not spoil it.
        let _opening = OPENING.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let db = Connection::open(file)?;
        db.busy_timeout(BUSY_TIMEOUT)?;
        let mut library = Self {
            db,
            file: file.to_owned(),
        };
        // Looked at before anything is written, so that a file which is not
        // ours, or too new, is left as it was.
        let version = schema::version(&library.db, migrations)?;
        // With a write-ahead log, readers do not wait for a writer. A full
        // sync makes each change last through a power cut.
        library
            .db
            .pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        library.db.pragma_update(None, "synchronous", "FULL")?;
        if (version as usize) < migrations.len() {
            if version > 0 {
                library.back_up_before_upgrade(version)?;
            }
            // Off while upgrading, so that a table can be rebuilt. Checked
            // again before the upgrade is kept.
            library.db.pragma_update(None, "foreign_keys", false)?;
            schema::upgrade(&mut library.db, migrations)?;
        }
        library.db.pragma_update(None, "foreign_keys", true)?;
        Ok(library)
    }

    /// Where the library is, to open another connection to it.
    pub fn path(&self) -> &Path {
        &self.file
    }

    /// Another connection to this library, only for reading, so that several
    /// threads can read it at once. What each sees can differ if the library is
    /// being written to.
    pub fn reader(&self) -> Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Connection::open_with_flags(&self.file, flags)?;
        db.busy_timeout(BUSY_TIMEOUT)?;
        Ok(Self {
            db,
            file: self.file.clone(),
        })
    }

    /// Makes several changes as one. If `change` fails, or the app stops before
    /// this returns, none of them are made.
    pub fn edit<T>(&mut self, change: impl FnOnce(&Edit) -> Result<T>) -> Result<T> {
        // Immediate takes the write lock at the start. Taking it part way
        // through can fail without waiting.
        WAITING.fetch_add(1, Ordering::SeqCst);
        let transaction = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate);
        WAITING.fetch_sub(1, Ordering::SeqCst);
        let edit = Edit::new(transaction?);
        let value = change(&edit)?;
        edit.commit()?;
        Ok(value)
    }
}

/// Waits until no edit is waiting to write. SQLite's waiting writers only look
/// every so often, so one that writes again at once would keep them out.
fn let_others_write() {
    while WAITING.load(Ordering::SeqCst) > 0 {
        thread::sleep(Duration::from_millis(1));
    }
}

/// Seconds since 1970.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}
