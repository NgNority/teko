//! What can be done to a set of pictures by hand, and taken back.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::library::{
    Category, DeletedRecord, Edit, Error, Folder, Library, MergeRecord, Picture, PictureId, Rating,
    Records, RelativePath, Result, Source, Tag, TagId, Tagging,
};

use super::rules::{self, TagChange};
use super::typed::Wanted;

/// The most actions that can be undone.
const HISTORY: usize = 200;

/// One action on a set of pictures.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Add(Vec<Wanted>),
    Remove(TagId),
    /// Makes a tag that a tagger gave count as given by hand, so that no later
    /// run takes it off.
    Keep(TagId),
    /// Gives them all this rating. If they all have it already, takes it off,
    /// unless a tagger gave it to any of them: then it is kept, as given by
    /// hand.
    Rating(Rating),
    /// The same for stars, from 1 to 5.
    Stars(u8),
    /// Makes them all favourites. If they all are, none are.
    Favorite,
}

/// What a tag is called, and what sort it is.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Named {
    pub name: String,
    pub category: Category,
}

/// One thing an action changed, with what it was before and after.
#[derive(Debug)]
pub(super) enum Step {
    Tag {
        picture: PictureId,
        tag: TagId,
        before: Option<Tagging>,
        after: Option<Tagging>,
    },
    /// A tag that was typed for the first time. An undo leaves it, unused, and
    /// a redo makes sure it is there.
    Made(Tag),
    /// A tag's name or category. `None` when there is no such tag.
    Named {
        tag: TagId,
        before: Option<Named>,
        after: Option<Named>,
    },
    Alias {
        name: String,
        before: Option<TagId>,
        after: Option<TagId>,
    },
    /// Whether taggers leave a name out, because its tag was deleted.
    Deleted {
        name: String,
        before: bool,
        after: bool,
    },
    Implication {
        tag: TagId,
        implies: TagId,
        before: bool,
        after: bool,
    },
    /// What is kept of a deleted tag, to put it back by.
    Record {
        id: i64,
        before: Option<Box<DeletedRecord>>,
        after: Option<Box<DeletedRecord>>,
    },
    /// What is kept of a merged tag, to take the merge back by.
    Merged {
        id: i64,
        before: Option<Box<MergeRecord>>,
        after: Option<Box<MergeRecord>>,
    },
    /// Whether an alias is from before merges were recorded.
    MergedBefore {
        name: String,
        before: bool,
        after: bool,
    },
    Rating {
        picture: PictureId,
        before: (Option<Rating>, Option<Source>),
        after: (Option<Rating>, Option<Source>),
    },
    Stars {
        picture: PictureId,
        before: u8,
        after: u8,
    },
    Favorite {
        picture: PictureId,
        before: bool,
        after: bool,
    },
}

#[derive(Debug)]
struct Action {
    /// Says what it did, as "Added long_hair to 100 pictures".
    label: String,
    steps: Vec<Step>,
    /// A change to the tags themselves, not to what some pictures have.
    managed: bool,
}

/// What was written, for whoever keeps a copy of the library.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Written {
    /// Whose tags, rating, stars or favourite changed.
    pub pictures: Vec<PictureId>,
    /// Whether tags' names, categories, aliases or implications changed.
    pub tags: bool,
    /// The change was to the tags themselves, so what a search shows should
    /// be found afresh.
    pub managed: bool,
    /// Which pictures wait for a tagger may have changed.
    pub queue: bool,
    /// What was done, for the user.
    pub message: String,
}

/// The actions of this run, to undo and redo.
#[derive(Default)]
pub struct History {
    done: Vec<Action>,
    undone: Vec<Action>,
}

impl History {
    /// Does `change` to all of `pictures` as one action. An action that changes
    /// nothing is not remembered.
    pub fn apply(
        &mut self,
        library: &mut Library,
        change: &Change,
        pictures: &[PictureId],
    ) -> Result<Written> {
        if pictures.is_empty() {
            return Ok(Written::default());
        }
        let action = library.edit(|edit| make(edit, change, pictures))?;
        Ok(self.keep(action))
    }

