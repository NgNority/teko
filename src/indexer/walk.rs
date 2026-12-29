//! Lists the image files in a folder and everything under it, with what tells
//! whether each has changed. Nothing is opened.

use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::library::RelativePath;
use crate::scan::is_image_name;

/// A file's size and date. While both stay the same, it is not read again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub size: u64,
    /// In nanoseconds since 1970.
    pub modified: i64,
}

impl Mark {
    pub fn of(metadata: &Metadata) -> Self {
        let modified =
            metadata
                .modified()
                .map_or(0, |time| match time.duration_since(UNIX_EPOCH) {
                    Ok(after) => after.as_nanos() as i64,
                    Err(before) => -(before.duration().as_nanos() as i64),
                });
        Self {
            size: metadata.len(),
            modified,
        }
    }
}

#[derive(Debug, Default)]
pub struct Walked {
    pub files: Vec<(RelativePath, Mark)>,
    /// Folders inside that could not be listed. What they held is not known.
    pub unreadable: Vec<PathBuf>,
}

impl Walked {
    /// Whether `file` is in a folder that could not be listed.
    pub fn hides(&self, file: &RelativePath) -> bool {
        let file = Path::new(file.as_os_str());
        self.unreadable
            .iter()
            .any(|folder| file.starts_with(folder))
    }
}

/// Every image file in `root` and its subfolders. Hidden files and folders are
/// left out. An error means `root` itself could not be listed.
pub fn walk(root: &Path, on_found: impl FnMut()) -> io::Result<Walked> {
    walk_noting(root, |_| (), on_found)
}

/// [`walk`], which also says which folder it is about to list.
pub fn walk_noting(
    root: &Path,
    mut on_folder: impl FnMut(&Path),
    mut on_found: impl FnMut(),
) -> io::Result<Walked> {
    let mut walked = Walked::default();
    // Where the links to folders that were followed lead, so that no folder is
    // listed twice and no loop of links is followed.
    let mut followed = vec![fs::canonicalize(root)?];
    on_folder(root);
    let mut entries = Some(fs::read_dir(root)?);
    let mut folders = Vec::new();
    let mut inside = PathBuf::new();
    loop {
        match entries.take() {
            None => walked.unreadable.push(inside.clone()),
            Some(entries) => {
                for entry in entries {
                    // One that cannot be read might be any of them.
                    let Ok(entry) = entry else {
                        walked.unreadable.push(inside.clone());
                        continue;
                    };
                    let name = entry.file_name();
                    if is_hidden(&name) || marked_hidden(|| entry.metadata()) {
                        continue;
                    }
                    let Ok(mut kind) = entry.file_type() else {
                        continue;
                    };
                    let link = kind.is_symlink();
                    let mut metadata = None;
                    if link {
                        // A link that leads nowhere is not a file.
                        let Ok(target) = fs::metadata(entry.path()) else {
                            continue;
                        };
                        kind = target.file_type();
                        metadata = Some(target);
                    }
                    if kind.is_dir() {
                        if is_skipped(&name) || link && !follow(&entry.path(), &mut followed) {
                            continue;
                        }
                        folders.push(inside.join(&name));
                    } else if kind.is_file() && is_image_name(&name) {
                        let Some(metadata) = metadata.or_else(|| entry.metadata().ok()) else {
                            continue;
                        };
                        if let Some(path) = RelativePath::new(&inside.join(&name)) {
                            walked.files.push((path, Mark::of(&metadata)));
                            on_found();
                        }
                    }
                }
            }
        }
        let Some(next) = folders.pop() else { break };
        inside = next;
        let folder = root.join(&inside);
        on_folder(&folder);
        entries = fs::read_dir(folder).ok();
    }
    Ok(walked)
}

/// Whether a link to a folder should be followed.
fn follow(link: &Path, followed: &mut Vec<PathBuf>) -> bool {
    let Ok(target) = fs::canonicalize(link) else {
        return false;
    };
    let seen = followed
        .iter()
        .any(|other| target.starts_with(other) || other.starts_with(&target));
    if !seen {
        followed.push(target);
    }
    !seen
}

