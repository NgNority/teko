//! The library held in memory, arranged for searching.
//!
//! Every picture has a place, its number in `items`. Each tag keeps the places
//! of the pictures that have it, in order, and a search works on sets of places.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::panic::resume_unwind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::thread;

use super::Context;
use super::bits::Bits;
use super::filter::{Filter, Pattern, glob, hundredths};
use super::query::{self, Node, Problem};
use super::sort::{By, Order};
use crate::library::{
    Category, FileRecord, FolderId, Kind, Library, Picture, PictureId, Rating, Records,
    RelativePath, Result, TagId, TaggerId, TaggerLook,
};
use crate::priority;

/// The most threads that read the library at once to build the index.
const READERS: usize = 4;

const CATEGORIES: usize = 5;
/// The categories by their numbers.
const CATEGORY: [Category; CATEGORIES] = [
    Category::General,
    Category::Character,
    Category::Series,
    Category::Artist,
    Category::Meta,
];

/// The tags there are to search for, for suggesting them.
#[derive(Debug, Default)]
pub struct Vocabulary {
    /// The most used first.
    pub tags: Vec<Word>,
    /// The taggers that pictures were tagged by, as `tagger:` takes them, with
    /// how many, the most first.
    pub taggers: Vec<(String, u32)>,
}

/// A tag and how many of some pictures have it.
#[derive(Clone, Debug, PartialEq)]
pub struct Counted {
    pub name: String,
    pub category: Category,
    pub count: u32,
}

/// The most of each category that [`most_common`] keeps, in the order the
/// categories are listed.
const MOST_COMMON: [(Category, usize); CATEGORIES] = [
    (Category::Artist, 10),
    (Category::Series, 10),
    (Category::Character, 10),
    (Category::General, 30),
    (Category::Meta, 10),
];

/// The most common of `tags` in each category, category by category, the most
/// common first. Tags that no picture has are left out.
pub fn most_common<'a>(tags: impl Iterator<Item = (&'a str, Category, u32)>) -> Vec<Counted> {
    let mut by_category: [Vec<(Reverse<u32>, &str)>; CATEGORIES] = Default::default();
    for (name, category, count) in tags {
        if count > 0 {
            by_category[category as usize].push((Reverse(count), name));
        }
    }
    let mut common = Vec::new();
    for (category, most) in MOST_COMMON {
        let tags = &mut by_category[category as usize];
        if tags.len() > most {
            tags.select_nth_unstable(most);
            tags.truncate(most);
        }
        tags.sort_unstable();
        common.extend(tags.iter().map(|&(Reverse(count), name)| Counted {
            name: name.to_owned(),
            category,
            count,
        }));
    }
    common
}

/// One tag in a [`Vocabulary`].
#[derive(Debug, PartialEq)]
pub struct Word {
    pub name: String,
    pub category: Category,
    /// How many pictures a search for it finds.
    pub count: u32,
    /// Other names a search finds it by.
    pub aliases: Vec<String>,
}

struct Item {
    picture: Picture,
    /// The tags it was given, by their numbers here, in order.
    tags: Vec<u32>,
    /// How many tags of each category it has, implied ones included.
    counts: [u32; CATEGORIES],
    /// Its files that are there, by folder and path.
    files: Vec<File>,
    /// `None` if no tagger has looked at it.
    look: Option<TaggerLook>,
}

/// The tags of one run of pictures, as [`Reading::part`] arranges them.
struct Part {
    /// The place, tags and counts of each picture that has any.
    items: Vec<(u32, Vec<u32>, [u32; CATEGORIES])>,
    /// For each tag, the places in the run that were given it, in order.
    tags: Vec<Vec<u32>>,
}

struct File {
    folder: FolderId,
    path: RelativePath,
    /// The folder it is in, in `dirs`.
    dir: u32,
    /// The file's name in lowercase.
    name: Box<str>,
    /// Nanoseconds since 1970.
    modified: i64,
}

#[derive(Default)]
struct Tag {
    name: String,
    category: usize,
    /// Places of the pictures that were given it, in order.
    pictures: Vec<u32>,
    /// Every tag it implies, directly or not.
    implies: Vec<u32>,
    /// Every tag that implies it, directly or not.
    implied_by: Vec<u32>,
}

/// The folders that files are in, each once, from the added folder down:
/// lowercase, with `/` before, between and after the parts.
#[derive(Default)]
struct Dirs {
    names: Vec<String>,
    numbers: HashMap<String, u32>,
}

