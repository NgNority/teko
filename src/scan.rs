//! Lists the image files in a folder, off the UI thread.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

const EXTENSIONS: [&str; 5] = ["jpg", "jpeg", "png", "webp", "gif"];

/// How many files are found between two progress repaints.
const PROGRESS_STEP: usize = 256;

/// A scan running on its own thread.
pub struct Scan {
    result: Receiver<io::Result<Vec<PathBuf>>>,
    found: Arc<AtomicUsize>,
}

impl Scan {
    /// Starts scanning `dir`. `wake` is called when there is progress to show.
    pub fn start(dir: PathBuf, wake: impl Fn() + Send + 'static) -> Self {
        let (sender, result) = mpsc::channel();
        let found = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&found);
        thread::spawn(move || {
            let files = list_images(&dir, || {
                if (counter.fetch_add(1, Ordering::Relaxed) + 1).is_multiple_of(PROGRESS_STEP) {
                    wake();
                }
            });
            // Nobody is listening if the window has closed.
            let _ = sender.send(files);
            wake();
        });
        Self { result, found }
    }

    /// Number of image files found so far.
    pub fn found(&self) -> usize {
        self.found.load(Ordering::Relaxed)
    }

    /// The finished list, or `None` while the scan is still running.
    pub fn poll(&self) -> Option<io::Result<Vec<PathBuf>>> {
        match self.result.try_recv() {
            Ok(files) => Some(files),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(io::Error::other(
                "the folder scan stopped unexpectedly",
            ))),
        }
    }
}

/// The image files directly inside `dir`, sorted by name without regard to
/// case. Subfolders and hidden files are skipped.
fn list_images(dir: &Path, mut on_found: impl FnMut()) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        // One unreadable entry should not hide the rest of the folder.
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        if !is_image_name(&name) {
            continue;
        }
        // The directory listing usually knows the type, which saves a lookup
        // per file. Links have to be followed to find out what they point at.
        let is_file = match entry.file_type() {
            Ok(kind) if kind.is_symlink() => entry.path().is_file(),
            Ok(kind) => kind.is_file(),
            Err(_) => false,
        };
        if is_file {
            files.push(entry.path());
            on_found();
        }
    }
    files.sort_by_cached_key(|path| {
        let name = path.file_name().unwrap_or_default();
        (name.to_string_lossy().to_lowercase(), name.to_os_string())
    });
    Ok(files)
}

fn is_image_name(name: &OsStr) -> bool {
    // Hidden files include the `._name.jpg` metadata files macOS leaves on
    // external drives, which are not images.
    if name.as_encoded_bytes().starts_with(b".") {
        return false;
    }
    Path::new(name).extension().is_some_and(|ext| {
        EXTENSIONS
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty folder that is removed again when the test ends.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("booru-manager-{label}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn names(files: &[PathBuf]) -> Vec<&str> {
        files
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap())
            .collect()
    }

    #[test]
    fn lists_only_visible_image_files_sorted_by_name() {
        let dir = TempDir::new("list");
        for name in [
            "b.PNG",
            "A.jpg",
            "c.jpeg",
            "d.webp",
            "e.GIF",
            "notes.txt",
            "noext",
            ".hidden.png",
            "._A.jpg",
        ] {
            fs::write(dir.0.join(name), b"").unwrap();
        }
        fs::create_dir(dir.0.join("folder.png")).unwrap();
        fs::write(dir.0.join("folder.png").join("inside.png"), b"").unwrap();

        let mut found = 0;
        let files = list_images(&dir.0, || found += 1).unwrap();

        assert_eq!(
            names(&files),
            ["A.jpg", "b.PNG", "c.jpeg", "d.webp", "e.GIF"]
        );
        assert_eq!(found, 5);
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let dir = TempDir::new("missing");
        assert!(list_images(&dir.0.join("nope"), || ()).is_err());
    }

    #[test]
    fn a_background_scan_delivers_its_result() {
        let dir = TempDir::new("background");
        fs::write(dir.0.join("one.png"), b"").unwrap();
        let (woken, wakes) = mpsc::channel();

        let scan = Scan::start(dir.0.clone(), move || {
            let _ = woken.send(());
        });
        wakes.recv().unwrap();

        assert_eq!(names(&scan.poll().unwrap().unwrap()), ["one.png"]);
        assert_eq!(scan.found(), 1);
    }
}
