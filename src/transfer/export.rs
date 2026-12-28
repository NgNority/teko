//! Writing an export.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::PICTURES;
use super::names::Names;
use crate::indexer::walk;
use crate::library::{Error, ExportedFile, ExportedFolder, Library, Records, RelativePath, Result};

/// How far an export has got, and whether to stop it.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicUsize,
    /// 0 until the pictures have been listed.
    pub total: AtomicUsize,
    pub cancel: AtomicBool,
}

impl Progress {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

#[derive(Debug)]
pub struct Exported {
    /// The file, or the folder for one with pictures.
    pub path: PathBuf,
    pub copied: usize,
    /// Files that could not be read.
    pub unread: usize,
    /// Folders of the library, or inside one, that could not be listed.
    pub not_found: Vec<PathBuf>,
}

/// Writes the library's tags into a new file in the folder `into`. `date` goes
/// in its name.
pub fn tags(library: &Library, into: &Path, date: &str) -> Result<Exported> {
    let file = unused(into, &format!("booru-library {date}"), ".db")?;
    library.snapshot(&file)?;
    Ok(Exported {
        path: file,
        copied: 0,
        unread: 0,
        not_found: Vec::new(),
    })
}

/// Makes a new folder in `into` with the library's tags and a copy of every
/// picture in its folders. `None` if it was stopped, leaving nothing behind.
pub fn with_pictures(
    library: &Library,
    into: &Path,
    date: &str,
    progress: &Progress,
) -> Result<Option<Exported>> {
    // The copies would be taken for more pictures, and copied in turn.
    let real = fs::canonicalize(into)?;
    for folder in library.folders()? {
        if fs::canonicalize(&folder.path).is_ok_and(|theirs| real.starts_with(theirs)) {
            return Err(Error::Refused(format!(
                "{} is inside {}, which is in the library; choose somewhere else",
                into.display(),
                folder.path.display()
            )));
        }
    }
    let done = unused(into, &format!("booru-library {date}"), "")?;
    // Made under another name, so that half an export is never taken for one.
    let mut part = done.clone().into_os_string();
    part.push(".part");
    let part = PathBuf::from(part);
    fs::create_dir(&part)?;
    let written = fill(library, &part, progress);
    match written {
        Ok(Some(mut exported)) => {
            fs::rename(&part, &done)?;
            exported.path = done;
            Ok(Some(exported))
        }
        stopped => {
            // Only what was made here.
            let _ = fs::remove_dir_all(&part);
            stopped
        }
    }
}

/// A file of our own, removed again when it has been used.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        for ending in ["", "-wal", "-shm"] {
            let mut name = self.0.clone().into_os_string();
            name.push(ending);
            let _ = fs::remove_file(name);
        }
    }
}

fn fill(library: &Library, part: &Path, progress: &Progress) -> Result<Option<Exported>> {
    // The database is worked on here and then copied: a drive or a share may
    // not manage what SQLite needs while it is open.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = library.backup_folder();
    fs::create_dir_all(&folder)?;
    let scratch = Scratch(folder.join(format!("export-{}-{number}.db", std::process::id())));
    library.snapshot(&scratch.0)?;
    let mut copy = Library::open_existing(&scratch.0)?;

    let mut not_found = Vec::new();
    let mut folders = Vec::new();
    for folder in copy.folders()? {
        match walk::walk(&folder.path, || ()) {
            Ok(mut walked) => {
                let unlisted = walked.unreadable.iter();
                not_found.extend(unlisted.map(|inside| folder.path.join(inside)));
                walked.files.sort_by(|a, b| a.0.cmp(&b.0));
                progress
                    .total
                    .fetch_add(walked.files.len(), Ordering::Relaxed);
                folders.push((folder, walked.files));
            }
            Err(_) => not_found.push(folder.path),
        }
    }

    let mut names = Names::default();
    let (mut copied, mut unread) = (0, 0);
    let mut exported = Vec::new();
    let tagged = copy.tagged_folders()?;
    let watched = copy.watched_folders()?;
    for (folder, mut files) in folders {
        let name = folder.path.file_name().unwrap_or(PICTURES.as_ref());
        let top = names.folder(PICTURES, name);
        fs::create_dir_all(part.join(&top))?;
        let records: HashMap<_, _> = copy
            .files_in(folder.id)?
            .into_iter()
            .map(|record| (record.path, record.picture))
            .collect();
        // Those that keep their names have them first.
        files.sort_by_key(|(path, _)| !Names::keeps(Path::new(path.as_os_str())));
        let mut kept = Vec::new();
        for (path, mark) in files {
            if progress.cancelled() {
                return Ok(None);
            }
            let source = path.under(&folder.path);
            let relative = Path::new(path.as_os_str());
            let given = loop {
                let given = names.file(&top, relative);
                match copy_new(&source, &part.join(&given), mark.modified) {
                    Ok(true) => break Some(given),
                    Ok(false) => break None,
                    // The drive holds two names for one that this does not.
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
            };
            progress.done.fetch_add(1, Ordering::Relaxed);
            let Some(given) = given else {
                unread += 1;
                continue;
            };
            copied += 1;
            let inside = given
                .strip_prefix(&top)
                .and_then(|rest| RelativePath::new(Path::new(rest.trim_start_matches('/'))));
            if let (Some(&picture), Some(inside)) = (records.get(&path), inside) {
                kept.push(ExportedFile {
                    path: inside,
                    picture,
                    modified: mark.modified,
                });
            }
        }
        exported.push(ExportedFolder {
            path: top,
            tag_new: tagged.contains(&folder.id),
            watch: watched.contains(&folder.id),
            files: kept,
        });
    }
    copy.edit(|edit| edit.replace_folders(&exported))?;
    // The file is to be given away, and must not hold where the folders were.
    copy.compact()?;
    copy.close_as_one_file()?;
    let mut database = File::create_new(part.join("library.db"))?;
    io::copy(&mut File::open(&scratch.0)?, &mut database)?;
    database.sync_all()?;
    Ok(Some(Exported {
        path: part.to_owned(),
        copied,
        unread,
        not_found,
    }))
}

/// Copies `source` to a new file at `to`, keeping its date. `false` if
/// `source` could not be read. It never writes over a file.
fn copy_new(source: &Path, to: &Path, modified: i64) -> io::Result<bool> {
    let Ok(mut source) = File::open(source) else {
        return Ok(false);
    };
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut copy = File::create_new(to)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                drop(copy);
                fs::remove_file(to)?;
                return Ok(false);
            }
        };
        copy.write_all(&buffer[..read])?;
    }
    let since = Duration::from_nanos(modified.unsigned_abs());
    let date: Option<SystemTime> = if modified < 0 {
        UNIX_EPOCH.checked_sub(since)
    } else {
        UNIX_EPOCH.checked_add(since)
    };
    if let Some(date) = date {
        // Some drives cannot keep dates, which is not worth stopping for.
        let _ = copy.set_modified(date);
    }
    Ok(true)
}

/// A path in `folder` that nothing has.
fn unused(folder: &Path, stem: &str, extension: &str) -> Result<PathBuf> {
    for number in 1.. {
        let name = match number {
            1 => format!("{stem}{extension}"),
            _ => format!("{stem} ({number}){extension}"),
        };
        let path = folder.join(&name);
        if !path.try_exists()? && !folder.join(format!("{name}.part")).try_exists()? {
            return Ok(path);
        }
    }
    unreachable!("there is a number that is not taken")
}
