//! Past searches, for going back to with the up and down arrows. Kept from one
//! run to the next, one to a line.

use std::fs;
use std::path::PathBuf;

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
    file: Option<PathBuf>,
}

impl History {
    /// The file inside the system's folder for settings.
    pub fn default_file() -> Option<PathBuf> {
        Some(
            dirs::config_dir()?
                .join("booru-manager")
                .join("searches.txt"),
        )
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

    /// Remembers a search as the latest.
    pub fn push(&mut self, search: &str) {
        self.reset();
        let search = search.trim();
        if search.is_empty() || self.entries.last().is_some_and(|last| last == search) {
            return;
        }
        self.entries.retain(|entry| entry != search);
        self.entries.push(search.to_owned());
        let over = self.entries.len().saturating_sub(MOST);
        self.entries.drain(..over);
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
