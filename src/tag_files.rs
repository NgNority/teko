//! Tags in text files: reading the ones that downloaders save beside pictures,
//! and writing the library's tags out as such files.
//!
//! A file holds one tag to a line, or several with commas between them.
//! `artist:`, `character:`, `series:` and `meta:` say what sort a tag is, and
//! `rating:` gives the rating. What is written here reads back the same.

mod bar;
#[cfg(test)]
mod tests;

use std::collections::hash_map::Entry as Slot;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::library::{
    Category, Error, FolderId, Library, PictureId, Rating, Records, Result, Source, TagId, tag_name,
};
use crate::search::KEYS;
use crate::tagging::{PREFIXES, split_category};

pub use bar::{DECLINED, EXPORT_HOVER, TagFiles};

/// A bigger file than this is not a list of tags.
const MAX_BYTES: u64 = 64 * 1024;
/// Nor is a longer entry than this, in bytes, a tag.
const MAX_NAME: usize = 300;
/// The most pictures changed at once, so that others can write in between.
const BATCH: usize = 256;
/// How many of the new tags are named when they are offered.
const SAMPLES: usize = 5;

#[derive(Debug, PartialEq)]
enum Entry {
    /// The category is `None` if the file did not say.
    Tag(String, Option<Category>),
    Rating(Rating),
    /// Cannot be a tag.
    Unusable,
}

/// What one entry of a text file says.
fn entry(text: &str) -> Entry {
    let mut text = text.trim().to_owned();
    // Captions for training models often write `name \(series\)`.
    if text.contains("\\(") && text.contains("\\)") {
        text = text.replace("\\(", "(").replace("\\)", ")");
    }
    let (category, name) = split_category(&text);
    if category.is_none()
        && let Some((key, value)) = name.split_once(':')
        && key.trim().eq_ignore_ascii_case("rating")
    {
        return match value.trim().to_ascii_lowercase().as_str() {
            "g" | "general" | "safe" => Entry::Rating(Rating::General),
            "s" | "sensitive" => Entry::Rating(Rating::Sensitive),
            "q" | "questionable" => Entry::Rating(Rating::Questionable),
            "e" | "explicit" => Entry::Rating(Rating::Explicit),
            _ => Entry::Unusable,
        };
    }
    match tag_name(name) {
        Some(name) if name.len() <= MAX_NAME && !reads_as_filter(&name) => {
            Entry::Tag(name, category)
        }
        _ => Entry::Unusable,
    }
}

/// Search would take such a name for a filter, and never find the tag.
fn reads_as_filter(name: &str) -> bool {
    name.split_once(':')
        .is_some_and(|(key, _)| KEYS.contains(&key))
}

fn entries(text: &str) -> impl Iterator<Item = Entry> {
    text.trim_start_matches('\u{feff}')
        .split([',', '\n', '\r'])
        .filter(|part| !part.trim().is_empty())
        .map(entry)
}

/// The contents of a text file, unless it is plainly not a list of tags.
fn read(file: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(file)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Finds the text files beside pictures, listing each folder once.
#[derive(Default)]
struct Beside {
    /// By folder, its text files by their names without `.txt`.
    folders: HashMap<PathBuf, HashMap<OsString, PathBuf>>,
}

impl Beside {
    /// `a.jpg.txt` beside `a.jpg`, or else `a.txt`.
    fn text_file(&mut self, picture: &Path) -> Option<&Path> {
        let folder = picture.parent()?;
        if !self.folders.contains_key(folder) {
            self.folders.insert(folder.to_owned(), text_files(folder));
        }
        let found = &self.folders[folder];
        found
            .get(picture.file_name()?)
            .or_else(|| found.get(picture.file_stem()?))
            .map(PathBuf::as_path)
    }
}

fn text_files(folder: &Path) -> HashMap<OsString, PathBuf> {
    let Ok(listed) = fs::read_dir(folder) else {
        return HashMap::new();
    };
    listed
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let text = path.extension()?.eq_ignore_ascii_case("txt");
            // Not a folder, or something that reading would wait on for ever.
            let stem = (text && path.is_file()).then(|| path.file_stem())??;
            Some((stem.to_owned(), path))
        })
        .collect()
}

/// What one picture would get.
struct Addition {
    picture: PictureId,
    tags: Vec<String>,
    rating: Option<Rating>,
}

/// What the text files hold that the library does not.
#[derive(Default)]
pub struct Found {
    additions: Vec<Addition>,
    /// For the tags the files say the sort of.
    categories: HashMap<String, Category>,
    /// The text files that have something new.
    pub sources: Vec<PathBuf>,
    /// Tags that would be put on pictures.
    pub tags: usize,
    pub ratings: usize,
    /// Some of the new tags.
    pub sample: Vec<String>,
}

impl Found {
    pub fn pictures(&self) -> usize {
        self.additions.len()
    }
}