impl Dirs {
    fn number(&mut self, name: String) -> u32 {
        if let Some(&number) = self.numbers.get(&name) {
            return number;
        }
        let number = self.names.len() as u32;
        self.names.push(name.clone());
        self.numbers.insert(name, number);
        number
    }
}

/// Gives each file that is there to its picture.
fn attach(
    places: &HashMap<PictureId, u32>,
    folders: &HashMap<FolderId, PathBuf>,
    dirs: &mut Dirs,
    items: &mut [Item],
    files: Vec<FileRecord>,
) {
    // Files of one folder tend to come together, so the last is kept.
    let mut last: Option<(FolderId, PathBuf, u32)> = None;
    for file in files {
        let Some(&place) = places.get(&file.picture) else {
            continue;
        };
        let Some(folder) = folders.get(&file.folder) else {
            continue;
        };
        if file.missing {
            continue;
        }
        let relative = Path::new(file.path.as_os_str());
        let parent = relative.parent().unwrap_or(Path::new(""));
        let dir = match &last {
            Some((id, path, dir)) if *id == file.folder && path == parent => *dir,
            _ => {
                // Nothing above the added folder is searched: it differs
                // from one computer to another, and holds words that would
                // match everything.
                let added = folder.file_name().unwrap_or_default();
                let inside = Path::new(added).join(parent);
                let inside = lowercase(inside.as_os_str()).replace('\\', "/");
                let mut name = format!("/{inside}");
                if !name.ends_with('/') {
                    name.push('/');
                }
                let dir = dirs.number(name);
                last = Some((file.folder, parent.to_owned(), dir));
                dir
            }
        };
        let name = lowercase(relative.file_name().unwrap_or_default()).into();
        items[place as usize].files.push(File {
            folder: file.folder,
            path: file.path,
            dir,
            name,
            modified: file.modified,
        });
    }
}

/// How many tags of each category a picture with the tags `on`, which are in
/// order, has: its own and those they imply.
fn counts(tags: &[Tag], on: &[u32]) -> [u32; CATEGORIES] {
    let mut counts = [0; CATEGORIES];
    let mut implied: Vec<u32> = Vec::new();
    for &tag in on {
        let tag = &tags[tag as usize];
        counts[tag.category] += 1;
        implied.extend(&tag.implies);
    }
    implied.sort_unstable();
    implied.dedup();
    for tag in implied {
        if on.binary_search(&tag).is_err() {
            counts[tags[tag as usize].category] += 1;
        }
    }
    counts
}

/// What reading a run of pictures' tags needs of the index.
#[derive(Clone, Copy)]
struct Reading<'a> {
    places: &'a HashMap<PictureId, u32>,
    numbers: &'a HashMap<TagId, u32>,
    tags: &'a [Tag],
}

impl Reading<'_> {
    /// Reads the tags of one run of pictures and arranges them, which is most
    /// of the work of building the index. Changes nothing, so that several
    /// runs can be read at once.
    fn part(self, records: &impl Records, run: RangeInclusive<i64>) -> Result<Part> {
        let mut part = Part {
            items: Vec::new(),
            tags: vec![Vec::new(); self.tags.len()],
        };
        let mut last: Option<(PictureId, Option<u32>)> = None;
        let mut on = Vec::new();
        let mut finish = |place: Option<u32>, on: &mut Vec<u32>| {
            if let Some(place) = place
                && !on.is_empty()
            {
                on.sort_unstable();
                part.items.push((place, on.clone(), counts(self.tags, on)));
                // Rows come by picture, and places were given in the same
                // order, so each tag's list is built already sorted.
                for &tag in on.iter() {
                    part.tags[tag as usize].push(place);
                }
            }
            on.clear();
        };
        records.for_each_picture_tag(run, |picture, tag| {
            let place = match last {
                Some((id, place)) if id == picture => place,
                before => {
                    finish(before.and_then(|(_, place)| place), &mut on);
                    self.places.get(&picture).copied()
                }
            };
            last = Some((picture, place));
            // Either can be missing if it was added while this was reading.
            if let Some(&number) = self.numbers.get(&tag) {
                on.push(number);
            }
        })?;
        finish(last.and_then(|(_, place)| place), &mut on);
        Ok(part)
    }
}