    /// Makes a change to the tags themselves, as one action. Also returns the
    /// tag to show afterwards.
    pub fn manage(
        &mut self,
        library: &mut Library,
        change: &TagChange,
    ) -> Result<(Written, Option<TagId>)> {
        let done = library.edit(|edit| rules::make(edit, change))?;
        let action = Action {
            label: done.label,
            steps: done.steps,
            managed: true,
        };
        Ok((self.keep(action), done.show))
    }

    fn keep(&mut self, action: Action) -> Written {
        let written = written(&action, action.label.clone());
        if !action.steps.is_empty() {
            self.undone.clear();
            self.done.push(action);
            if self.done.len() > HISTORY {
                self.done.remove(0);
            }
        }
        written
    }

    pub fn undo(&mut self, library: &mut Library) -> Result<Written> {
        let Some(action) = self.done.last() else {
            return Ok(Written::default());
        };
        let undone = library.edit(|edit| {
            for step in action.steps.iter().rev() {
                put(edit, step, false)?;
            }
            Ok(())
        });
        if let Err(error) = undone {
            // One that can never be undone would keep all before it from being
            // undone too. A database that is only busy can be asked again.
            if matches!(error, Error::Refused(_)) {
                self.done.pop();
            }
            return Err(error);
        }
        let written = written(action, format!("Undone: {}", action.label));
        self.undone.extend(self.done.pop());
        Ok(written)
    }

    pub fn redo(&mut self, library: &mut Library) -> Result<Written> {
        let Some(action) = self.undone.last() else {
            return Ok(Written::default());
        };
        let redone = library.edit(|edit| {
            for step in &action.steps {
                put(edit, step, true)?;
            }
            Ok(())
        });
        if let Err(error) = redone {
            if matches!(error, Error::Refused(_)) {
                self.undone.pop();
            }
            return Err(error);
        }
        let written = written(action, action.label.clone());
        self.done.extend(self.undone.pop());
        Ok(written)
    }

    /// What [`Self::undo`] would take back.
    pub fn undoes(&self) -> Option<&str> {
        self.done.last().map(|action| action.label.as_str())
    }

    /// What [`Self::redo`] would do again.
    pub fn redoes(&self) -> Option<&str> {
        self.undone.last().map(|action| action.label.as_str())
    }
}

/// Frees `name` for a tag or an alias of `tag`. A tag left behind by an undone
/// action can be in the way: one that nothing refers to is deleted.
fn clear_name(edit: &Edit, name: &str, tag: TagId) -> Result<()> {
    if let Some(other) = edit.tag_exactly(name)?
        && other.id != tag
        && edit.tag_unused(other.id)?
    {
        edit.write_tag(other.id, None)?;
    }
    Ok(())
}

/// Writes what a step changed, as it was after or before.
fn put(edit: &Edit, step: &Step, after: bool) -> Result<()> {
    match step {
        Step::Tag {
            picture,
            tag,
            before,
            after: then,
        } => edit.restore_tag(*picture, *tag, if after { then } else { before }.as_ref()),
        Step::Made(tag) => {
            if after && edit.tag(tag.id)?.is_none() {
                clear_name(edit, &tag.name, tag.id)?;
                edit.write_tag(tag.id, Some((&tag.name, tag.category)))?;
            }
            Ok(())
        }
        Step::Named {
            tag,
            before,
            after: then,
        } => match if after { then } else { before } {
            Some(named) => {
                clear_name(edit, &named.name, *tag)?;
                edit.write_tag(*tag, Some((&named.name, named.category)))
            }
            // Taking back the making of a tag: not if it has found a use.
            None if !after && !edit.tag_unused(*tag)? => Ok(()),
            None => edit.write_tag(*tag, None),
        },
        Step::Alias {
            name,
            before,
            after: then,
        } => match if after { then } else { before } {
            Some(tag) => {
                clear_name(edit, name, *tag)?;
                edit.add_alias(name, *tag)
            }
            None => edit.remove_alias(name),
        },
        Step::Deleted {
            name,
            before,
            after: then,
        } => edit.set_deleted(name, *(if after { then } else { before })),
        Step::Record {
            id,
            before,
            after: then,
        } => edit.put_deleted_record(*id, if after { then } else { before }.as_deref()),
        Step::Merged {
            id,
            before,
            after: then,
        } => edit.put_merge_record(*id, if after { then } else { before }.as_deref()),
        Step::MergedBefore {
            name,
            before,
            after: then,
        } => edit.set_merged_before(name, *(if after { then } else { before })),
        Step::Implication {
            tag,
            implies,
            before,
            after: then,
        } => {
            if *(if after { then } else { before }) {
                edit.add_implication(*tag, *implies)
            } else {
                edit.remove_implication(*tag, *implies)
            }
        }
        Step::Rating {
            picture,
            before,
            after: then,
        } => {
            let (rating, by) = if after { then } else { before };
            edit.restore_rating(*picture, *rating, by.as_ref())
        }
        Step::Stars {
            picture,
            before,
            after: then,
        } => edit.set_stars(*picture, if after { *then } else { *before }),
        Step::Favorite {
            picture,
            before,
            after: then,
        } => edit.set_favorite(*picture, if after { *then } else { *before }),
    }
}

