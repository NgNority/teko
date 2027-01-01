//! Past searches, for going back to with the up and down arrows, and the latest
//! of them for the sidebar to list. Kept from one run to the next, one to a
//! line.

use std::fs;
use std::path::PathBuf;

use crate::data_folders;

/// The most that are kept.
const MOST: usize = 200;

#[derive(Debug, Default)]
pub struct History {
    /// The latest last.
    entries: Vec<String>,
    /// The entry gone back to.
    at: Option<usize>,
    /// What was typed before going back.
    draft: String,
    /// The latest, if it was made by clicking a tag and nothing has been run on
    /// purpose since: a further tag takes its place.
    step: Option<String>,
    file: Option<PathBuf>,
}

impl History {
    /// The file inside the system's folder for settings.
    pub fn default_file() -> Option<PathBuf> {
        Some(data_folders::place(
            &dirs::config_dir()?,
            data_folders::SEARCHES,
        ))
    }

    pub fn load(file: Option<PathBuf>) -> Self {
        let text = file.as_ref().and_then(|file| fs::read_to_string(file).ok());
        let lines = text.as_deref().unwrap_or_default().lines();
        Self {
            entries: lines
                .filter(|line| !line.trim().is_empty())
                .map(str::to_owned)
                .collect(),
            file,
            ..Self::default()
        }
    }

    /// Remembers a search that was run, as the latest.
    pub fn push(&mut self, search: &str) {
        self.reset();
        self.step = None;
        if self.add(search.trim()) {
            self.save();
        }
    }

    /// Remembers a search made by clicking a tag while `from` was searched
    /// for. If `from` was made that way too, it was only on the way here, and
    /// is forgotten.
    pub fn push_step(&mut self, search: &str, from: &str) {
        let (search, from) = (search.trim(), from.trim());
        self.reset();
        let kept = self.entries.len();
        let new = !self.entries.iter().any(|entry| entry == search);
        if self.step.take().is_some_and(|step| step == from) {
            self.entries.retain(|entry| entry != from);
        }
        let forgotten = self.entries.len() != kept;
        if self.add(search) || forgotten {
            self.save();
        }
        // One that was run before stays when the next tag is clicked.
        self.step = new.then(|| search.to_owned());
    }

    /// Makes `search` the latest. Returns whether that changed anything.
    fn add(&mut self, search: &str) -> bool {
        if search.is_empty() || self.entries.last().is_some_and(|last| last == search) {
            return false;
        }
        self.entries.retain(|entry| entry != search);
        self.entries.push(search.to_owned());
        let over = self.entries.len().saturating_sub(MOST);
        self.entries.drain(..over);
        true
    }

    /// Another search was picked from those already here, so a tag clicked now
    /// adds to it and leaves the others be.
    pub fn picked(&mut self) {
        self.reset();
        self.step = None;
    }

    /// Forgets every search.
    pub fn clear(&mut self) {
        self.picked();
        self.draft.clear();
        self.entries.clear();
        self.save();
    }

    /// The latest first.
    pub fn latest(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().rev().map(String::as_str)
    }

    fn save(&self) {
        if let Some(file) = &self.file {
            let text = self.entries.join("\n") + "\n";
            let made = file.parent().map_or(Ok(()), fs::create_dir_all);
            if let Err(error) = made.and_then(|()| fs::write(file, text)) {
                eprintln!("could not save {}: {error}", file.display());
            }
        }
    }

    /// The search before the one on screen, which is `current`.
    pub fn older(&mut self, current: &str) -> Option<String> {
        let mut at = match self.at {
            Some(at) => at,
            None => {
                self.draft = current.to_owned();
                self.entries.len()
            }
        };
        // Past one that would change nothing.
        loop {
            at = at.checked_sub(1)?;
            if self.entries[at] != current.trim() {
                self.at = Some(at);
                return Some(self.entries[at].clone());
            }
        }
    }

    /// The search after the one gone back to, ending with what was typed.
    pub fn newer(&mut self) -> Option<String> {
        let at = self.at? + 1;
        if at < self.entries.len() {
            self.at = Some(at);
            Some(self.entries[at].clone())
        } else {
            self.at = None;
            Some(std::mem::take(&mut self.draft))
        }
    }

    /// Something was typed, so the arrows start from the latest again.
    pub fn reset(&mut self) {
        self.at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn the_arrows_go_back_and_forward_again() {
        let mut history = History::default();
        history.push("one");
        history.push("two");
        history.push("one");
        history.push("  ");
        assert_eq!(history.older("dra").as_deref(), Some("one"));
        assert_eq!(history.older("one").as_deref(), Some("two"));
        assert_eq!(history.older("two"), None);
        assert_eq!(history.newer().as_deref(), Some("one"));
        assert_eq!(history.newer().as_deref(), Some("dra"));
        assert_eq!(history.newer(), None);
        // The search on screen is not offered again.
        assert_eq!(history.older("one").as_deref(), Some("two"));
    }

    fn latest(history: &History) -> Vec<&str> {
        history.latest().collect()
    }

    #[test]
    fn a_search_on_the_way_to_another_by_tags_is_forgotten() {
        let mut history = History::default();
        history.push("typed");
        history.push_step("typed one", "typed");
        history.push_step("typed one two", "typed one");
        // The one that was typed stays.
        assert_eq!(latest(&history), ["typed one two", "typed"]);
        // As does one that was run on purpose after being built.
        history.push("typed one two");
        history.push_step("typed one two three", "typed one two");
        assert_eq!(
            latest(&history),
            ["typed one two three", "typed one two", "typed"]
        );
        // Or one picked from the list.
        history.picked();
        history.push_step("typed one two three four", "typed one two three");
        assert_eq!(history.latest().count(), 4);
        // One that was already listed is not forgotten by clicking past it.
        history.push_step("typed", "typed one two three four");
        history.push_step("typed five", "typed");
        assert_eq!(history.latest().next(), Some("typed five"));
        assert!(history.latest().any(|entry| entry == "typed"));
    }

    #[test]
    fn clearing_empties_the_arrows_and_the_file() {
        let dir = TempDir::new("history-clear");
        let file = dir.path().join("searches.txt");
        let mut history = History::load(Some(file.clone()));
        history.push("one");
        history.push("two");
        history.clear();
        assert_eq!(history.older("dra"), None);
        assert_eq!(History::load(Some(file)).latest().next(), None);
    }

    #[test]
    fn past_searches_are_kept_between_runs() {
        let dir = TempDir::new("history");
        let file = dir.path().join("new folder").join("searches.txt");
        let mut history = History::load(Some(file.clone()));
        for number in 0..MOST + 5 {
            history.push(&format!("tag{number}"));
        }
        let mut again = History::load(Some(file));
        assert_eq!(again.entries.len(), MOST);
        assert_eq!(again.older(""), Some(format!("tag{}", MOST + 4)));
    }
}