#[derive(Default)]
pub struct Index {
    items: Vec<Item>,
    places: HashMap<PictureId, u32>,
    /// The pictures that can be found: those with a file.
    shown: Bits,
    /// By number. A deleted tag leaves its number empty.
    tags: Vec<Tag>,
    numbers: HashMap<TagId, u32>,
    /// Tag names and aliases.
    names: HashMap<String, u32>,
    folders: HashMap<FolderId, PathBuf>,
    dirs: Dirs,
    /// The names of the taggers, as `tagger:` takes them.
    taggers: Vec<(TaggerId, String)>,
    /// Where each place comes when sorted by name. Worked out when first
    /// needed, and dropped when files change.
    name_ranks: OnceLock<Vec<u32>>,
}

impl Index {
    /// Reads the whole library, on several threads at once where there are
    /// the cores for it.
    pub fn build(library: &Library) -> Result<Self> {
        let cores = thread::available_parallelism().map_or(1, usize::from);
        Self::build_with(library, cores.min(READERS))
    }

    /// [`Self::build`], reading the taggings on `threads` threads.
    pub(super) fn build_with(library: &Library, threads: usize) -> Result<Self> {
        let mut index = Self::default();
        index.read_tags(library)?;
        for picture in library.pictures()? {
            index.place(picture);
        }

        // Each thread takes a run of places. Places were given by picture
        // number, so that is a run of numbers, and the last run takes any
        // picture added since.
        let count = index.items.len();
        let threads = threads.clamp(1, count.max(1));
        let first = |part: usize| match part {
            0 => i64::MIN,
            _ => index.items[part * count / threads].picture.id.0,
        };
        let runs: Vec<RangeInclusive<i64>> = (0..threads)
            .map(|part| match part + 1 {
                next if next < threads => first(part)..=first(next) - 1,
                _ => first(part)..=i64::MAX,
            })
            .collect();
        let Self {
            places,
            numbers,
            tags,
            items,
            folders,
            dirs,
            taggers,
            ..
        } = &mut index;
        // What a thread needs to read a run. The files go elsewhere, so they
        // can be given to their pictures meanwhile.
        let reading = Reading {
            places,
            numbers,
            tags,
        };
        let mut files = || -> Result<()> {
            *folders = read_folders(library)?;
            attach(places, folders, dirs, items, library.files()?);
            // Read after the pictures, so one added since is passed over.
            for (picture, look) in library.tagger_looks()? {
                if let Some(&place) = places.get(&picture) {
                    items[place as usize].look = Some(look);
                }
            }
            *taggers = read_taggers(library)?;
            Ok(())
        };
        let parts = if threads == 1 {
            files()?;
            vec![reading.part(library, runs[0].clone())?]
        } else {
            let readers = (0..threads)
                .map(|_| library.reader())
                .collect::<Result<Vec<_>>>()?;
            thread::scope(|scope| {
                let parts: Vec<_> = readers
                    .into_iter()
                    .zip(runs)
                    .map(|(reader, run)| {
                        scope.spawn(move || {
                            priority::user_is_waiting();
                            reading.part(&reader, run)
                        })
                    })
                    .collect();
                // This connection has nothing else to do meanwhile.
                files()?;
                parts
                    .into_iter()
                    .map(|part| part.join().unwrap_or_else(|panic| resume_unwind(panic)))
                    .collect::<Result<Vec<_>>>()
            })?
        };
        index.take_parts(parts);
        index.find_shown();
        Ok(index)
    }

    /// Puts together what [`Reading::part`] read of each run, in order.
    fn take_parts(&mut self, parts: Vec<Part>) {
        for (number, tag) in self.tags.iter_mut().enumerate() {
            let count = parts.iter().map(|part| part.tags[number].len()).sum();
            tag.pictures.reserve_exact(count);
            for part in &parts {
                tag.pictures.extend_from_slice(&part.tags[number]);
            }
        }
        for part in parts {
            for (place, tags, counts) in part.items {
                let item = &mut self.items[place as usize];
                item.tags = tags;
                item.counts = counts;
            }
        }
    }

    /// How many pictures a search can find.
    pub fn len(&self) -> usize {
        self.shown.count()
    }

    /// Every picture read into the index, also those that cannot be found.
    pub fn pictures(&self) -> impl Iterator<Item = PictureId> {
        self.items.iter().map(|item| item.picture.id)
    }