fn written(action: &Action, message: String) -> Written {
    let mut seen = HashSet::new();
    let mut written = Written {
        managed: action.managed,
        message,
        ..Written::default()
    };
    for step in &action.steps {
        match step {
            Step::Made(_)
            | Step::Deleted { .. }
            | Step::Record { .. }
            | Step::Merged { .. }
            | Step::MergedBefore { .. } => {}
            Step::Named { .. } | Step::Alias { .. } | Step::Implication { .. } => {
                written.tags = true;
            }
            Step::Tag { picture, .. }
            | Step::Rating { picture, .. }
            | Step::Stars { picture, .. }
            | Step::Favorite { picture, .. } => {
                if seen.insert(*picture) {
                    written.pictures.push(*picture);
                }
            }
        }
    }
    written
}

fn make(edit: &Edit, change: &Change, pictures: &[PictureId]) -> Result<Action> {
    let mut steps = Vec::new();
    let label = match change {
        Change::Add(wanted) => {
            let mut names = Vec::with_capacity(wanted.len());
            for wanted in wanted {
                let tag = tag_wanted(edit, wanted, &mut steps)?;
                names.push(tag.name);
                for &picture in pictures {
                    let before = edit.add_tag(picture, tag.id, &Source::Hand, 1.0)?;
                    tag_step(edit, picture, tag.id, before, &mut steps)?;
                }
            }
            format!("Added {} to", names.join(", "))
        }
        Change::Remove(tag) => {
            let name = edit.tag(*tag)?.map(|tag| tag.name).unwrap_or_default();
            for &picture in pictures {
                let before = edit.remove_tag(picture, *tag)?;
                tag_step(edit, picture, *tag, before, &mut steps)?;
            }
            format!("Removed {name} from")
        }
        Change::Keep(tag) => {
            let name = edit.tag(*tag)?.map(|tag| tag.name).unwrap_or_default();
            for &picture in pictures {
                let by_tagger = edit.tagging(picture, *tag)?.is_some_and(|tagging| {
                    !tagging.removed && matches!(tagging.source, Source::Tagger(_))
                });
                if by_tagger {
                    let before = edit.add_tag(picture, *tag, &Source::Hand, 1.0)?;
                    tag_step(edit, picture, *tag, before, &mut steps)?;
                }
            }
            format!("Kept {name} on")
        }
        Change::Rating(rating) => {
            let all = read_all(edit, pictures)?;
            let same = all.iter().all(|picture| picture.rating == Some(*rating));
            let keeps = same && all.iter().any(rated_by_tagger);
            let to = (keeps || !same).then_some(*rating);
            for picture in all {
                // One that a tagger rated so is now rated so by hand.
                if picture.rating == to && !rated_by_tagger(&picture) {
                    continue;
                }
                let before = edit.set_rating(picture.id, to, &Source::Hand)?;
                steps.push(Step::Rating {
                    picture: picture.id,
                    before,
                    after: (to, Some(Source::Hand)),
                });
            }
            match to {
                Some(rating) if keeps => format!("Kept the {} rating on", rating_name(rating)),
                Some(rating) => format!("Rated {}:", rating_name(rating)),
                None => "Took the rating off".to_owned(),
            }
        }
        Change::Stars(stars) => {
            let all = read_all(edit, pictures)?;
            let clear = all.iter().all(|picture| picture.stars == *stars);
            let to = if clear { 0 } else { *stars };
            for picture in all {
                if picture.stars != to {
                    edit.set_stars(picture.id, to)?;
                    steps.push(Step::Stars {
                        picture: picture.id,
                        before: picture.stars,
                        after: to,
                    });
                }
            }
            match to {
                0 => "Took the stars off".to_owned(),
                1 => "Gave 1 star to".to_owned(),
                _ => format!("Gave {to} stars to"),
            }
        }
        Change::Favorite => {
            let all = read_all(edit, pictures)?;
            let to = !all.iter().all(|picture| picture.favorite);
            for picture in all {
                if picture.favorite != to {
                    edit.set_favorite(picture.id, to)?;
                    steps.push(Step::Favorite {
                        picture: picture.id,
                        before: picture.favorite,
                        after: to,
                    });
                }
            }
            if to {
                "Made favorites of".to_owned()
            } else {
                "Removed from favorites:".to_owned()
            }
        }
    };
    let mut action = Action {
        label: String::new(),
        steps,
        managed: false,
    };
    // A tag made for no picture is nothing to take back.
    if action
        .steps
        .iter()
        .all(|step| matches!(step, Step::Made(_) | Step::Deleted { .. }))
    {
        action.steps.clear();
    }
    action.label = match written(&action, String::new()).pictures.len() {
        0 => "Nothing to change".to_owned(),
        1 => format!("{label} 1 picture"),
        count => format!("{label} {count} pictures"),
    };
    Ok(action)
}

