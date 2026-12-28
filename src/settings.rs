//! What the user has chosen, kept from one run to the next.
//!
//! One `name = value` to a line. Anything missing or unreadable is the default.

use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use crate::preview::{DEFAULT_FPS, FPS};

/// How many GIFs move at once, unless the user chooses otherwise.
pub const DEFAULT_MOVING: u16 = 100;
/// The limits to choose from. With 0, a GIF only moves under the pointer.
pub const MOVING: RangeInclusive<u16> = 0..=500;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// The most frames a second that a GIF preview shows.
    pub preview_fps: u8,
    /// The most GIFs that move at once.
    pub moving_gifs: u16,
    /// Whether the panel with the selected pictures' tags is shown.
    pub details: bool,
    /// Whether the panel with past searches and the list of tags is shown.
    pub sidebar: bool,
    /// Whether the sidebar starts with the latest searches.
    pub recent_searches: bool,
    /// Whether frame times and memory use are shown at the bottom.
    pub speed_and_memory: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preview_fps: DEFAULT_FPS,
            moving_gifs: DEFAULT_MOVING,
            details: true,
            sidebar: true,
            recent_searches: true,
            speed_and_memory: false,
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
        let text = format!(
            "preview_fps = {}\nmoving_gifs = {}\ndetails = {}\nsidebar = {}\n\
             recent_searches = {}\nspeed_and_memory = {}\n",
            self.preview_fps,
            self.moving_gifs,
            u8::from(self.details),
            u8::from(self.sidebar),
            u8::from(self.recent_searches),
            u8::from(self.speed_and_memory)
        );
        fs::write(file, text)
    }

    fn read(text: &str) -> Self {
        let mut settings = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let Ok(number) = value.trim().parse::<u32>() else {
                continue;
            };
            // A number out of range is brought to the nearest that is in it.
            let within = |range: &RangeInclusive<u32>| number.clamp(*range.start(), *range.end());
            match name.trim() {
                "preview_fps" => {
                    let fps = within(&((*FPS.start()).into()..=(*FPS.end()).into()));
                    settings.preview_fps = fps as u8;
                }
                "moving_gifs" => {
                    let most = within(&((*MOVING.start()).into()..=(*MOVING.end()).into()));
                    settings.moving_gifs = most as u16;
                }
                "details" => settings.details = number != 0,
                "sidebar" => settings.sidebar = number != 0,
                "recent_searches" => settings.recent_searches = number != 0,
                "speed_and_memory" => settings.speed_and_memory = number != 0,
                _ => {}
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
        let chosen = Settings {
            preview_fps: 30,
            moving_gifs: 7,
            details: false,
            sidebar: false,
            recent_searches: false,
            speed_and_memory: true,
        };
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

        let moving = |text| Settings::read(text).moving_gifs;
        assert_eq!(moving("preview_fps = 12"), DEFAULT_MOVING);
        assert_eq!(moving("moving_gifs = 0"), 0);
        assert_eq!(moving("moving_gifs = 100000"), 500);
    }

    #[test]
    fn a_file_from_before_still_loads() {
        let old = "preview_fps = 30\nmoving_gifs = 7\ndetails = 0\nsidebar = 1\n";
        let settings = Settings::read(old);
        assert_eq!(settings.preview_fps, 30);
        assert_eq!(settings.moving_gifs, 7);
        assert!(!settings.details && settings.sidebar);
        // Off until it is asked for, and on until it is turned off.
        assert!(!settings.speed_and_memory);
        assert!(settings.recent_searches);
    }
}
