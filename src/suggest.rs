//! What to suggest for the word being typed: tags, filters and their values.
//!
//! Made on the UI thread, from the [`Vocabulary`] the search thread hands over,
//! so that the list is there in the same frame as the letter.

use std::sync::Arc;

use eframe::egui::{self, Color32, RichText};

use crate::library::Category;
use crate::search::{KEYS, ORDERS, Vocabulary, Word, values};

/// The most that is suggested at once.
pub const MOST: usize = 12;
/// The most height of a search box's list of suggestions.
pub const LIST_HEIGHT: f32 = 340.0;

#[derive(Debug, PartialEq)]
pub struct Suggestion {
    /// What replaces the word being typed.
    pub insert: String,
    /// What to call it in the list.
    pub text: String,
    /// The other name that was typed.
    pub alias: Option<String>,
    /// For a tag.
    pub category: Option<Category>,
    /// For a tag, how many pictures have it.
    pub count: Option<u32>,
    /// For a filter, what it means.
    pub note: &'static str,
}

/// Tags whose names or aliases fit `typed`: first the one it names exactly, then
/// those that start with it, then those that hold it. The most used come first
/// in each.
pub fn tags(vocabulary: &Vocabulary, typed: &str, most: usize) -> Vec<Suggestion> {
    let typed = typed.to_lowercase();
    if typed.is_empty() || typed.contains('*') {
        return Vec::new();
    }
    // Exact, start of the name, start of an alias, inside the name.
    let mut ranks: [Vec<(&Word, Option<&String>)>; 4] = Default::default();
    for word in &vocabulary.tags {
        let (rank, alias) = if word.name == typed {
            (0, None)
        } else if let Some(alias) = word.aliases.iter().find(|alias| **alias == typed) {
            (0, Some(alias))
        } else if word.name.starts_with(&typed) {
            (1, None)
        } else if let Some(alias) = word.aliases.iter().find(|a| a.starts_with(&typed)) {
            (2, Some(alias))
        } else if ranks[3].len() < most && word.name.contains(&typed) {
            (3, None)
        } else {
            continue;
        };
        if ranks[rank].len() < most {
            ranks[rank].push((word, alias));
        }
    }
    ranks
        .into_iter()
        .flatten()
        .take(most)
        .map(|(word, alias)| Suggestion {
            insert: word.name.clone(),
            text: word.name.clone(),
            alias: alias.cloned(),
            category: Some(word.category),
            count: Some(word.count),
            note: "",
        })
        .collect()
}

/// What to suggest for `word` of a search, which may start with `-`, `~` or
/// parentheses. What each inserts keeps those, and ends with a space when the
/// term is then complete.
pub fn for_search(vocabulary: &Vocabulary, word: &str) -> Vec<Suggestion> {
    let bare = word.trim_start_matches(['-', '~', '(']);
    let sign = &word[..word.len() - bare.len()];
    let lower = bare.to_lowercase();

    let filter = lower.split_once(':').filter(|(key, _)| KEYS.contains(key));
    let mut found = match filter {
        Some((key, value)) => filter_values(vocabulary, key, value),
        None => {
            let mut found = tags(vocabulary, bare, MOST);
            let keys: Vec<Suggestion> = KEYS
                .iter()
                .filter(|key| !lower.is_empty() && key.starts_with(&lower))
                .map(|key| Suggestion {
                    insert: format!("{key}:"),
                    text: format!("{key}:"),
                    alias: None,
                    category: None,
                    count: None,
                    note: "filter",
                })
                .collect();
            // Room is left for the filters, which would otherwise never show
            // for letters that many tags start with.
            found.truncate(MOST - keys.len().min(3));
            found.extend(keys);
            found
        }
    };
    for suggestion in &mut found {
        if !suggestion.insert.ends_with(':') {
            suggestion.insert.push(' ');
        }
        suggestion.insert.insert_str(0, sign);
    }
    found
}

/// The values of a filter that start with what is typed after its `:`.
fn filter_values(vocabulary: &Vocabulary, key: &str, typed: &str) -> Vec<Suggestion> {
    // Lists such as `rating:q,e`: the part after the last comma is being typed.
    let listed = matches!(key, "rating" | "filetype");
    let (before, typed) = match typed.rfind(',') {
        Some(comma) if listed => typed.split_at(comma + 1),
        _ => ("", typed),
    };
    let all: Vec<(&str, &str)> = if key == "order" {
        ORDERS.iter().map(|&order| (order, "")).collect()
    } else {
        values(key).to_vec()
    };
    let taggers: &[(String, u32)] = match key {
        "tagger" => &vocabulary.taggers,
        _ => &[],
    };
    let taggers = taggers
        .iter()
        .filter(|(name, _)| name.starts_with(typed))
        .take(MOST - all.len().min(MOST))
        .map(|(name, count)| (name.as_str(), "", Some(*count)));
    let all = all.into_iter().map(|(value, note)| (value, note, None));
    all.chain(taggers)
        .filter(|(value, ..)| value.starts_with(typed))
        .map(|(value, note, count)| Suggestion {
            insert: format!("{key}:{before}{value}"),
            text: format!("{key}:{before}{value}"),
            alias: None,
            category: None,
            count,
            note,
        })
        .collect()
}