#[derive(Default)]
struct Wanted {
    tags: Vec<String>,
    rating: Option<Rating>,
    sources: Vec<PathBuf>,
}

/// Looks beside every picture for tags it does not have. Tags taken off by
/// hand stay off, so they do not count. The text files in `skip` are left out.
pub fn find(library: &Library, skip: &HashSet<PathBuf>) -> Result<Found> {
    let folders: HashMap<FolderId, PathBuf> = library
        .folders()?
        .into_iter()
        .map(|folder| (folder.id, folder.path))
        .collect();
    let mut beside = Beside::default();
    let mut found = Found::default();
    // Identical files share a picture, which gets what all their texts say.
    let mut wanted: BTreeMap<PictureId, Wanted> = BTreeMap::new();
    for file in library.files()? {
        let Some(folder) = folders.get(&file.folder) else {
            continue;
        };
        if file.missing {
            continue;
        }
        let Some(source) = beside.text_file(&file.path.under(folder)) else {
            continue;
        };
        if skip.contains(source) {
            continue;
        }
        let Some(text) = read(source) else { continue };
        let wanted = wanted.entry(file.picture).or_default();
        wanted.sources.push(source.to_owned());
        for entry in entries(&text) {
            match entry {
                Entry::Tag(name, category) => {
                    if let Some(category) = category.filter(|&named| named != Category::General) {
                        found.categories.entry(name.clone()).or_insert(category);
                    }
                    wanted.tags.push(name);
                }
                Entry::Rating(rating) => wanted.rating = Some(rating),
                Entry::Unusable => {}
            }
        }
    }

    // Aliases first, so that a tag's own name wins.
    let mut names: HashMap<String, TagId> = library
        .aliases()?
        .into_iter()
        .map(|alias| (alias.name, alias.tag))
        .collect();
    names.extend(library.tags()?.into_iter().map(|tag| (tag.name, tag.id)));
    let mut sources = HashSet::new();
    for (picture, wanted) in wanted {
        let has: HashSet<TagId> = library
            .tags_of(picture)?
            .iter()
            .map(|on| on.tag.id)
            .collect();
        // Two names for one tag count once.
        let mut seen = HashSet::new();
        let mut tags = Vec::new();
        for name in wanted.tags {
            let tag = names.get(&name).copied();
            if let Some(tag) = tag
                && (has.contains(&tag) || library.tagging(picture, tag)?.is_some())
            {
                continue;
            }
            if seen.insert(tag.map_or_else(|| Err(name.clone()), Ok)) {
                tags.push(name);
            }
        }
        let rating = match wanted.rating {
            Some(rating) => library.picture(picture)?.and_then(|before| {
                let open = matches!(before.rating_by, None | Some(Source::Tagger(_)));
                open.then_some(rating)
            }),
            None => None,
        };
        if tags.is_empty() && rating.is_none() {
            continue;
        }
        for name in &tags {
            if found.sample.len() < SAMPLES && !found.sample.contains(name) {
                found.sample.push(name.clone());
            }
        }
        for source in wanted.sources {
            if sources.insert(source.clone()) {
                found.sources.push(source);
            }
        }
        found.tags += tags.len();
        found.ratings += usize::from(rating.is_some());
        found.additions.push(Addition {
            picture,
            tags,
            rating,
        });
    }
    Ok(found)
}

#[derive(Default)]
pub struct Imported {
    /// The pictures that were changed.
    pub pictures: Vec<PictureId>,
    /// Tags put on pictures.
    pub tags: usize,
    pub ratings: usize,
    /// Why it stopped early. What was done before stays.
    pub error: Option<Error>,
}

/// Puts what was found on the pictures, marked as imported. `progress` is told
/// how many pictures are done.
pub fn import(library: &mut Library, found: &Found, mut progress: impl FnMut(usize)) -> Imported {
    let mut imported = Imported::default();
    for batch in found.additions.chunks(BATCH) {
        let done = library.edit(|edit| {
            let (mut tags, mut ratings) = (0, 0);
            for addition in batch {
                for name in &addition.tags {
                    let category = found.categories.get(name);
                    let tag = edit.tag_for(name, *category.unwrap_or(&Category::General))?;
                    let before = edit.add_tag(addition.picture, tag, &Source::Import, 1.0)?;
                    tags += usize::from(before.is_none());
                }
                if let Some(rating) = addition.rating {
                    edit.set_rating(addition.picture, Some(rating), &Source::Import)?;
                    ratings += 1;
                }
            }
            Ok((tags, ratings))
        });
        match done {
            Ok((tags, ratings)) => {
                imported.tags += tags;
                imported.ratings += ratings;
                let pictures = batch.iter().map(|addition| addition.picture);
                imported.pictures.extend(pictures);
                progress(imported.pictures.len());
            }
            Err(error) => {
                imported.error = Some(error);
                break;
            }
        }
    }
    imported
}

