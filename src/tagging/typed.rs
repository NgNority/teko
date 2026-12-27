//! Reading what was typed in the tag box.

use crate::library::{Category, tag_name};
use crate::search;

/// A tag asked for by name, and the category if one was typed with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub name: String,
    /// Used when the tag is new, or on no picture yet.
    pub category: Option<Category>,
}

/// The words that can come before a `:` to give a category: ours, Danbooru's
/// short ones and those of other programs. The first for each category is the
/// one written to text files.
pub const PREFIXES: [(&str, Category); 12] = [
    ("artist", Category::Artist),
    ("creator", Category::Artist),
    ("art", Category::Artist),
    ("character", Category::Character),
    ("char", Category::Character),
    ("series", Category::Series),
    ("copyright", Category::Series),
    ("copy", Category::Series),
    ("general", Category::General),
    ("gen", Category::General),
    ("meta", Category::Meta),
    ("circle", Category::Artist),
];

/// Splits `typed` into the category it starts with, if any, and the rest.
/// Other colons belong to the name, as in `re:zero`.
pub fn split_category(typed: &str) -> (Option<Category>, &str) {
    if let Some((prefix, rest)) = typed.split_once(':') {
        let prefix = prefix.to_lowercase();
        if let Some(&(_, category)) = PREFIXES.iter().find(|(word, _)| *word == prefix) {
            return (Some(category), rest);
        }
    }
    (None, typed)
}

/// The one tag named in `typed`, where spaces are part of the name, or why it
/// cannot be a tag.
pub fn one(typed: &str) -> Result<Wanted, String> {
    let typed = typed.trim();
    let (category, rest) = split_category(typed);
    let Some(name) = tag_name(rest) else {
        return Err(format!("`{typed}` cannot be a tag name."));
    };
    // Search would read it as a filter, and never find the tag.
    if let Some((key, _)) = name.split_once(':')
        && search::KEYS.contains(&key)
    {
        return Err(format!("`{name}` is a search filter, not a tag name."));
    }
    Ok(Wanted { name, category })
}

/// The tags in `typed`, which are separated by spaces or commas, as booru
/// tags are. Also says why any part of it cannot be a tag.
pub fn parse(typed: &str) -> (Vec<Wanted>, Vec<String>) {
    let (mut wanted, mut problems) = (Vec::new(), Vec::new());
    for word in typed.split(|c: char| c.is_whitespace() || c == ',') {
        if word.is_empty() {
            continue;
        }
        match one(word) {
            Ok(tag) => wanted.push(tag),
            Err(why) => problems.push(why),
        }
    }
    (wanted, problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(name: &str, category: Option<Category>) -> Wanted {
        Wanted {
            name: name.to_owned(),
            category,
        }
    }

    #[test]
    fn spaces_and_commas_separate_tags() {
        let (tags, problems) = parse("  Long_Hair, blue_eyes  ");
        assert_eq!(tags, [wanted("long_hair", None), wanted("blue_eyes", None)]);
        assert!(problems.is_empty());
    }

    #[test]
    fn a_category_can_be_typed_before_a_name() {
        let (tags, _) = parse("Artist:Someone char:rin series:re:zero re:zero :d");
        assert_eq!(
            tags,
            [
                wanted("someone", Some(Category::Artist)),
                wanted("rin", Some(Category::Character)),
                wanted("re:zero", Some(Category::Series)),
                wanted("re:zero", None),
                wanted(":d", None),
            ]
        );
    }

    #[test]
    fn what_search_could_not_find_is_refused() {
        let (tags, problems) = parse("-hat ca*t artist: rating:q stars:5 ok");
        assert_eq!(tags, [wanted("ok", None)]);
        assert_eq!(problems.len(), 5);
    }
}