fn rated_by_tagger(picture: &Picture) -> bool {
    picture.rating.is_some() && matches!(picture.rating_by, Some(Source::Tagger(_)))
}

/// The tag asked for, made if need be. A category typed for a tag that no
/// picture has is given to it, so that a slip can be put right.
fn tag_wanted(edit: &Edit, wanted: &Wanted, steps: &mut Vec<Step>) -> Result<Tag> {
    let new = edit.tag_named(&wanted.name)?.is_none();
    // Typed by hand, so taggers may give it again.
    rules::write_deleted(edit, &wanted.name, false, steps)?;
    let id = edit.tag_for(&wanted.name, wanted.category.unwrap_or(Category::General))?;
    let Some(mut tag) = edit.tag(id)? else {
        unreachable!("the tag was just found or made");
    };
    if new {
        steps.push(Step::Made(tag.clone()));
    } else if let Some(category) = wanted.category
        && category != tag.category
        && !edit.tag_in_use(id)?
    {
        let before = edit.set_category(id, category)?;
        let named = |category| {
            Some(Named {
                name: tag.name.clone(),
                category,
            })
        };
        steps.push(Step::Named {
            tag: id,
            before: named(before),
            after: named(category),
        });
        tag.category = category;
    }
    Ok(tag)
}

/// Remembers what became of a tag on a picture, if anything did.
fn tag_step(
    edit: &Edit,
    picture: PictureId,
    tag: TagId,
    before: Option<Tagging>,
    steps: &mut Vec<Step>,
) -> Result<()> {
    let after = edit.tagging(picture, tag)?;
    if before != after {
        steps.push(Step::Tag {
            picture,
            tag,
            before,
            after,
        });
    }
    Ok(())
}

fn read_all(edit: &Edit, pictures: &[PictureId]) -> Result<Vec<Picture>> {
    let mut all = Vec::with_capacity(pictures.len());
    for &picture in pictures {
        all.extend(edit.picture(picture)?);
    }
    Ok(all)
}

pub fn rating_name(rating: Rating) -> &'static str {
    match rating {
        Rating::General => "general",
        Rating::Sensitive => "sensitive",
        Rating::Questionable => "questionable",
        Rating::Explicit => "explicit",
    }
}

/// Finds the picture in each file, by the added folder it is in.
pub struct Places {
    /// Those inside others first.
    folders: Vec<Folder>,
}

impl Places {
    pub fn read(records: &impl Records) -> Result<Self> {
        let mut folders = records.folders()?;
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.path.as_os_str().len()));
        Ok(Self { folders })
    }

    /// `None` for a file that has not been recorded yet.
    pub fn picture(&self, records: &impl Records, file: &Path) -> Result<Option<PictureId>> {
        for folder in &self.folders {
            if let Ok(inside) = file.strip_prefix(&folder.path)
                && let Some(path) = RelativePath::new(inside)
                && let Some(picture) = records.picture_at(folder.id, &path)?
            {
                return Ok(Some(picture));
            }
        }
        Ok(None)
    }
}