    /// Where a picture's files are, the one that `order:name` sorts by first.
    /// Nothing for a picture that cannot be found.
    pub fn files(&self, picture: PictureId) -> impl Iterator<Item = PathBuf> {
        let item = self
            .places
            .get(&picture)
            .map(|&place| &self.items[place as usize]);
        item.into_iter()
            .flat_map(|item| &item.files)
            .filter_map(|file| Some(file.path.under(self.folders.get(&file.folder)?)))
    }

    /// Every tag with its aliases and how many pictures a search for it finds,
    /// the most used first.
    pub fn vocabulary(&self) -> Vocabulary {
        let mut aliases: Vec<Vec<String>> = vec![Vec::new(); self.tags.len()];
        for (name, &number) in &self.names {
            if *name != self.tags[number as usize].name {
                aliases[number as usize].push(name.clone());
            }
        }
        let mut tags: Vec<Word> = self
            .numbers
            .values()
            .map(|&number| {
                let tag = &self.tags[number as usize];
                let count = if tag.implied_by.is_empty() {
                    let found = tag.pictures.iter();
                    found.filter(|&&place| self.shown.contains(place)).count()
                } else {
                    let mut found = Bits::none(self.items.len());
                    let implying = tag.implied_by.iter().map(|&n| &self.tags[n as usize]);
                    for tag in std::iter::once(tag).chain(implying) {
                        tag.pictures.iter().for_each(|&place| found.insert(place));
                    }
                    found.intersect(&self.shown);
                    found.count()
                };
                let mut aliases = std::mem::take(&mut aliases[number as usize]);
                aliases.sort_unstable();
                Word {
                    name: tag.name.clone(),
                    category: CATEGORY[tag.category],
                    count: count as u32,
                    aliases,
                }
            })
            .collect();
        tags.sort_unstable_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        Vocabulary {
            tags,
            taggers: self.tagger_counts(),
        }
    }

    /// How many pictures a search finds for each tagger that has any.
    fn tagger_counts(&self) -> Vec<(String, u32)> {
        let mut counts = vec![0u32; self.taggers.len()];
        for (place, item) in self.items.iter().enumerate() {
            if let Some(look) = item.look
                && self.shown.contains(place as u32)
                && let Some(at) = self.taggers.iter().position(|&(id, _)| id == look.tagger)
            {
                counts[at] += 1;
            }
        }
        // Two names that differ only in case or spaces are one in a search.
        let mut named: HashMap<&str, u32> = HashMap::new();
        for ((_, name), count) in self.taggers.iter().zip(counts) {
            if count > 0 {
                *named.entry(name).or_default() += count;
            }
        }
        let mut named: Vec<(String, u32)> = named
            .into_iter()
            .map(|(name, count)| (name.to_owned(), count))
            .collect();
        named.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        named
    }

    /// The most common tags of these pictures, implied ones included.
    pub fn common_tags(&self, pictures: impl Iterator<Item = PictureId>) -> Vec<Counted> {
        let mut found = Bits::none(self.items.len());
        for picture in pictures {
            if let Some(&place) = self.places.get(&picture) {
                found.insert(place);
            }
        }
        // Tag by tag rather than picture by picture: each tag's list is read
        // in one run, which is many times faster with a large library.
        //
        // Which tag each picture was last counted for, so that one which has
        // several that imply it counts once.
        let mut counted = vec![u32::MAX; self.items.len()];
        let tags = (0u32..).zip(&self.tags).map(|(number, tag)| {
            let count = if tag.implied_by.is_empty() {
                let pictures = tag.pictures.iter();
                pictures
                    .map(|&place| u32::from(found.contains(place)))
                    .sum()
            } else {
                let implying = tag.implied_by.iter().map(|&n| &self.tags[n as usize]);
                let mut count = 0;
                for tag in std::iter::once(tag).chain(implying) {
                    for &place in &tag.pictures {
                        let last = &mut counted[place as usize];
                        count += u32::from(*last != number && found.contains(place));
                        *last = number;
                    }
                }
                count
            };
            (tag.name.as_str(), CATEGORY[tag.category], count)
        });
        most_common(tags)
    }

