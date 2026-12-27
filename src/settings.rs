//! What the user has chosen, kept from one run to the next.
//!
//! One `name = value` to a line. Anything missing or unreadable is the default.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::preview::{DEFAULT_FPS, FPS};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// The most frames a second that a GIF preview shows.
    pub preview_fps: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preview_fps: DEFAULT_FPS,
        }
    }
}

impl Settings {
    /// The file inside the system's folder for settings.
    pub fn default_file() -> Option<PathBuf> {
        Some(
            dirs::config_dir()?
                .join("booru-manager")
                .join("settings.txt"),
        )
    }

    pub fn load(file: &Path) -> Self {
        Self::read(&fs::read_to_string(file).unwrap_or_default())
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(file, format!("preview_fps = {}\n", self.preview_fps))
    }

    fn read(text: &str) -> Self {
        let mut settings = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            if name.trim() == "preview_fps"
                && let Ok(fps) = value.trim().parse::<u32>()
            {
                // A number out of range is brought to the nearest that is in it.
                let fps = fps.clamp((*FPS.start()).into(), (*FPS.end()).into());
                settings.preview_fps = fps as u8;
            }
        }
        settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn what_is_saved_is_read_back() {
        let dir = TempDir::new("settings");
        let file = dir.path().join("new folder").join("settings.txt");
        assert_eq!(Settings::load(&file), Settings::default());
        let chosen = Settings { preview_fps: 30 };
        chosen.save(&file).unwrap();
        assert_eq!(Settings::load(&file), chosen);
    }

    #[test]
    fn what_cannot_be_read_is_the_default() {
        let fps = |text| Settings::read(text).preview_fps;
        assert_eq!(fps(""), DEFAULT_FPS);
        assert_eq!(fps("preview_fps = fast\nnonsense"), DEFAULT_FPS);
        assert_eq!(fps("preview_fps=12"), 12);
        assert_eq!(fps("preview_fps = 0"), 1);
        assert_eq!(fps("preview_fps = 1000"), 50);
    }
}