#[derive(Debug, Default, PartialEq)]
pub struct Exported {
    pub written: usize,
    /// A file of that name was already there, and was left as it was.
    pub kept: usize,
    pub failed: usize,
    /// Why the first of those failed.
    pub error: Option<String>,
}

/// Writes `a.jpg.txt` for each picture file `a.jpg` that has tags or a rating,
/// in the folder `to`, laid out as the pictures are. `only` names the picture
/// files to do; without it, every one is done. A file that is already there is
/// never written over. `progress` is told how many are done, and of how many.
///
/// Pictures from one added folder are laid out from `to` itself, so choosing
/// that folder puts each text beside its picture. From several, each gets a
/// folder of its own name inside `to`.
pub fn export(
    library: &Library,
    only: Option<&HashSet<PathBuf>>,
    to: &Path,
    mut progress: impl FnMut(usize, usize),
) -> Result<Exported> {
    let folders: HashMap<FolderId, PathBuf> = library
        .folders()?
        .into_iter()
        .map(|folder| (folder.id, folder.path))
        .collect();
    let mut files = library.files()?;
    files.retain(|file| {
        !file.missing
            && folders.get(&file.folder).is_some_and(|folder| {
                only.is_none_or(|only| only.contains(&file.path.under(folder)))
            })
    });
    let used: BTreeMap<FolderId, &Path> = files
        .iter()
        .map(|file| (file.folder, folders[&file.folder].as_path()))
        .collect();
    let places = places(&used, to);

    let mut exported = Exported::default();
    // Identical files share a picture, and so its text.
    let mut texts: HashMap<PictureId, String> = HashMap::new();
    for (number, file) in files.iter().enumerate() {
        let text = match texts.entry(file.picture) {
            Slot::Occupied(slot) => slot.into_mut(),
            Slot::Vacant(slot) => slot.insert(text_of(library, file.picture)?),
        };
        if !text.is_empty() {
            let mut name = file.path.under(&places[&file.folder]).into_os_string();
            name.push(".txt");
            match write_new(Path::new(&name), text) {
                Ok(true) => exported.written += 1,
                Ok(false) => exported.kept += 1,
                Err(error) => {
                    exported.failed += 1;
                    exported
                        .error
                        .get_or_insert_with(|| format!("{}: {error}", Path::new(&name).display()));
                }
            }
        }
        progress(number + 1, files.len());
    }
    Ok(exported)
}

/// Where in `to` the files of each added folder go.
fn places(used: &BTreeMap<FolderId, &Path>, to: &Path) -> HashMap<FolderId, PathBuf> {
    let mut taken = HashSet::new();
    used.iter()
        .map(|(&id, folder)| {
            if used.len() == 1 {
                return (id, to.to_owned());
            }
            // The top of a drive has no name.
            let name = folder.file_name().unwrap_or("folder".as_ref());
            let mut unique = name.to_owned();
            let mut number = 1;
            // Without regard to case, as most Macs and Windows have it.
            while !taken.insert(unique.to_string_lossy().to_lowercase()) {
                number += 1;
                unique = name.to_owned();
                unique.push(format!(" ({number})"));
            }
            (id, to.join(unique))
        })
        .collect()
}

/// The text file for a picture. Empty if there is nothing to say.
fn text_of(library: &Library, picture: PictureId) -> Result<String> {
    let mut tags = library.tags_of(picture)?;
    // Who and what first, then the rest. Each group stays in order of name.
    tags.sort_by_key(|on| match on.tag.category {
        Category::Artist => 0,
        Category::Character => 1,
        Category::Series => 2,
        Category::General => 3,
        Category::Meta => 4,
    });
    let mut text = String::new();
    for on in tags {
        let (name, category) = (on.tag.name, on.tag.category);
        // A general tag goes bare, unless it would then read as something else.
        let bare = category == Category::General && entry(&name) == Entry::Tag(name.clone(), None);
        if !bare && let Some((word, _)) = PREFIXES.iter().find(|(_, named)| *named == category) {
            text.push_str(word);
            text.push(':');
        }
        text.push_str(&name);
        text.push('\n');
    }
    if let Some(rating) = library.picture(picture)?.and_then(|picture| picture.rating) {
        text.push_str("rating:");
        text.push_str(rating.word());
        text.push('\n');
    }
    Ok(text)
}

/// Writes a new file. `false` if something of that name is already there, which
/// is left alone.
fn write_new(file: &Path, text: &str) -> io::Result<bool> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut new = match OpenOptions::new().write(true).create_new(true).open(file) {
        Ok(new) => new,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(error),
    };
    if let Err(error) = new.write_all(text.as_bytes()) {
        // Ours, and only half there.
        drop(new);
        let _ = fs::remove_file(file);
        return Err(error);
    }
    Ok(true)
}