    /// Reads these pictures again, with their tags and files. Takes in new ones
    /// and drops deleted ones. On an error the index is as it was.
    pub fn refresh(&mut self, records: &impl Records, pictures: &[PictureId]) -> Result<()> {
        // Everything is read before anything is changed.
        let folders = read_folders(records)?;
        // A tagger may have looked for the first time.
        let taggers = read_taggers(records)?;
        let mut seen = HashSet::new();
        let mut read = Vec::new();
        for &id in pictures.iter().filter(|&&id| seen.insert(id)) {
            let picture = records.picture(id)?;
            let (tags, files, look) = match picture {
                Some(_) => (
                    records.tags_of(id)?,
                    records.files_of(id)?,
                    records.tagger_look(id)?,
                ),
                None => Default::default(),
            };
            read.push((id, picture, tags, files, look));
        }
        self.folders = folders;
        self.taggers = taggers;

        // What each tag's list loses and gains, applied once at the end.
        let mut lost: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut gained: HashMap<u32, Vec<u32>> = HashMap::new();
        for (id, picture, on, files, look) in read {
            let mut tags: Vec<u32> = on
                .into_iter()
                .map(|on| match self.numbers.get(&on.tag.id) {
                    Some(&number) => number,
                    // A tag made by this edit.
                    None => self.add_tag(on.tag.id, on.tag.name, on.tag.category),
                })
                .collect();
            tags.sort_unstable();

            let place = match (self.places.get(&id), picture) {
                (Some(&place), Some(picture)) => {
                    self.items[place as usize].picture = picture;
                    place
                }
                (None, Some(picture)) => self.place(picture),
                (Some(&place), None) => {
                    self.places.remove(&id);
                    place
                }
                (None, None) => continue,
            };
            let item = &mut self.items[place as usize];
            for &tag in item
                .tags
                .iter()
                .filter(|tag| tags.binary_search(tag).is_err())
            {
                lost.entry(tag).or_default().push(place);
            }
            for &tag in tags
                .iter()
                .filter(|tag| item.tags.binary_search(tag).is_err())
            {
                gained.entry(tag).or_default().push(place);
            }
            item.tags = tags;
            item.look = look;
            item.files.clear();
            self.attach(files);
            self.shown
                .set(place, !self.items[place as usize].files.is_empty());
            self.count(place);
        }

        for (tag, mut places) in lost {
            places.sort_unstable();
            self.tags[tag as usize]
                .pictures
                .retain(|place| places.binary_search(place).is_err());
        }
        for (tag, places) in gained {
            let list = &mut self.tags[tag as usize].pictures;
            list.extend(places);
            // Sorted runs, which this merges quickly.
            list.sort();
        }
        self.name_ranks = OnceLock::new();
        Ok(())
    }

    /// Reads the tags, aliases and implications again.
    pub fn refresh_tags(&mut self, records: &impl Records) -> Result<()> {
        self.read_tags(records)?;
        self.count_all();
        Ok(())
    }

    /// Reads where every file is again.
    pub fn refresh_files(&mut self, records: &impl Records) -> Result<()> {
        let new: Vec<PictureId> = records
            .files()?
            .iter()
            .map(|file| file.picture)
            .filter(|picture| !self.places.contains_key(picture))
            .collect();
        self.read_files(records)?;
        self.refresh(records, &new)
    }

    fn place(&mut self, picture: Picture) -> u32 {
        let place = self.items.len() as u32;
        self.places.insert(picture.id, place);
        self.items.push(Item {
            picture,
            tags: Vec::new(),
            counts: [0; CATEGORIES],
            files: Vec::new(),
            look: None,
        });
        self.shown.grow(self.items.len());
        place
    }

    fn add_tag(&mut self, id: TagId, name: String, category: Category) -> u32 {
        let number = self.tags.len() as u32;
        self.numbers.insert(id, number);
        self.names.insert(name.clone(), number);
        self.tags.push(Tag {
            name,
            category: category as usize,
            ..Tag::default()
        });
        number
    }

