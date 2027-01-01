//! The folder of downloaded taggers: what is in it, and deleting from it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::download::VERSION;
use super::{BUILT_IN, Failure, Tagger, space};

use crate::data_folders;

/// The settings file in a tagger's folder.
pub(super) use crate::autotag::SETTINGS;

/// How long to wait before each new try after a lost connection. Any progress
/// starts it over.
const WAITS: &[Duration] = &[
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
];
/// A connection that says nothing for this long is taken as lost.
const SILENCE: Duration = Duration::from_secs(30);
/// A download with nothing arriving for this long is said to have stalled,
/// though it is still being tried.
const QUIET: Duration = Duration::from_secs(8);

/// Where taggers are kept and where they come from.
#[derive(Clone, Debug)]
pub struct Store {
    pub(super) folder: PathBuf,
    pub(super) server: String,
    pub(super) free_space: fn(&Path) -> io::Result<u64>,
    pub(super) waits: &'static [Duration],
    pub(super) silence: Duration,
    pub(super) quiet: Duration,
}

/// A tagger that is on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Downloaded {
    pub tagger: &'static Tagger,
    pub folder: PathBuf,
    /// How much room its files take.
    pub bytes: u64,
}

impl Store {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            server: "https://huggingface.co".to_owned(),
            free_space: space::free,
            waits: WAITS,
            silence: SILENCE,
            quiet: QUIET,
        }
    }

    /// Takes its taggers from `server`, for tests.
    #[cfg(test)]
    pub fn at(folder: PathBuf, server: String) -> Self {
        Self {
            server,
            ..Self::new(folder)
        }
    }

    /// The server without the `https://`.
    pub(super) fn host(&self) -> &str {
        let server = self.server.as_str();
        server.split_once("://").map_or(server, |(_, host)| host)
    }

    /// Where this one keeps its taggers.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The taggers' place inside the system's folder for data, beside the
    /// library.
    pub fn default_folder() -> Option<PathBuf> {
        Some(data_folders::place(
            &dirs::data_local_dir()?,
            data_folders::TAGGERS,
        ))
    }

    /// The folder of `tagger`, if it is downloaded.
    pub fn path(&self, tagger: &Tagger) -> Option<PathBuf> {
        Some(self.complete(tagger)).filter(|folder| folder.is_dir())
    }

    /// The built-in taggers on this computer.
    pub fn downloaded(&self) -> Vec<Downloaded> {
        BUILT_IN
            .iter()
            .filter_map(|tagger| {
                let folder = self.path(tagger)?;
                let bytes = size(&folder);
                Some(Downloaded {
                    tagger,
                    folder,
                    bytes,
                })
            })
            .collect()
    }

    /// The room taken by a download of `tagger` that has not finished, or 0 if
    /// none of its files has begun to arrive. Downloading it again carries on
    /// from there, and [`Store::delete`] frees it.
    pub fn unfinished(&self, tagger: &Tagger) -> u64 {
        if self.path(tagger).is_some() {
            return 0;
        }
        let partial = self.partial(tagger);
        // The note of which version it is of is not part of the download.
        let note = fs::metadata(partial.join(VERSION)).map_or(0, |note| note.len());
        size(&partial).saturating_sub(note)
    }

    /// Removes `tagger` and anything left of a download of it. Not while it is
    /// being downloaded: cancel that instead.
    pub fn delete(&self, tagger: &Tagger) -> Result<(), Failure> {
        if !self.folder.is_dir() {
            return Ok(());
        }
        let lock = self.lock_file(tagger).map_err(Failure::file)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Err(Failure::Busy),
            Err(fs::TryLockError::Error(error)) => return Err(Failure::file(error)),
        }
        remove(&self.partial(tagger)).map_err(Failure::file)?;
        // Renamed first, so that a folder half deleted never looks downloaded.
        let deleting = self.deleting(tagger);
        remove(&deleting).map_err(Failure::file)?;
        match fs::rename(self.complete(tagger), &deleting) {
            Ok(()) => remove(&deleting).map_err(Failure::file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Failure::file(error)),
        }
    }

    pub(super) fn complete(&self, tagger: &Tagger) -> PathBuf {
        self.folder.join(tagger.id)
    }

    pub(super) fn partial(&self, tagger: &Tagger) -> PathBuf {
        self.folder.join(format!("{}.partial", tagger.id))
    }

    pub(super) fn deleting(&self, tagger: &Tagger) -> PathBuf {
        self.folder.join(format!("{}.deleting", tagger.id))
    }

    /// Locked by whoever is writing or removing this tagger's files, here or in
    /// another window of the app. It is never removed.
    pub(super) fn lock_file(&self, tagger: &Tagger) -> io::Result<fs::File> {
        fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.folder.join(format!("{}.lock", tagger.id)))
    }
}

/// The bytes in the files of `folder`, or none if there is no such folder.
fn size(folder: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    // Each file is asked for its size: on Windows, what listing the folder says
    // of one that is still being written can be behind.
    entries
        .filter_map(|entry| fs::symlink_metadata(entry.ok()?.path()).ok())
        .filter(|metadata| metadata.is_file())
        .map(|metadata| metadata.len())
        .sum()
}

/// Removes `folder` and what is in it, if it is there.
pub(super) fn remove(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
