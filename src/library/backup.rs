//! Whole copies of the library, taken while it is in use.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{Error, Library, Result, now};

const DAY: u64 = 24 * 60 * 60;
/// How many daily copies are kept.
const DAILY: usize = 7;
/// How many copies from before an upgrade are kept.
const UPGRADES: usize = 3;

impl Library {
    /// Writes a copy of the library to `to`, as it is at this moment. It never
    /// writes over a file that is already there.
    pub fn snapshot(&self, to: &Path) -> Result<()> {
        if to.try_exists()? {
            return Err(Error::Refused(format!("{} already exists", to.display())));
        }
        // Written under another name first, so that half a copy is never taken
        // for a whole one.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut part = to.as_os_str().to_owned();
        part.push(format!(".{}-{number}.part", std::process::id()));
        let part = PathBuf::from(part);
        remove_if_there(&part)?;
        let name = part.to_str().ok_or_else(|| {
            Error::Refused(format!("{} is not a name SQLite can take", to.display()))
        })?;
        let written = self
            .db
            .execute("VACUUM INTO ?1", [name])
            .map_err(Error::from)
            // SQLite may leave the copy in the system's memory for a while.
            .and_then(|_| Ok(fs::File::options().write(true).open(&part)?.sync_all()?))
            .and_then(|()| Ok(fs::rename(&part, to)?));
        if written.is_err() {
            let _ = fs::remove_file(&part);
        }
        written
    }

    /// Where the automatic copies are.
    pub fn backup_folder(&self) -> PathBuf {
        self.file.with_file_name("backups")
    }

    /// Takes today's copy, if a day has passed since the last one, and drops the
    /// oldest ones. Returns the copy made. An empty library is not copied, so
    /// that it never pushes out a copy with something in it.
    ///
    /// This can take a few seconds on a large library, so call it off the UI
    /// thread.
    pub fn backup_if_due(&self) -> Result<Option<PathBuf>> {
        self.backup_if_due_at(now() as u64)
    }

    pub(super) fn backup_if_due_at(&self, now: u64) -> Result<Option<PathBuf>> {
        let holds_something: bool = self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM pictures) OR EXISTS (SELECT 1 FROM tags)",
            [],
            |row| row.get(0),
        )?;
        let folder = self.backup_folder();
        let newest = backups(&folder, "daily-")?.pop();
        let recent = newest.is_some_and(|(taken, _)| now.abs_diff(taken) < DAY);
        if !holds_something || recent {
            return Ok(None);
        }
        self.back_up(&folder, "daily-", now, DAILY).map(Some)
    }

    /// Copies a library of layout `version` before it is upgraded.
    pub(super) fn back_up_before_upgrade(&self, version: u32) -> Result<PathBuf> {
        let prefix = format!("upgrade-from-{version}-");
        self.back_up(&self.backup_folder(), &prefix, now() as u64, UPGRADES)
    }

    fn back_up(&self, folder: &Path, prefix: &str, now: u64, keep: usize) -> Result<PathBuf> {
        fs::create_dir_all(folder)?;
        // The time comes last in the name, padded so that names sort by it.
        let file = folder.join(format!("{prefix}{now:012}.db"));
        if !file.try_exists()? {
            self.snapshot(&file)?;
        }
        let kind = prefix.split('-').next().unwrap_or(prefix);
        let others: Vec<_> = backups(folder, &format!("{kind}-"))?
            .into_iter()
            .filter(|(_, other)| *other != file)
            .collect();
        let extra = (others.len() + 1).saturating_sub(keep);
        for (_, old) in &others[..extra] {
            remove_if_there(old)?;
        }
        Ok(file)
    }
}

/// The copies in `folder` whose names start with `prefix`, oldest first, each
/// with the time it was taken.
pub(super) fn backups(folder: &Path, prefix: &str) -> io::Result<Vec<(u64, PathBuf)>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let taken = path.file_name().and_then(|name| {
            let name = name.to_str()?.strip_suffix(".db")?;
            name.strip_prefix(prefix)?.rsplit('-').next()?.parse().ok()
        });
        if let Some(taken) = taken {
            found.push((taken, path));
        }
    }
    found.sort();
    Ok(found)
}

fn remove_if_there(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