    fn read_tags(&mut self, records: &impl Records) -> Result<()> {
        let tags = records.tags()?;
        let still: HashSet<TagId> = tags.iter().map(|tag| tag.id).collect();
        let deleted: Vec<(TagId, u32)> = self
            .numbers
            .iter()
            .filter(|(id, _)| !still.contains(id))
            .map(|(&id, &number)| (id, number))
            .collect();
        for (id, number) in deleted {
            self.numbers.remove(&id);
            let tag = std::mem::take(&mut self.tags[number as usize]);
            for place in tag.pictures {
                self.items[place as usize].tags.retain(|&t| t != number);
            }
        }

        self.names.clear();
        for tag in &mut self.tags {
            tag.implies.clear();
            tag.implied_by.clear();
        }
        for tag in tags {
            match self.numbers.get(&tag.id) {
                Some(&number) => {
                    self.names.insert(tag.name.clone(), number);
                    let kept = &mut self.tags[number as usize];
                    kept.name = tag.name;
                    kept.category = tag.category as usize;
                }
                None => {
                    self.add_tag(tag.id, tag.name, tag.category);
                }
            }
        }
        for alias in records.aliases()? {
            if let Some(&number) = self.numbers.get(&alias.tag) {
                // A tag's own name comes before an alias.
                self.names.entry(alias.name).or_insert(number);
            }
        }

        let mut direct: HashMap<u32, Vec<u32>> = HashMap::new();
        for implication in records.implications()? {
            let tag = self.numbers.get(&implication.tag);
            let implies = self.numbers.get(&implication.implies);
            if let (Some(&tag), Some(&implies)) = (tag, implies) {
                direct.entry(tag).or_default().push(implies);
            }
        }
        for &from in direct.keys() {
            let mut reached = HashSet::new();
            let mut left = vec![from];
            while let Some(next) = left.pop() {
                for &to in direct.get(&next).into_iter().flatten() {
                    if to != from && reached.insert(to) {
                        left.push(to);
                    }
                }
            }
            for &to in &reached {
                self.tags[to as usize].implied_by.push(from);
            }
            self.tags[from as usize].implies = reached.into_iter().collect();
        }
        Ok(())
    }

    fn read_files(&mut self, records: &impl Records) -> Result<()> {
        let folders = read_folders(records)?;
        let files = records.files()?;
        self.folders = folders;
        self.dirs = Dirs::default();
        for item in &mut self.items {
            item.files.clear();
        }
        self.attach(files);
        self.find_shown();
        Ok(())
    }

    /// Notes which pictures have a file, and so can be found.
    fn find_shown(&mut self) {
        self.shown = Bits::none(self.items.len());
        for (place, item) in self.items.iter().enumerate() {
            if !item.files.is_empty() {
                self.shown.insert(place as u32);
            }
        }
        self.name_ranks = OnceLock::new();
    }

    /// [`attach`], for this index.
    fn attach(&mut self, files: Vec<FileRecord>) {
        attach(
            &self.places,
            &self.folders,
            &mut self.dirs,
            &mut self.items,
            files,
        );
    }

    fn count_all(&mut self) {
        for place in 0..self.items.len() as u32 {
            self.count(place);
        }
    }

    /// Counts a picture's tags, with those its tags imply.
    fn count(&mut self, place: u32) {
        let item = &mut self.items[place as usize];
        item.counts = counts(&self.tags, &item.tags);
    }

    /// The pictures that match `text`, in the order it asks for. On any mistake,
    /// all that is wrong with it instead.
    pub fn search(
        &self,
        text: &str,
        context: &Context,
    ) -> std::result::Result<Vec<PictureId>, Vec<Problem>> {
        let mut problems = Vec::new();
        let known = |word: &str| self.names.contains_key(word);
        let query = query::parse(text, &known, &context.zone, &mut problems);
        let found = query
            .expr
            .as_ref()
            .map(|expr| self.matching(expr, context.now, &mut problems));
        if !problems.is_empty() {
            problems.sort_by_key(|problem| (problem.span.start, problem.span.end));
            return Err(problems);
        }
        let found = match found {
            Some(mut found) => {
                found.intersect(&self.shown);
                found
            }
            None => self.shown.clone(),
        };
        Ok(self.sorted(&found, query.order, context.seed))
    }

