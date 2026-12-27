//! Names for the copies in an export, so that every system, and the drives
//! they share, can hold them.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use unicode_normalization::UnicodeNormalization;

/// The longest name, in bytes, leaving room for a number to tell two apart.
/// Linux takes 255, and the others at least as many.
const LONGEST: usize = 240;

/// The name, changed where Windows, macOS or Linux would not take it.
fn safe(name: &OsStr) -> String {
    let mut name: String = name
        .to_string_lossy()
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    // Windows drops dots and spaces from the end.
    let kept = name.trim_end_matches(['.', ' ']).len();
    if kept < name.len() {
        name.truncate(kept);
        name.push('_');
    }
    // It would be hidden, and so left out.
    if name.starts_with('.') {
        name.replace_range(..1, "_");
    }
    if is_device(&name) {
        name.insert(0, '_');
    }
    shortened(name)
}

/// Whether Windows takes the name for a device, whatever follows its first dot.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    let numbered = |port: &str| {
        stem.strip_prefix(port).is_some_and(|number| {
            let mut digits = number.chars();
            matches!(digits.next(), Some('0'..='9' | '¹' | '²' | '³')) && digits.next().is_none()
        })
    };
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || numbered("COM")
        || numbered("LPT")
}

/// Splits off the extension, with its dot.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= 16 => name.split_at(dot),
        _ => (name, ""),
    }
}

fn cut(text: &str, most: usize) -> &str {
    &text[..text.floor_char_boundary(most)]
}

fn shortened(name: String) -> String {
    if name.len() <= LONGEST {
        return name;
    }
    let (stem, extension) = split_extension(&name);
    format!("{}{extension}", cut(stem, LONGEST - extension.len()))
}

/// Whether two names are one to a system that does not tell case apart, or the
/// ways of writing an accented letter.
fn folded(path: &str) -> String {
    path.nfc().collect::<String>().to_lowercase()
}

/// Gives out the paths of the copies, relative to the export's folder, with
/// `/` between the parts. No two are the same on any system.
#[derive(Default)]
pub struct Names {
    /// The folder given to each source folder, by the folder of the copy it is
    /// in and its own name.
    folders: HashMap<(String, PathBuf), String>,
    taken: HashSet<String>,
}

impl Names {
    /// A folder of its own in `parent` for the folder called `name`.
    pub fn folder(&mut self, parent: &str, name: &OsStr) -> String {
        self.unique(parent, &safe(name), false)
    }

    /// A path in the folder `top` for the file at `relative`. Asked again, it
    /// gives another.
    pub fn file(&mut self, top: &str, relative: &Path) -> String {
        let mut parts = relative.components().filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        });
        let mut name = parts.next_back().unwrap_or(OsStr::new("_"));
        let mut folder = top.to_owned();
        for part in parts {
            let key = (folder.clone(), PathBuf::from(part));
            folder = match self.folders.get(&key) {
                Some(given) => given.clone(),
                None => {
                    let given = self.folder(&folder, part);
                    self.folders.insert(key, given.clone());
                    given
                }
            };
        }
        if name.is_empty() {
            name = OsStr::new("_");
        }
        self.unique(&folder, &safe(name), true)
    }

    /// Whether a file would keep its name, so that it can be given it before a
    /// changed one takes it.
    pub fn keeps(relative: &Path) -> bool {
        relative.components().all(|part| {
            part.as_os_str()
                .to_str()
                .is_some_and(|name| safe(name.as_ref()) == name)
        })
    }

    fn unique(&mut self, parent: &str, name: &str, is_file: bool) -> String {
        let (stem, extension) = if is_file {
            split_extension(name)
        } else {
            (name, "")
        };
        let mut number = 1;
        loop {
            let path = match number {
                1 => format!("{parent}/{name}"),
                _ => format!("{parent}/{stem} ({number}){extension}"),
            };
            if self.taken.insert(folded(&path)) {
                return path;
            }
            number += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_ones_every_system_takes() {
        let changed = |name: &str| safe(name.as_ref());
        assert_eq!(changed("a:b?.png"), "a_b_.png");
        assert_eq!(changed(r#"<>"\|*.gif"#), "______.gif");
        assert_eq!(changed("tab\there"), "tab_here");
        assert_eq!(changed("ends. . "), "ends_");
        assert_eq!(changed(".hidden"), "_hidden");
        for device in ["con", "NUL.png", "com1.tar.gz", "Lpt9 .jpg", "COM¹"] {
            assert_eq!(changed(device), format!("_{device}"));
        }
        for fine in ["console.png", "com10", "ねこ (1).webp", "a b.c.jpg"] {
            assert_eq!(changed(fine), fine);
            assert!(Names::keeps(fine.as_ref()));
        }
        assert!(!Names::keeps("a?/b.png".as_ref()));
        let long = changed(&format!("{}.jpeg", "é".repeat(200)));
        assert!(long.len() <= LONGEST && long.ends_with("é.jpeg"), "{long}");
    }

    #[test]
    fn no_two_copies_share_a_name_on_any_system() {
        let mut names = Names::default();
        let mut file = |path: &str| names.file("top", Path::new(path));
        assert_eq!(file("a.png"), "top/a.png");
        assert_eq!(file("A.png"), "top/A (2).png");
        assert_eq!(file("a_.png"), "top/a_.png");
        assert_eq!(file("a?.png"), "top/a_ (2).png");
        // An accent written as one letter, and as a letter and a mark.
        assert_eq!(file("\u{e9}.png"), "top/\u{e9}.png");
        assert_eq!(file("e\u{301}.png"), "top/e\u{301} (2).png");
        // Folders too, and files stay together in theirs.
        assert_eq!(file("sub/one.png"), "top/sub/one.png");
        assert_eq!(file("Sub/one.png"), "top/Sub (2)/one.png");
        assert_eq!(file("Sub/two.png"), "top/Sub (2)/two.png");
        assert_eq!(file("sub/two.png"), "top/sub/two.png");
    }
}
