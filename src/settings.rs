//! What the user has chosen, kept from one run to the next.
//!
//! One `name = value` to a line. Anything missing or unreadable is the default.

use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use crate::preview::{DEFAULT_FPS, FPS};
use crate::taggers::{BUILT_IN, Kind, Tagger};

/// How many GIFs move at once, unless the user chooses otherwise.
pub const DEFAULT_MOVING: u16 = 100;
/// The limits to choose from. With 0, a GIF only moves under the pointer.
pub const MOVING: RangeInclusive<u16> = 0..=500;
/// The tag threshold: in the middle, a tagger's own thresholds are used.
pub const NORMAL: u8 = 50;
/// The limits of the tag threshold: more tags at the low end.
pub const THRESHOLD: RangeInclusive<u8> = 0..=100;
/// Names in the file that have the tagger after them.
const THRESHOLD_OF: &str = "threshold.";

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
    /// Whether to tag with the tagger for anime or the general one.
    pub tag_with: Kind,
    /// The model chosen for each of the two. Only what has been downloaded
    /// tags anything.
    pub anime_tagger: &'static Tagger,
    pub general_tagger: &'static Tagger,
    /// The tag threshold of each of the [`BUILT_IN`] taggers.
    pub thresholds: [u8; BUILT_IN.len()],
    /// Whose threshold has changed and has not yet been applied to all that it
    /// tagged.
    pub unapplied: [bool; BUILT_IN.len()],
    /// Whether background tagging is paused.
    pub tagging_paused: bool,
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
            tag_with: Kind::Anime,
            anime_tagger: first_of(Kind::Anime),
            general_tagger: first_of(Kind::General),
            thresholds: [NORMAL; BUILT_IN.len()],
            unapplied: [false; BUILT_IN.len()],
            tagging_paused: false,
        }
    }
}

/// The model to start with for this kind of picture.
fn first_of(kind: Kind) -> &'static Tagger {
    BUILT_IN
        .iter()
        .find(|tagger| tagger.kind == kind)
        .expect("there is a tagger of each kind")
}

/// Where `tagger` is in [`BUILT_IN`].
fn place(tagger: &Tagger) -> Option<usize> {
    BUILT_IN.iter().position(|each| each.id == tagger.id)
}

fn named(id: &str) -> Option<&'static Tagger> {
    BUILT_IN.iter().find(|tagger| tagger.id == id)
}