/// The colour of a category's tags, for a dark or a light window.
pub fn colour(category: Category, dark: bool) -> Color32 {
    let [on_dark, on_light] = match category {
        Category::General => [[0x7c, 0xc4, 0xff], [0x00, 0x62, 0xc4]],
        Category::Character => [[0x6f, 0xe0, 0x88], [0x0d, 0x7a, 0x2c]],
        Category::Series => [[0xd4, 0xa8, 0xff], [0x88, 0x1f, 0xa8]],
        Category::Artist => [[0xff, 0x9c, 0x9c], [0xb0, 0x12, 0x12]],
        Category::Meta => [[0xf0, 0xcc, 0x70], [0x96, 0x5a, 0x00]],
    };
    let [red, green, blue] = if dark { on_dark } else { on_light };
    Color32::from_rgb(red, green, blue)
}

/// A suggestion as a line of egui's completion popup.
pub fn line(suggestion: Suggestion, dark: bool) -> egui::Suggestion {
    let mut text = RichText::new(match &suggestion.alias {
        Some(alias) => format!("{alias} → {}", suggestion.text),
        None => suggestion.text,
    });
    if let Some(category) = suggestion.category {
        text = text.color(colour(category, dark));
    }
    let note = match suggestion.count {
        Some(count) => count.to_string(),
        None => suggestion.note.to_owned(),
    };
    egui::Suggestion::new(suggestion.insert)
        .content(text)
        .description(note)
}

/// The list under a search box, made once for each word typed.
#[derive(Default)]
pub struct Lines {
    /// The lines last made, and what for.
    made: (String, Arc<Vocabulary>, Vec<egui::Suggestion>),
}

impl Lines {
    /// What to suggest for `word`, as lines of egui's completion popup.
    pub fn for_word(
        &mut self,
        vocabulary: &Arc<Vocabulary>,
        word: &str,
        dark: bool,
    ) -> Vec<egui::Suggestion> {
        if self.made.0 != word || !Arc::ptr_eq(&self.made.1, vocabulary) {
            let found = for_search(vocabulary, word);
            let lines = found.into_iter().map(|found| line(found, dark)).collect();
            self.made = (word.to_owned(), Arc::clone(vocabulary), lines);
        }
        self.made.2.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search;

    fn word(name: &str, count: u32, aliases: &[&str]) -> Word {
        Word {
            name: name.to_owned(),
            category: Category::General,
            count,
            aliases: aliases.iter().map(|&alias| alias.to_owned()).collect(),
        }
    }

    /// The most used first, as the search thread makes it.
    fn vocabulary() -> Vocabulary {
        Vocabulary {
            tags: vec![
                word("long_hair", 90, &[]),
                word("hair_bow", 40, &[]),
                word("rabbit_ears", 30, &["bunny_ears"]),
                word("hair", 5, &[]),
                word("rat", 2, &[]),
            ],
            taggers: vec![("joytag".to_owned(), 7), ("wd_eva02_canary".to_owned(), 3)],
        }
    }

    fn inserted(word: &str) -> Vec<String> {
        for_search(&vocabulary(), word)
            .into_iter()
            .map(|suggestion| suggestion.insert)
            .collect()
    }

    #[test]
    fn the_exact_tag_comes_first_then_those_that_start_with_it() {
        assert_eq!(inserted("Hair"), ["hair ", "hair_bow ", "long_hair "]);
        let bunny = for_search(&vocabulary(), "bunny");
        assert_eq!(bunny[0].insert, "rabbit_ears ");
        assert_eq!(bunny[0].alias.as_deref(), Some("bunny_ears"));
        assert_eq!(bunny[0].count, Some(30));
        assert!(inserted("").is_empty() && inserted("*hair").is_empty());
    }

    #[test]
    fn signs_and_parentheses_stay() {
        assert_eq!(inserted("-rabbit"), ["-rabbit_ears "]);
        assert_eq!(inserted("-(~rabbit"), ["-(~rabbit_ears "]);
        assert!(inserted("-").is_empty());
    }

    #[test]
    fn filters_and_their_values_are_suggested() {
        assert_eq!(inserted("rat"), ["rat ", "rating:", "ratio:"]);
        assert_eq!(
            inserted("rating:"),
            ["rating:g ", "rating:s ", "rating:q ", "rating:e "]
        );
        assert_eq!(inserted("-rating:q,e"), ["-rating:q,e "]);
        assert_eq!(inserted("order:la"), ["order:landscape "]);
        assert!(inserted("width:123").is_empty());
    }

    #[test]
    fn taggers_are_suggested_by_name_with_how_many_they_tagged() {
        assert_eq!(
            inserted("tagger:"),
            [
                "tagger:any ",
                "tagger:none ",
                "tagger:joytag ",
                "tagger:wd_eva02_canary "
            ]
        );
        assert_eq!(inserted("-tagger:WD"), ["-tagger:wd_eva02_canary "]);
        let joytag = &for_search(&vocabulary(), "tagger:joy")[0];
        assert_eq!(joytag.count, Some(7));
        assert_eq!(inserted("tagg"), ["tagger:", "tagged:"]);
        assert_eq!(inserted("uns"), ["unsure:"]);
        assert_eq!(inserted("order:tagg"), ["order:tagged "]);
    }

    #[test]
    fn every_value_suggested_is_one_the_search_understands() {
        let mut problems = Vec::new();
        for key in KEYS {
            for suggestion in filter_values(&vocabulary(), key, "") {
                let zone = jiff::tz::TimeZone::UTC;
                search::parse_for_test(&suggestion.insert, &zone, &mut problems);
            }
        }
        assert_eq!(problems, []);
    }
}