/// The pictures in these files, each once, and how many of the files have not
/// been recorded yet.
pub fn pictures_in<'a>(
    records: &impl Records,
    files: impl Iterator<Item = &'a PathBuf>,
) -> Result<(Vec<PictureId>, usize)> {
    let places = Places::read(records)?;
    let (mut pictures, mut seen, mut unknown) = (Vec::new(), HashSet::new(), 0);
    for file in files {
        match places.picture(records, file)? {
            Some(picture) => {
                if seen.insert(picture) {
                    pictures.push(picture);
                }
            }
            None => unknown += 1,
        }
    }
    Ok((pictures, unknown))
}

/// How many of `pictures` have a tag or a rating from a tagger.
pub fn with_automatic(records: &impl Records, pictures: &[PictureId]) -> Result<usize> {
    let mut count = 0;
    for &id in pictures {
        let rated = records.picture(id)?.as_ref().is_some_and(rated_by_tagger);
        let tags = records.tags_of(id)?;
        if rated || tags.iter().any(|on| matches!(on.source, Source::Tagger(_))) {
            count += 1;
        }
    }
    Ok(count)
}

/// What a set of pictures has, to show in the panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub pictures: usize,
    /// Files not in the library yet, which cannot be tagged.
    pub unknown: usize,
    /// Every tag any of them has, with how many have it. By category, then
    /// name.
    pub tags: Vec<(Tag, usize)>,
    /// The rating they all have. `None` if they differ.
    pub rating: Option<Option<Rating>>,
    /// The stars they all have. `None` if they differ.
    pub stars: Option<u8>,
    pub favorites: usize,
    /// With one picture, how sure the tagger was of each tag it gave, in
    /// percent.
    pub sure: HashMap<TagId, u8>,
    /// With one picture, whether a tagger gave its rating.
    pub rating_given: bool,
}

/// The order categories are shown in.
pub const CATEGORIES: [Category; 5] = [
    Category::Artist,
    Category::Series,
    Category::Character,
    Category::General,
    Category::Meta,
];

pub fn summarize<'a>(
    records: &impl Records,
    files: impl Iterator<Item = &'a PathBuf>,
) -> Result<Summary> {
    let (pictures, unknown) = pictures_in(records, files)?;
    let mut summary = Summary {
        unknown,
        ..Summary::default()
    };
    let mut counts = HashMap::new();
    let (mut sure, mut rating_given) = (HashMap::new(), false);
    for id in pictures {
        let Some(picture) = records.picture(id)? else {
            continue;
        };
        if summary.pictures == 0 {
            summary.rating = Some(picture.rating);
            summary.stars = Some(picture.stars);
        }
        summary.pictures += 1;
        summary.rating = summary.rating.filter(|&rating| rating == picture.rating);
        summary.stars = summary.stars.filter(|&stars| stars == picture.stars);
        summary.favorites += usize::from(picture.favorite);
        rating_given = rated_by_tagger(&picture);
        for on in records.tags_of(id)? {
            if matches!(on.source, Source::Tagger(_)) {
                sure.insert(on.tag.id, (on.confidence * 100.0).round() as u8);
            }
            counts.entry(on.tag.id).or_insert((on.tag, 0)).1 += 1;
        }
    }
    if summary.pictures == 1 {
        summary.sure = sure;
        summary.rating_given = rating_given;
    }
    summary.tags = counts.into_values().collect();
    summary.tags.sort_by(|(a, _), (b, _)| {
        let place = |tag: &Tag| CATEGORIES.iter().position(|&c| c == tag.category);
        (place(a), &a.name).cmp(&(place(b), &b.name))
    });
    Ok(summary)
}

/// The next file after `from` whose picture has no tags, going round to the
/// start.
pub fn next_untagged(
    records: &impl Records,
    files: &[PathBuf],
    from: usize,
) -> Result<Option<usize>> {
    let places = Places::read(records)?;
    let after = (from + 1).min(files.len());
    for index in (after..files.len()).chain(0..from.min(files.len())) {
        if let Some(picture) = places.picture(records, &files[index])?
            && records.tags_of(picture)?.is_empty()
        {
            return Ok(Some(index));
        }
    }
    Ok(None)
}