impl Settings {
    /// The model chosen for this kind of picture.
    pub fn model(&self, kind: Kind) -> &'static Tagger {
        match kind {
            Kind::Anime => self.anime_tagger,
            Kind::General => self.general_tagger,
        }
    }

    /// The tagger to tag with, if it is downloaded.
    pub fn tagger(&self) -> &'static Tagger {
        self.model(self.tag_with)
    }

    /// Chooses `tagger`, and tagging with its kind.
    pub fn choose(&mut self, tagger: &'static Tagger) {
        self.tag_with = tagger.kind;
        match tagger.kind {
            Kind::Anime => self.anime_tagger = tagger,
            Kind::General => self.general_tagger = tagger,
        }
    }

    pub fn threshold(&self, tagger: &Tagger) -> u8 {
        place(tagger).map_or(NORMAL, |at| self.thresholds[at])
    }

    pub fn set_threshold(&mut self, tagger: &Tagger, threshold: u8) {
        if let Some(at) = place(tagger) {
            self.thresholds[at] = threshold;
        }
    }

    pub fn unapplied(&self, tagger: &Tagger) -> bool {
        place(tagger).is_some_and(|at| self.unapplied[at])
    }

    pub fn set_unapplied(&mut self, tagger: &Tagger, unapplied: bool) {
        if let Some(at) = place(tagger) {
            self.unapplied[at] = unapplied;
        }
    }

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
        let mut text = format!(
            "preview_fps = {}\nmoving_gifs = {}\ndetails = {}\nsidebar = {}\n\
             recent_searches = {}\nspeed_and_memory = {}\ntagging_paused = {}\n\
             tag_with = {}\nanime_tagger = {}\ngeneral_tagger = {}\n",
            self.preview_fps,
            self.moving_gifs,
            u8::from(self.details),
            u8::from(self.sidebar),
            u8::from(self.recent_searches),
            u8::from(self.speed_and_memory),
            u8::from(self.tagging_paused),
            kind_word(self.tag_with),
            self.anime_tagger.id,
            self.general_tagger.id
        );
        for (at, tagger) in BUILT_IN.iter().enumerate() {
            if self.thresholds[at] != NORMAL {
                text += &format!("{THRESHOLD_OF}{} = {}\n", tagger.id, self.thresholds[at]);
            }
            if self.unapplied[at] {
                text += &format!("unapplied_threshold = {}\n", tagger.id);
            }
        }
        fs::write(file, text)
    }

    fn read(text: &str) -> Self {
        let mut settings = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let (name, value) = (name.trim(), value.trim());
            match name {
                // `tagger` is from before there was a choice of two.
                "tagger" | "anime_tagger" | "general_tagger" => {
                    if let Some(tagger) = named(value) {
                        match (name, tagger.kind) {
                            ("tagger", _) => settings.choose(tagger),
                            ("anime_tagger", Kind::Anime) => settings.anime_tagger = tagger,
                            ("general_tagger", Kind::General) => settings.general_tagger = tagger,
                            _ => {}
                        }
                    }
                    continue;
                }
                "tag_with" => {
                    let kind = [Kind::Anime, Kind::General]
                        .into_iter()
                        .find(|&kind| kind_word(kind) == value);
                    settings.tag_with = kind.unwrap_or(settings.tag_with);
                    continue;
                }
                "unapplied_threshold" => {
                    if let Some(tagger) = named(value) {
                        settings.set_unapplied(tagger, true);
                    }
                    continue;
                }
                _ => {}
            }
            let Ok(number) = value.parse::<u32>() else {
                continue;
            };
            // A number out of range is brought to the nearest that is in it.
            let within = |range: &RangeInclusive<u32>| number.clamp(*range.start(), *range.end());
            if let Some(tagger) = name.strip_prefix(THRESHOLD_OF).and_then(named) {
                let range = (*THRESHOLD.start()).into()..=(*THRESHOLD.end()).into();
                settings.set_threshold(tagger, within(&range) as u8);
                continue;
            }
            match name {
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
                "tagging_paused" => settings.tagging_paused = number != 0,
                _ => {}
            }
        }
        settings
    }
}

fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Anime => "anime",
        Kind::General => "general",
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
            tag_with: Kind::General,
            anime_tagger: &BUILT_IN[1],
            general_tagger: &BUILT_IN[3],
            thresholds: [50, 80, 0, 100],
            unapplied: [false, true, false, true],
            tagging_paused: true,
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
        assert_eq!(settings.tagger().id, "wd-canary");
        assert!(!settings.tagging_paused);
        assert_eq!(settings.threshold(settings.tagger()), NORMAL);
    }

    #[test]
    fn the_tagger_from_before_the_choice_of_two_stays_chosen() {
        // As the README used to say to write it.
        let settings = Settings::read("tagger = joytag\nfinish_tagging = 1\n");
        assert_eq!(settings.tagger().id, "joytag");
        assert_eq!(settings.tag_with, Kind::General);
        assert_eq!(settings.anime_tagger.id, "wd-canary");
        assert_eq!(
            Settings::read("tagger = no-such-thing").tagger().id,
            "wd-canary"
        );
        // A tagger of the other kind is not taken.
        let settings = Settings::read("anime_tagger = joytag\ngeneral_tagger = pixai-v1");
        assert_eq!(settings.anime_tagger.id, "wd-canary");
        assert_eq!(settings.general_tagger.id, "ram-plus");
    }
}