fn is_hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

/// Windows marks files and folders as hidden instead of naming them with a dot.
/// Listing a folder already tells, so asking costs nothing there.
#[cfg(windows)]
fn marked_hidden(metadata: impl FnOnce() -> io::Result<Metadata>) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    metadata().is_ok_and(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
}

#[cfg(not(windows))]
fn marked_hidden(_: impl FnOnce() -> io::Result<Metadata>) -> bool {
    false
}

/// Folders that hold copies the user did not put there: what Windows has thrown
/// away, and the insides of a Mac's Photos library.
fn is_skipped(name: &OsStr) -> bool {
    name.eq_ignore_ascii_case("$RECYCLE.BIN")
        || Path::new(name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("photoslibrary"))
}

/// Whether walking `root` gets to the folder at `inside`, relative to it.
pub fn reaches(root: &Path, inside: &Path) -> bool {
    let mut at = root.to_owned();
    inside.iter().all(|name| {
        at.push(name);
        !is_hidden(name) && !is_skipped(name) && !marked_hidden(|| fs::symlink_metadata(&at))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn names(walked: &Walked) -> Vec<String> {
        let mut names: Vec<_> = walked
            .files
            .iter()
            .map(|(path, _)| path.as_os_str().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn make(dir: &TempDir, path: &str) {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"1234").unwrap();
    }

    #[test]
    fn lists_images_in_subfolders_and_leaves_out_hidden_ones() {
        let dir = TempDir::new("walk");
        for path in [
            "a.png",
            "one/b.JPG",
            "one/two/c.gif",
            "one/notes.txt",
            "one/._b.JPG",
            ".thumbs/d.png",
            "$RECYCLE.BIN/e.png",
            "Photos Library.photoslibrary/f.jpg",
        ] {
            make(&dir, path);
        }
        let mut found = 0;
        let walked = walk(dir.path(), || found += 1).unwrap();
        assert_eq!(names(&walked), ["a.png", "one/b.JPG", "one/two/c.gif"]);
        assert_eq!(found, 3);
        assert!(walked.unreadable.is_empty());
        assert_eq!(walked.files[0].1.size, 4);
        assert!(walk(&dir.path().join("nope"), || ()).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn leaves_out_what_windows_has_marked_hidden() {
        let dir = TempDir::new("walk-marked");
        for path in ["a.png", "b.png", "AppData/c.png", "one/d.png"] {
            make(&dir, path);
        }
        for path in ["b.png", "AppData"] {
            let marked = std::process::Command::new("attrib")
                .arg("+h")
                .arg(dir.path().join(path))
                .status()
                .unwrap();
            assert!(marked.success());
        }

        let walked = walk(dir.path(), || ()).unwrap();

        assert_eq!(names(&walked), ["a.png", "one/d.png"]);
        assert!(reaches(dir.path(), Path::new("one")));
        assert!(!reaches(dir.path(), Path::new("AppData")));
        // A folder that is added itself is listed, hidden or not.
        let added = walk(&dir.path().join("AppData"), || ()).unwrap();
        assert_eq!(names(&added), ["c.png"]);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_once_and_never_round_in_a_loop() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new("walk-links");
        let other = TempDir::new("walk-links-other");
        make(&dir, "one/a.png");
        make(&other, "b.png");
        symlink(dir.path(), dir.path().join("one/back")).unwrap();
        symlink(dir.path().join("one"), dir.path().join("again")).unwrap();
        symlink(other.path(), dir.path().join("out")).unwrap();
        symlink(other.path(), dir.path().join("out-too")).unwrap();

        let names = names(&walk(dir.path(), || ()).unwrap());
        assert_eq!(names.len(), 2, "{names:?}");
        assert_eq!(names[0], "one/a.png");
        assert!(names[1].ends_with("/b.png"), "{names:?}");
    }
}
