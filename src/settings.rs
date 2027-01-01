//! What the user has chosen, kept from one run to the next.
//!
//! One `name = value` to a line. Anything missing or unreadable is the default.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use crate::data_folders;
use crate::own_taggers;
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

/// Which of the three kinds of tagger tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagWith {
    /// The built-in one chosen for anime.
    Anime,
    /// The built-in one chosen for everything else.
    General,
    /// One of the user's own.
    Own,
}

impl From<Kind> for TagWith {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Anime => Self::Anime,
            Kind::General => Self::General,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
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
    /// Whether to tag with the tagger for anime, the general one or one of the
    /// user's own.
    pub tag_with: TagWith,
    /// The model chosen for each of the two. Only what has been downloaded
    /// tags anything.
    pub general_tagger: &'static Tagger,
    /// The one for anime that the user picked. `None` until they pick one.
    pub anime_picked: Option<&'static Tagger>,
    /// The one for anime until then. It depends on the computer and on what is
    /// downloaded, so it is not kept: `TaggerSetup` sets it.
    pub anime_default: &'static Tagger,
    /// The one of the user's own that was last chosen.
    pub own_tagger: Option<String>,
    /// The tag thresholds that are not [`NORMAL`], by the tagger's id.
    pub thresholds: BTreeMap<String, u8>,
    /// Whose threshold has changed and has not yet been applied to all that it
    /// tagged.
    pub unapplied: BTreeSet<String>,
    /// Whether background tagging is paused.
    pub tagging_paused: bool,
    /// Whether videos play without their sound.
    pub muted: bool,
    /// Whether an opened video goes round and round, or stops at its end.
    pub loop_videos: bool,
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
            tag_with: TagWith::Anime,
            general_tagger: first_of(Kind::General),
            anime_picked: None,
            anime_default: first_of(Kind::Anime),
            own_tagger: None,
            thresholds: BTreeMap::new(),
            unapplied: BTreeSet::new(),
            tagging_paused: false,
            muted: false,
            loop_videos: true,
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

/// The model for anime to start with: the most accurate one on a computer that
/// runs it quickly, and the faster one elsewhere.
pub fn anime_for(strong: bool) -> &'static Tagger {
    if strong {
        &BUILT_IN[1]
    } else {
        first_of(Kind::Anime)
    }
}

/// Whether `id` could be that of a tagger.
fn known(id: &str) -> bool {
    named(id).is_some() || id.starts_with(own_taggers::ID)
}

fn named(id: &str) -> Option<&'static Tagger> {
    BUILT_IN.iter().find(|tagger| tagger.id == id)
}