    /// The places that match. Pictures that cannot be found may be among them.
    fn matching(&self, node: &Node, now: i64, problems: &mut Vec<Problem>) -> Bits {
        match node {
            Node::All(nodes) | Node::Any(nodes) => {
                let mut nodes = nodes.iter();
                // There are always two or more.
                let mut found = match nodes.next() {
                    Some(first) => self.matching(first, now, problems),
                    None => Bits::none(self.items.len()),
                };
                for next in nodes {
                    let next = self.matching(next, now, problems);
                    if matches!(node, Node::All(_)) {
                        found.intersect(&next);
                    } else {
                        found.union(&next);
                    }
                }
                found
            }
            Node::Not(node) => {
                let mut found = self.matching(node, now, problems);
                found.invert();
                found
            }
            Node::Tag { name, span } => {
                let mut found = Bits::none(self.items.len());
                let mut any = false;
                let mut add = |number: u32| {
                    any = true;
                    let tag = &self.tags[number as usize];
                    let implying = tag.implied_by.iter().map(|&n| &self.tags[n as usize]);
                    for tag in std::iter::once(tag).chain(implying) {
                        tag.pictures.iter().for_each(|&place| found.insert(place));
                    }
                };
                if name.contains('*') {
                    for &number in self.numbers.values() {
                        if glob(name, &self.tags[number as usize].name) {
                            add(number);
                        }
                    }
                } else if let Some(&number) = self.names.get(name) {
                    add(number);
                }
                if !any {
                    problems.push(Problem {
                        span: span.clone(),
                        message: unknown(name),
                    });
                }
                found
            }
            Node::Tagger { name, span } => {
                let named: Vec<TaggerId> = self
                    .taggers
                    .iter()
                    .filter(|(_, tagger)| glob(name, tagger))
                    .map(|&(id, _)| id)
                    .collect();
                if named.is_empty() {
                    problems.push(Problem {
                        span: span.clone(),
                        message: unknown_tagger(name),
                    });
                }
                self.by(|item| item.look.is_some_and(|look| named.contains(&look.tagger)))
            }
            Node::Filter(filter) => self.filtered(filter, now),
        }
    }

    /// The places of the items that `keeps` says yes to.
    fn by(&self, keeps: impl Fn(&Item) -> bool) -> Bits {
        let mut found = Bits::none(self.items.len());
        for (place, item) in self.items.iter().enumerate() {
            if keeps(item) {
                found.insert(place as u32);
            }
        }
        found
    }

    fn filtered(&self, filter: &Filter, now: i64) -> Bits {
        let by = |keeps: &dyn Fn(&Item) -> bool| self.by(keeps);
        match filter {
            Filter::Rating(ratings) => {
                let wanted = |rating: Rating| ratings.contains(&rating);
                by(&|item| item.picture.rating.is_some_and(wanted))
            }
            Filter::Animated => by(&|item| item.picture.duration.is_some()),
            Filter::Favorite => by(&|item| item.picture.favorite),
            Filter::TagCount(category, ranges) => by(&|item| {
                let count = match category {
                    Some(category) => item.counts[*category as usize],
                    None => item.counts.iter().sum(),
                };
                ranges.contains(count.into())
            }),
            Filter::Width(ranges) => by(&|item| ranges.contains(item.picture.width.into())),
            Filter::Height(ranges) => by(&|item| ranges.contains(item.picture.height.into())),
            Filter::Pixels(ranges) => by(&|item| ranges.contains(pixels(&item.picture))),
            Filter::Ratio(ranges) => by(&|item| {
                let (width, height) = (item.picture.width, item.picture.height);
                height > 0 && ranges.contains(hundredths(f64::from(width) / f64::from(height)))
            }),
            Filter::Filesize(ranges) => by(&|item| ranges.contains(item.picture.size as i64)),
            Filter::Kind(kinds) => {
                let wanted = |kind: &Kind| kinds.contains(kind);
                by(&|item| wanted(&item.picture.kind))
            }
            Filter::Duration(ranges) => by(&|item| {
                let length = item.picture.duration;
                length.is_some_and(|length| ranges.contains(length.as_millis() as i64))
            }),
            Filter::Date(ranges) => by(&|item| {
                let file = item.files.first();
                file.is_some_and(|file| ranges.contains(seconds(file.modified)))
            }),
            Filter::Added(ranges) => by(&|item| ranges.contains(item.picture.added)),
            Filter::Age(ranges) => {
                by(&|item| ranges.contains(now.saturating_sub(item.picture.added)))
            }
            Filter::Stars(ranges) => by(&|item| ranges.contains(item.picture.stars.into())),
            Filter::Folder(pattern) => {
                let dirs = self.matching_dirs(pattern);
                by(&|item| item.files.iter().any(|file| dirs[file.dir as usize]))
            }
            Filter::Name(pattern) => {
                by(&|item| item.files.iter().any(|file| pattern.matches(&file.name)))
            }
            Filter::Looked(looked) => by(&|item| item.look.is_some() == *looked),
            Filter::Tagged(ranges) => by(&|item| {
                let look = item.look;
                look.is_some_and(|look| ranges.contains(now.saturating_sub(look.when)))
            }),
            // None did, of a picture that no tagger has looked at.
            Filter::Unsure(ranges) => by(&|item| {
                let unsure = item.look.map_or(0, |look| look.unsure);
                ranges.contains(unsure.into())
            }),
        }
    }

