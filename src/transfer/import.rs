//! Reading an export and merging it into the library.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::PICTURES;
use crate::indexer;
use crate::library::{ContentHash, Error, Library, Merged, Records, RelativePath, Result};
use crate::searcher::Changes;

/// An export that has been read, and not yet merged.
pub struct Incoming {
    /// A copy of the export's file, upgraded, so that the user's own is never
    /// written to.
    staged: Staged,
    pub with_pictures: bool,
    pub folders: Vec<OldFolder>,
    pub pictures: usize,
    pub tags: usize,
}

pub struct OldFolder {
    /// Where it was on the computer it came from.
    pub path: PathBuf,
    /// Where it is on this one. `None` leaves it out.
    pub here: Option<PathBuf>,
    /// How many of the files are at their places under `here`.
    pub there: usize,
    pub files: Files,
    /// "Tag new pictures automatically".
    pub tag_new: bool,
    /// "Watch this folder for new pictures".
    pub watch: bool,
}

/// A folder's files: where each is inside it, and what was in it.
pub type Files = Arc<[(RelativePath, ContentHash)]>;

/// How many of `files` are at their places in the folder `here`. It looks for
/// each, so keep it off the UI thread.
pub fn count_there(here: &Path, files: &Files) -> usize {
    let there = files
        .iter()
        .filter(|(path, _)| local(path.as_os_str()).is_some_and(|path| here.join(path).is_file()));
    there.count()
}

#[derive(Debug)]
pub struct Imported {
    pub merged: Merged,
    /// Files found where the export said, to be checked.
    pub found: usize,
    /// Files that were not there. Their pictures keep their tags.
    pub not_found: usize,
}

/// A folder of our own, removed again when the import is over.
struct Staged(PathBuf);

impl Staged {
    fn file(&self) -> PathBuf {
        self.0.join("library.db")
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Reads the export in `source`, to be merged into the library in `ours`.
pub fn read(ours: &Path, source: &Path) -> Result<Incoming> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = ours.with_file_name(format!("import-{}-{number}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder)?;
    let staged = Staged(folder);
    copy_contents(source, &staged.file())?;
    // A library taken as it was, not exported, may have its last changes here.
    match copy_contents(&beside(source, "-wal"), &beside(&staged.file(), "-wal")) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }

    let library = Library::open_existing(&staged.file())?;
    let folders = library.folders()?;
    let with_pictures = folders
        .iter()
        .any(|folder| exported_name(&folder.path).is_some());
    let hashes: HashMap<_, _> = library
        .pictures()?
        .into_iter()
        .map(|picture| (picture.id, picture.hash))
        .collect();
    let mut old = Vec::with_capacity(folders.len());
    let tagged = library.tagged_folders()?;
    let watched = library.watched_folders()?;
    for folder in folders {
        let files: Files = library
            .files_in(folder.id)?
            .into_iter()
            .filter_map(|file| Some((file.path, *hashes.get(&file.picture)?)))
            .collect::<Vec<_>>()
            .into();
        let here = if with_pictures {
            exported_name(&folder.path)
                .and_then(local)
                .and_then(|name| Some(source.parent()?.join(PICTURES).join(name)))
        } else {
            // It may be in the same place as before.
            Some(folder.path.clone()).filter(|path| path.is_absolute())
        };
        let here = here.filter(|path| path.is_dir());
        let there = here.as_deref().map_or(0, |here| count_there(here, &files));
        old.push(OldFolder {
            tag_new: tagged.contains(&folder.id),
            watch: watched.contains(&folder.id),
            path: folder.path,
            here,
            there,
            files,
        });
    }
    if with_pictures && old.iter().all(|folder| folder.here.is_none()) {
        return Err(Error::Refused(
            "the pictures are not beside this file: keep library.db in the folder it came in"
                .to_owned(),
        ));
    }
    let (pictures, tags) = (hashes.len(), library.tags()?.len());
    library.close_as_one_file()?;
    Ok(Incoming {
        staged,
        with_pictures,
        folders: old,
        pictures,
        tags,
    })
}

/// Merges an export into `library`, and says through `changes` what changed, so
/// that searching follows. The files of the folders it adds still have to be
/// read, which the next look at them does.
pub fn apply(library: &mut Library, incoming: &Incoming, changes: &Changes) -> Result<Imported> {
    // The files are looked for first, so that the library is not held meanwhile.
    let (mut found, mut not_found) = (0, 0);
    let mut places = Vec::new();
    for folder in &incoming.folders {
        let Some(here) = &folder.here else {
            not_found += folder.files.len();
            continue;
        };
        let mut there = Vec::new();
        for (path, hash) in folder.files.iter() {
            match local(path.as_os_str()).filter(|path| here.join(path).is_file()) {
                Some(path) => there.push((path, *hash)),
                None => not_found += 1,
            }
        }
        found += there.len();
        places.push((here, [folder.tag_new, folder.watch], there));
    }

    let (merged, ()) = library.merge(&incoming.staged.file(), |edit| {
        // A folder that is already here keeps its own switches.
        let before: Vec<_> = edit.folders()?.iter().map(|folder| folder.id).collect();
        for (here, [tag_new, watch], files) in &places {
            let placed = indexer::place(edit, here)?;
            if !before.contains(&placed.folder) {
                if !tag_new {
                    edit.set_tag_new(placed.folder, false)?;
                }
                if *watch {
                    edit.set_watch(placed.folder, true)?;
                }
            }
            for (path, hash) in files {
                let Some(path) = RelativePath::new(&placed.inside.join(path)) else {
                    continue;
                };
                if let Some(picture) = edit.picture_by_hash(*hash)? {
                    edit.record_unverified(placed.folder, &path, picture.id)?;
                }
            }
        }
        Ok(())
    })?;
    changes.tags();
    changes.pictures(merged.pictures.clone());
    changes.files();
    Ok(Imported {
        merged,
        found,
        not_found,
    })
}

/// The name of a folder of an export with pictures. No system's own paths are
/// relative and start like this.
fn exported_name(folder: &Path) -> Option<&std::ffi::OsStr> {
    let name = folder.to_str()?.strip_prefix(PICTURES)?.strip_prefix('/')?;
    Some(name.as_ref())
}

/// A path read from an export, as one that stays inside its folder here.
/// `None` if this system could not hold such a file, or it would lead outside.
fn local(path: impl AsRef<std::ffi::OsStr>) -> Option<PathBuf> {
    let path = path.as_ref();
    if cfg!(windows) && path.to_string_lossy().contains(['\\', ':']) {
        return None;
    }
    let path = Path::new(path);
    let plain = path
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    (plain && !path.as_os_str().is_empty()).then(|| path.to_owned())
}

/// Copies what is in a file, and not whether it may be written to: one from a
/// disc or a locked drive is still worked on here.
fn copy_contents(from: &Path, to: &Path) -> io::Result<()> {
    let mut from = File::open(from)?;
    io::copy(&mut from, &mut File::create_new(to)?)?;
    Ok(())
}

fn beside(file: &Path, ending: &str) -> PathBuf {
    let mut name = OsString::from(file);
    name.push(ending);
    name.into()
}
