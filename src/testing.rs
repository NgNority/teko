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
