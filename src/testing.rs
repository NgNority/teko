//! Shared by the tests.

use std::fs;
use std::path::{Path, PathBuf};

/// An empty folder that is removed again when the test ends.
pub struct TempDir(PathBuf);

impl TempDir {
    /// `label` must differ between tests, which run at the same time.
    pub fn new(label: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("booru-manager-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Adds EXIF data to a JPEG that says how to turn it. 6 is a quarter turn
/// clockwise.
pub fn with_orientation(mut jpeg: Vec<u8>, orientation: u8) -> Vec<u8> {
    #[rustfmt::skip]
    let exif = [
        0xFF, 0xE1, 0, 34, b'E', b'x', b'i', b'f', 0, 0,
        // A little endian TIFF header, then one entry: the orientation.
        b'I', b'I', 42, 0, 8, 0, 0, 0,
        1, 0,
        0x12, 0x01, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0,
        0, 0, 0, 0,
    ];
    jpeg.splice(2..2, exif);
    jpeg
}