impl Settings {
    /// The model chosen for this kind of picture.
    pub fn model(&self, kind: Kind) -> &'static Tagger {
        match kind {
            Kind::Anime => self.anime_picked.unwrap_or(self.anime_default),
            Kind::General => self.general_tagger,
        }
    }

    /// The id of the tagger to tag with, if it can be used. `None` if one of
    /// the user's own is wanted and none has been chosen.
    pub fn tagger_id(&self) -> Option<&str> {
        match self.tag_with {
            TagWith::Anime => Some(self.model(Kind::Anime).id),
            TagWith::General => Some(self.general_tagger.id),
            TagWith::Own => self.own_tagger.as_deref(),
        }
    }

    /// Chooses `tagger`, and tagging with its kind.
    pub fn choose(&mut self, tagger: &'static Tagger) {
        self.tag_with = tagger.kind.into();
        match tagger.kind {
            Kind::Anime => self.anime_picked = Some(tagger),
            Kind::General => self.general_tagger = tagger,
        }
    }

    /// Chooses the user's own tagger `id`, and tagging with it.
    pub fn choose_own(&mut self, id: &str) {
        self.tag_with = TagWith::Own;
        self.own_tagger = Some(id.to_owned());
    }

    /// Drops what is kept of the user's own tagger `id`.
    pub fn forget_own(&mut self, id: &str) {
        if self.own_tagger.as_deref() == Some(id) {
            self.own_tagger = None;
        }
        self.thresholds.remove(id);
        self.unapplied.remove(id);
    }

    pub fn threshold(&self, id: &str) -> u8 {
        self.thresholds.get(id).copied().unwrap_or(NORMAL)
    }

    pub fn set_threshold(&mut self, id: &str, threshold: u8) {
        if threshold == NORMAL {
            self.thresholds.remove(id);
        } else {
            self.thresholds.insert(id.to_owned(), threshold);
        }
    }

    pub fn unapplied(&self, id: &str) -> bool {
        self.unapplied.contains(id)
    }

    pub fn set_unapplied(&mut self, id: &str, unapplied: bool) {
        if unapplied {
            self.unapplied.insert(id.to_owned());
        } else {
            self.unapplied.remove(id);
        }
    }

    /// The file inside the system's folder for settings.
    pub fn default_file() -> Option<PathBuf> {
        Some(data_folders::place(
            &dirs::config_dir()?,
            data_folders::SETTINGS,
        ))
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
             recent_searches = {}\nspeed_and_memory = {}\ntagging_paused = {}\nmuted = {}\n\
             loop_videos = {}\ntag_with = {}\ngeneral_tagger = {}\n",
            self.preview_fps,
            self.moving_gifs,
            u8::from(self.details),
            u8::from(self.sidebar),
            u8::from(self.recent_searches),
            u8::from(self.speed_and_memory),
            u8::from(self.tagging_paused),
            u8::from(self.muted),
            u8::from(self.loop_videos),
            word(self.tag_with),
            self.general_tagger.id
        );
        if let Some(tagger) = self.anime_picked {
            text += &format!("anime_picked = {}\n", tagger.id);
        }
        if let Some(id) = &self.own_tagger {
            text += &format!("own_tagger = {id}\n");
        }
        for (id, threshold) in &self.thresholds {
            text += &format!("{THRESHOLD_OF}{id} = {threshold}\n");
        }
        for id in &self.unapplied {
            text += &format!("unapplied_threshold = {id}\n");
        }
        fs::write(file, text)
    }

    fn read(text: &str) -> Self {
        let mut settings = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let (name, value) = (name.trim(), value.trim());
            match name {
                // `tagger` is from before there was a choice of two, and
                // `anime_tagger` from before the default depended on the
                // computer. That one was written whether or not it had been
                // picked, so only one that was not the default says anything.
                "tagger" | "anime_picked" | "anime_tagger" | "general_tagger" => {
                    if let Some(tagger) = named(value) {
                        match (name, tagger.kind) {
                            ("tagger", _) => settings.choose(tagger),
                            ("anime_picked", Kind::Anime) => settings.anime_picked = Some(tagger),
                            ("anime_tagger", Kind::Anime) if tagger != first_of(Kind::Anime) => {
                                settings.anime_picked = Some(tagger);
                            }
                            ("general_tagger", Kind::General) => settings.general_tagger = tagger,
                            _ => {}
                        }
                    }
                    continue;
                }
                "tag_with" => {
                    let with = [TagWith::Anime, TagWith::General, TagWith::Own]
                        .into_iter()
                        .find(|&with| word(with) == value);
                    settings.tag_with = with.unwrap_or(settings.tag_with);
                    continue;
                }
                "own_tagger" => {
                    if value.starts_with(own_taggers::ID) {
                        settings.own_tagger = Some(value.to_owned());
                    }
                    continue;
                }
                "unapplied_threshold" => {
                    if known(value) {
                        settings.set_unapplied(value, true);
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
            if let Some(id) = name.strip_prefix(THRESHOLD_OF).filter(|id| known(id)) {
                let range = (*THRESHOLD.start()).into()..=(*THRESHOLD.end()).into();
                settings.set_threshold(id, within(&range) as u8);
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
                "muted" => settings.muted = number != 0,
                "loop_videos" => settings.loop_videos = number != 0,
                _ => {}
            }
        }
        settings
    }
}

fn word(with: TagWith) -> &'static str {
    match with {
        TagWith::Anime => "anime",
        TagWith::General => "general",
        TagWith::Own => "own",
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
            tag_with: TagWith::Own,
            general_tagger: &BUILT_IN[3],
            anime_picked: Some(&BUILT_IN[0]),
            anime_default: first_of(Kind::Anime),
            own_tagger: Some("own-0123".to_owned()),
            thresholds: [("pixai-v1", 80), ("own-0123", 0), ("joytag", 100)]
                .map(|(id, at)| (id.to_owned(), at))
                .into(),
            unapplied: ["pixai-v1", "own-0123"].map(str::to_owned).into(),
            tagging_paused: true,
            muted: true,
            loop_videos: false,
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
        assert_eq!(settings.tagger_id(), Some("wd-canary"));
        assert!(!settings.tagging_paused);
        assert!(settings.loop_videos);
        assert_eq!(settings.threshold("wd-canary"), NORMAL);
    }

    #[test]
    fn the_tagger_from_before_the_choice_of_two_stays_chosen() {
        // As the README used to say to write it.
        let settings = Settings::read("tagger = joytag\nfinish_tagging = 1\n");
        assert_eq!(settings.tagger_id(), Some("joytag"));
        assert_eq!(settings.tag_with, TagWith::General);
        assert_eq!(settings.anime_picked, None);
        assert_eq!(
            Settings::read("tagger = no-such-thing").tagger_id(),
            Some("wd-canary")
        );
        // One's own, with none chosen, is no tagger.
        assert_eq!(Settings::read("tag_with = own").tagger_id(), None);
        // A tagger of the other kind is not taken.
        let settings = Settings::read("anime_tagger = joytag\ngeneral_tagger = pixai-v1");
        assert_eq!(settings.anime_picked, None);
        assert_eq!(settings.general_tagger.id, "ram-plus");
    }

    #[test]
    fn a_picked_anime_model_stays_and_the_default_is_not_kept() {
        let dir = TempDir::new("settings-picked");
        let file = dir.path().join("settings.txt");
        let strong = Settings {
            anime_default: anime_for(true),
            ..Settings::default()
        };
        assert_eq!(strong.tagger_id(), Some("pixai-v1"));
        strong.save(&file).unwrap();
        assert_eq!(Settings::load(&file), Settings::default());

        for tagger in [&BUILT_IN[0], &BUILT_IN[1]] {
            let mut picked = strong.clone();
            picked.choose(tagger);
            picked.save(&file).unwrap();
            assert_eq!(Settings::load(&file).anime_picked, Some(tagger));
        }

        // Written by an earlier version: the faster one was the default, so
        // only the other says that it was picked.
        let picked = |text| Settings::read(text).anime_picked;
        assert_eq!(picked("anime_tagger = wd-canary"), None);
        assert_eq!(picked("anime_tagger = pixai-v1"), Some(&BUILT_IN[1]));
    }
}
