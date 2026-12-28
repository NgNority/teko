//! The user's own taggers that have been added. Each is a folder in `own`,
//! inside the taggers' folder, that holds only a `tagger.txt` naming the user's
//! files where they are. So removing one touches none of them.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::autotag::{Model, SETTINGS, settings_lines};
use crate::taggers::BUILT_IN;

/// The folder of the user's own taggers, inside the taggers' folder.
pub const FOLDER: &str = "own";
/// What the folder of each starts with. No built-in tagger's does.
pub const ID: &str = "own-";
/// What the folder of one being tried starts with.
const TRYING: &str = ".trying-";
const NOTE: &str = "# Written by booru-manager. The files are used where they are.\n";

/// One of the user's own taggers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Own {
    /// The name of its folder.
    pub id: String,
    pub name: String,
    pub folder: PathBuf,
    /// Why it cannot be used.
    pub problem: Option<String>,
}

/// Where they are kept.
#[derive(Clone, Debug)]
pub struct OwnStore {
    folder: PathBuf,
}

/// The settings file of a tagger being tried, removed again when dropped.
pub struct Draft(PathBuf);

impl Draft {
    pub fn folder(&self) -> &Path {
        &self.0
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(settings: &BTreeMap<String, String>) -> String {
    let mut text = NOTE.to_owned();
    for (key, value) in settings {
        text += &format!("{key} = {value}\n");
    }
    text
}

/// Why the tagger described in `folder` cannot be used, if it cannot.
fn problem(folder: &Path, settings: &BTreeMap<String, String>) -> Option<String> {
    let gone = ["model", "tags", "thresholds"]
        .iter()
        .filter_map(|&key| settings.get(key).filter(|value| !value.is_empty()))
        .map(|value| folder.join(value))
        .find(|file| !file.is_file());
    if let Some(file) = gone {
        return Some(format!("{} is not there any more.", file.display()));
    }
    Model::open(folder).err().map(|why| format!("{why}."))
}

fn read(folder: PathBuf) -> Option<Own> {
    let id = folder.file_name()?.to_str()?.to_owned();
    if !id.starts_with(ID) {
        return None;
    }
    let text = fs::read_to_string(folder.join(SETTINGS)).ok()?;
    let (name, problem) = match settings_lines(&text) {
        Ok(settings) => (
            settings.get("name").cloned().unwrap_or_default(),
            problem(&folder, &settings),
        ),
        Err(why) => (String::new(), Some(format!("{why}."))),
    };
    let name = if name.is_empty() { id.clone() } else { name };
    Some(Own {
        id,
        name,
        folder,
        problem,
    })
}

impl OwnStore {
    /// The one inside the taggers' folder `taggers`.
    pub fn new(taggers: &Path) -> Self {
        Self {
            folder: taggers.join(FOLDER),
        }
    }

    /// Those that have been added, by name.
    pub fn list(&self) -> Vec<Own> {
        let mut list: Vec<Own> = fs::read_dir(&self.folder)
            .into_iter()
            .flatten()
            .filter_map(|entry| read(entry.ok()?.path()))
            .collect();
        list.sort_by_cached_key(|own| (own.name.to_lowercase(), own.id.clone()));
        list
    }

    /// Adds the tagger that `settings` describe, or writes over it if its model
    /// has been added before. It is given another name if its own is taken, as
    /// the library tells taggers apart by name.
    pub fn save(&self, mut settings: BTreeMap<String, String>) -> Result<Own, String> {
        let model = settings.get("model").ok_or("there is no model")?;
        let hash = blake3::hash(model.as_bytes()).to_hex();
        let id = format!("{ID}{}", &hash[..12]);

        let others = self.list();
        let taken = |name: &str| {
            let name = name.to_lowercase();
            BUILT_IN.iter().any(|t| t.name.to_lowercase() == name)
                || others
                    .iter()
                    .any(|own| own.id != id && own.name.to_lowercase() == name)
        };
        let asked = settings.get("name").map_or("", |name| name.trim());
        let asked = if asked.is_empty() { "Your own" } else { asked };
        let mut name = asked.to_owned();
        for number in 2.. {
            if !taken(&name) {
                break;
            }
            name = format!("{asked} ({number})");
        }
        settings.insert("name".to_owned(), name);

        let folder = self.folder.join(&id);
        let write = || {
            fs::create_dir_all(&folder)?;
            fs::write(folder.join(SETTINGS), text(&settings))
        };
        write().map_err(|error| format!("It could not be saved: {error}."))?;
        read(folder).ok_or_else(|| "It could not be saved.".to_owned())
    }

    /// Takes `id` out of the list. The user's files stay.
    pub fn remove(&self, id: &str) -> io::Result<()> {
        if !id.starts_with(ID) || id.contains(['/', '\\']) {
            return Ok(());
        }
        let folder = self.folder.join(id);
        match fs::remove_file(folder.join(SETTINGS)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        // Not if the user has put anything else in it.
        let _ = fs::remove_dir(folder);
        Ok(())
    }

    /// Writes the settings of a tagger to be tried.
    pub fn draft(&self, settings: &BTreeMap<String, String>) -> Result<Draft, String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let draft = Draft(
            self.folder
                .join(format!("{TRYING}{}-{count}", std::process::id())),
        );
        let write = || {
            fs::create_dir_all(draft.folder())?;
            fs::write(draft.folder().join(SETTINGS), text(settings))
        };
        write().map_err(|error| format!("It could not be tried: {error}."))?;
        Ok(draft)
    }

    /// Removes what a trial left if the app closed in the middle of it.
    pub fn clear_drafts(&self) {
        for entry in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with(TRYING) {
                drop(Draft(entry.path()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn settings(dir: &Path, name: &str, model: &str) -> BTreeMap<String, String> {
        fs::write(dir.join(model), "a model").unwrap();
        fs::write(dir.join("tags.txt"), "sky\n").unwrap();
        let lines = format!(
            "name = {name}\nversion = own\nsize = 4\ncolors = rgb\nmean = 0\nstd = 1\n\
             resize = bilinear\nfit = stretch\nsigmoid = no\nthreshold = 0.5\n"
        );
        let mut settings = settings_lines(&lines).unwrap();
        let path = |name| dir.join(name).to_str().unwrap().to_owned();
        settings.insert("model".to_owned(), path(model));
        settings.insert("tags".to_owned(), path("tags.txt"));
        settings
    }

    fn files(folder: &Path) -> Vec<String> {
        let mut files: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        files
    }

    #[test]
    fn what_is_added_is_listed_until_it_is_removed_and_the_files_stay() {
        let dir = TempDir::new("own-store");
        let mine = dir.path().join("mine");
        fs::create_dir(&mine).unwrap();
        let store = OwnStore::new(&dir.path().join("taggers"));
        assert!(store.list().is_empty());

        let first = store.save(settings(&mine, "Zed", "a.onnx")).unwrap();
        assert_eq!((first.name.as_str(), &first.problem), ("Zed", &None));
        // One whose name is taken, also by a built-in one, gets another.
        let second = store.save(settings(&mine, "zed", "b.onnx")).unwrap();
        assert_eq!(second.name, "zed (2)");
        let third = store.save(settings(&mine, "JoyTag", "c.onnx")).unwrap();
        assert_eq!(third.name, "JoyTag (2)");
        // The same model again takes the place of what was there.
        let again = store.save(settings(&mine, "Zed", "a.onnx")).unwrap();
        assert_eq!(
            (again.id.as_str(), again.name.as_str()),
            (&*first.id, "Zed")
        );
        let names: Vec<String> = store.list().into_iter().map(|own| own.name).collect();
        assert_eq!(names, ["JoyTag (2)", "Zed", "zed (2)"]);

        store.remove(&first.id).unwrap();
        assert_eq!(store.list().len(), 2);
        assert!(!first.folder.exists());
        assert_eq!(files(&mine), ["a.onnx", "b.onnx", "c.onnx", "tags.txt"]);
    }

    #[test]
    fn files_that_are_gone_are_said_to_be_and_may_come_back() {
        let dir = TempDir::new("own-gone");
        let store = OwnStore::new(dir.path());
        let saved = store.save(settings(dir.path(), "Mine", "a.onnx")).unwrap();
        fs::rename(dir.path().join("a.onnx"), dir.path().join("b.onnx")).unwrap();
        let problem = store.list()[0].problem.clone().unwrap();
        assert!(
            problem.contains("a.onnx is not there any more"),
            "{problem}"
        );
        fs::rename(dir.path().join("b.onnx"), dir.path().join("a.onnx")).unwrap();
        assert_eq!(store.list(), [saved]);
    }

    #[test]
    fn a_draft_is_gone_once_it_has_been_tried() {
        let dir = TempDir::new("own-draft");
        let store = OwnStore::new(dir.path());
        let settings = settings(dir.path(), "Mine", "a.onnx");
        let draft = store.draft(&settings).unwrap();
        let folder = draft.folder().to_owned();
        assert_eq!(Model::open(&folder).unwrap().name(), "Mine");
        // Not one of the list.
        assert!(store.list().is_empty());
        drop(draft);
        assert!(!folder.exists());

        std::mem::forget(store.draft(&settings).unwrap());
        store.clear_drafts();
        assert!(files(&dir.path().join(FOLDER)).is_empty());
    }
}