    fn matching_dirs(&self, pattern: &Pattern) -> Vec<bool> {
        let names = self.dirs.names.iter();
        names.map(|name| pattern.matches(name)).collect()
    }

    fn name_ranks(&self) -> &[u32] {
        self.name_ranks.get_or_init(|| {
            let mut places: Vec<u32> = (0..self.items.len() as u32).collect();
            places.sort_by_cached_key(|&place| {
                let item = &self.items[place as usize];
                let file = item.files.first();
                // The path settles names that differ only in case.
                (
                    file.map(|file| (&*file.name, file.path.as_os_str(), file.folder)),
                    item.picture.id,
                )
            });
            let mut ranks = vec![0; places.len()];
            for (rank, place) in places.into_iter().enumerate() {
                ranks[place as usize] = rank as u32;
            }
            ranks
        })
    }

    fn sorted(&self, found: &Bits, order: Order, seed: u64) -> Vec<PictureId> {
        let ranks = (order.by == By::Name).then(|| self.name_ranks());
        // Where something has no value, this puts it last either way.
        let none = if order.descending { i64::MIN } else { i64::MAX };
        let key = |place: u32, item: &Item| -> i64 {
            let picture = &item.picture;
            match order.by {
                By::Added => picture.added,
                By::Date => item.files.first().map_or(none, |file| file.modified),
                By::Name => ranks.map_or(0, |ranks| ranks[place as usize].into()),
                By::Filesize => picture.size as i64,
                By::Width => picture.width.into(),
                By::Height => picture.height.into(),
                By::Pixels => pixels(picture),
                By::Shape if picture.height == 0 => none,
                By::Shape => (i64::from(picture.width) << 24) / i64::from(picture.height),
                By::Tagcount => item.counts.iter().sum::<u32>().into(),
                By::Duration => picture
                    .duration
                    .map_or(none, |length| length.as_millis() as i64),
                By::Stars => picture.stars.into(),
                By::Tagged => item.look.map_or(none, |look| look.when),
                By::Random => shuffle(seed, picture.id.0 as u64) as i64,
            }
        };
        let mut keyed: Vec<_> = found
            .iter()
            .map(|place| {
                let item = &self.items[place as usize];
                let key = key(place, item);
                // Turned round by flipping the bits, which cannot overflow.
                let key = if order.descending { !key } else { key };
                // Equals come newest first.
                let tie = (Reverse(item.picture.added), Reverse(item.picture.id));
                (key, tie.0, tie.1)
            })
            .collect();
        keyed.sort_unstable();
        keyed.into_iter().map(|(_, _, Reverse(id))| id).collect()
    }
}

fn read_folders(records: &impl Records) -> Result<HashMap<FolderId, PathBuf>> {
    let folders = records.folders()?.into_iter();
    Ok(folders.map(|folder| (folder.id, folder.path)).collect())
}

/// The taggers by their names, lowercase and with `_` for spaces, as tags are
/// written, so that a search can name one.
fn read_taggers(records: &impl Records) -> Result<Vec<(TaggerId, String)>> {
    let taggers = records.taggers()?.into_iter();
    Ok(taggers
        .map(|(id, name)| {
            let words: Vec<&str> = name.split_whitespace().collect();
            (id, words.join("_").to_lowercase())
        })
        .collect())
}

fn unknown_tagger(name: &str) -> String {
    if name.contains('*') {
        format!("no tagger matching `{name}` has tagged anything here")
    } else {
        format!("no tagger called `{name}` has tagged anything here")
    }
}

fn unknown(name: &str) -> String {
    if name.contains('*') {
        return format!("no tag matches `{name}`");
    }
    match name.split_once(':') {
        Some((key, _)) if key.len() > 1 && key.bytes().all(|b| b.is_ascii_alphabetic()) => {
            format!("there is no tag or filter called `{name}`")
        }
        _ => format!("there is no tag called `{name}`"),
    }
}

fn pixels(picture: &Picture) -> i64 {
    i64::from(picture.width) * i64::from(picture.height)
}

fn seconds(nanoseconds: i64) -> i64 {
    nanoseconds.div_euclid(1_000_000_000)
}

fn lowercase(text: &std::ffi::OsStr) -> String {
    text.to_string_lossy().to_lowercase()
}

/// A number that looks random, the same for the same two (SplitMix64).
fn shuffle(seed: u64, value: u64) -> u64 {
    let mut x = seed.wrapping_add(value).wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}
