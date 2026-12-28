//! Changes to the tags themselves: names, categories, aliases, merges and
//! implied tags. Each is written as steps that [`super::change::History`] can
//! take back.

use crate::library::{Category, Edit, Error, PictureId, Records, Result, Tag, TagId, Tagging};

use super::change::{Named, Step};
use super::typed;

/// One change to the tags.
#[derive(Clone, Debug, PartialEq)]
pub enum TagChange {
    /// With `keep_alias`, the old name goes on finding the tag.
    Rename {
        tag: TagId,
        to: String,
        keep_alias: bool,
    },
    SetCategory {
        tag: TagId,
        category: Category,
    },
    /// Takes the tag off every picture, with its aliases and implications.
    Delete(TagId),
    /// Makes `tag` one with the tag named `into`: its pictures, aliases and
    /// implications go there, and its name becomes an alias of it.
    Merge {
        tag: TagId,
        into: String,
    },
    AddAlias {
        tag: TagId,
        name: String,
    },
    RemoveAlias {
        tag: TagId,
        name: String,
    },
    /// Pictures with `tag` also count as having the tag named `implies`, which
    /// is made if there is none.
    Imply {
        tag: TagId,
        implies: String,
    },
    Unimply {
        tag: TagId,
        implies: TagId,
    },
}

pub(super) struct Done {
    /// Says what was done.
    pub label: String,
    pub steps: Vec<Step>,
    /// The tag to show afterwards.
    pub show: Option<TagId>,
}

/// Which tag, by its number or a name it is found by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Look {
    Named(String),
    Numbered(TagId),
}

/// All there is to know about one tag.
#[derive(Clone, Debug, PartialEq)]
pub struct Details {
    pub tag: Tag,
    /// How many pictures were given it. Those that only imply it are not
    /// counted.
    pub given: usize,
    pub aliases: Vec<String>,
    pub implies: Vec<Tag>,
    pub implied_by: Vec<Tag>,
}

pub fn details(records: &impl Records, look: &Look) -> Result<Option<Details>> {
    let tag = match look {
        Look::Named(name) => records.tag_named(name)?,
        Look::Numbered(id) => records.tag(*id)?,
    };
    let Some(tag) = tag else {
        return Ok(None);
    };
    let (mut implies, mut implied_by) = (Vec::new(), Vec::new());
    for rule in records.implications_of(tag.id)? {
        let (list, other) = if rule.tag == tag.id {
            (&mut implies, rule.implies)
        } else {
            (&mut implied_by, rule.tag)
        };
        list.extend(records.tag(other)?);
    }
    implies.sort_by(|a: &Tag, b: &Tag| a.name.cmp(&b.name));
    implied_by.sort_by(|a: &Tag, b: &Tag| a.name.cmp(&b.name));
    Ok(Some(Details {
        given: records.tag_count(tag.id)?,
        aliases: records.aliases_of(tag.id)?,
        implies,
        implied_by,
        tag,
    }))
}

pub(super) fn make(edit: &Edit, change: &TagChange) -> Result<Done> {
    let mut steps = Vec::new();
    let steps = &mut steps;
    let (label, show) = match change {
        TagChange::Rename {
            tag,
            to,
            keep_alias,
        } => {
            let label = rename(edit, *tag, to, *keep_alias, steps)?;
            (label, Some(*tag))
        }
        TagChange::SetCategory { tag, category } => {
            let old = existing(edit, *tag)?;
            write_name(edit, *tag, Some((&old.name, *category)), steps)?;
            let label = format!("Made {} a {} tag", old.name, category.word());
            (label, Some(*tag))
        }
        TagChange::Delete(tag) => (delete(edit, *tag, steps)?, None),
        TagChange::Merge { tag, into } => {
            let (label, into) = merge(edit, *tag, into, steps)?;
            (label, Some(into))
        }
        TagChange::AddAlias { tag, name } => {
            let this = existing(edit, *tag)?;
            let name = wanted(name)?.name;
            if let Some(other) = edit.tag_exactly(&name)? {
                return refused(if other.id == *tag {
                    format!("{name} is already its name.")
                } else {
                    format!(
                        "{name} is a tag. To make it another name for {}, merge it into {0}.",
                        this.name
                    )
                });
            }
            write_alias(edit, &name, Some(*tag), steps)?;
            (format!("{name} now means {}", this.name), Some(*tag))
        }
        TagChange::RemoveAlias { tag, name } => {
            write_alias(edit, name, None, steps)?;
            (format!("Removed the alias {name}"), Some(*tag))
        }
        TagChange::Imply { tag, implies } => (imply(edit, *tag, implies, steps)?, Some(*tag)),
        TagChange::Unimply { tag, implies } => {
            let this = existing(edit, *tag)?;
            let other = existing(edit, *implies)?;
            write_implication(edit, *tag, *implies, false, steps)?;
            let label = format!("{} no longer implies {}", this.name, other.name);
            (label, Some(*tag))
        }
    };
    let label = if steps.is_empty() {
        "Nothing to change".to_owned()
    } else {
        label
    };
    Ok(Done {
        label,
        steps: std::mem::take(steps),
        show,
    })
}

fn rename(
    edit: &Edit,
    tag: TagId,
    to: &str,
    keep_alias: bool,
    steps: &mut Vec<Step>,
) -> Result<String> {
    let old = existing(edit, tag)?;
    let new = wanted(to)?;
    let category = new.category.unwrap_or(old.category);
    let name = new.name;
    if name != old.name {
        if edit.tag_exactly(&name)?.is_some() {
            return refused(format!(
                "{name} is already a tag. Use Merge to make the two one."
            ));
        }
        match edit.alias_target(&name)? {
            Some(other) if other != tag => {
                let other = existing(edit, other)?.name;
                return refused(format!("{name} is an alias of {other}."));
            }
            // It becomes the name, so it stops being an alias.
            Some(_) => write_alias(edit, &name, None, steps)?,
            None => {}
        }
    }
    write_name(edit, tag, Some((&name, category)), steps)?;
    if name != old.name && keep_alias {
        write_alias(edit, &old.name, Some(tag), steps)?;
    }
    Ok(if name == old.name {
        format!("Made {name} a {} tag", category.word())
    } else {
        format!("Renamed {} to {name}", old.name)
    })
}

fn delete(edit: &Edit, tag: TagId, steps: &mut Vec<Step>) -> Result<String> {
    let old = existing(edit, tag)?;
    let mut had = 0;
    for (picture, tagging) in edit.taggings_with(tag)? {
        had += usize::from(!tagging.removed);
        write_tagging(edit, picture, tag, Some(tagging), None, steps)?;
    }
    let aliases = edit.aliases_of(tag)?;
    for name in &aliases {
        write_alias(edit, name, None, steps)?;
    }
    for rule in edit.implications_of(tag)? {
        write_implication(edit, rule.tag, rule.implies, false, steps)?;
    }
    write_name(edit, tag, None, steps)?;
    // Or the next tagging would make it again.
    for name in aliases.iter().chain([&old.name]) {
        write_deleted(edit, name, true, steps)?;
    }
    Ok(format!("Deleted {} from {}", old.name, pictures(had)))
}

/// Returns what was done, and the tag that is left.
fn merge(edit: &Edit, tag: TagId, into: &str, steps: &mut Vec<Step>) -> Result<(String, TagId)> {
    let old = existing(edit, tag)?;
    let name = wanted(into)?.name;
    let Some(into) = edit.tag_named(&name)? else {
        return refused(format!(
            "There is no tag called {name}. To give {} that name, rename it.",
            old.name
        ));
    };
    if into.id == tag {
        return refused(format!("{name} is {} itself.", old.name));
    }

    write_deleted(edit, &into.name, false, steps)?;
    let mut had = 0;
    for (picture, theirs) in edit.taggings_with(tag)? {
        had += usize::from(!theirs.removed);
        let ours = edit.tagging(picture, into.id)?;
        let both = combined(theirs.clone(), ours.clone());
        write_tagging(edit, picture, into.id, ours, Some(both), steps)?;
        write_tagging(edit, picture, tag, Some(theirs), None, steps)?;
    }

    let rules = edit.implications_of(tag)?;
    for rule in &rules {
        write_implication(edit, rule.tag, rule.implies, false, steps)?;
    }
    let mut dropped = 0;
    for rule in rules {
        let of = |id| if id == tag { into.id } else { id };
        let (from, to) = (of(rule.tag), of(rule.implies));
        if from == to {
            continue;
        }
        match write_implication(edit, from, to, true, steps) {
            Ok(()) => {}
            // It would close a loop with one the other tag has.
            Err(Error::Refused(_)) => dropped += 1,
            Err(error) => return Err(error),
        }
    }

    for alias in edit.aliases_of(tag)? {
        // An alias that a tag's name hides means nothing, and goes.
        let to = edit.tag_exactly(&alias)?.is_none().then_some(into.id);
        write_alias(edit, &alias, to, steps)?;
    }
    write_name(edit, tag, None, steps)?;
    write_alias(edit, &old.name, Some(into.id), steps)?;

    let mut label = format!("Merged {} into {} ({})", old.name, into.name, pictures(had));
    if dropped > 0 {
        label.push_str(". An implication that would have made a loop was left out");
    }
    Ok((label, into.id))
}

/// What a picture records once two of its tags are one. A removal by hand
/// weighs as much as a tag put on by hand. Of two that weigh the same, the one
/// that is on wins, then the surer one.
fn combined(theirs: Tagging, ours: Option<Tagging>) -> Tagging {
    let Some(ours) = ours else {
        return theirs;
    };
    let weight = |tagging: &Tagging| {
        let rank = if tagging.removed {
            2
        } else {
            tagging.source.rank()
        };
        (rank, !tagging.removed)
    };
    let theirs_wins = weight(&theirs) > weight(&ours)
        || (weight(&theirs) == weight(&ours) && theirs.confidence > ours.confidence);
    if theirs_wins { theirs } else { ours }
}

fn imply(edit: &Edit, tag: TagId, implies: &str, steps: &mut Vec<Step>) -> Result<String> {
    let this = existing(edit, tag)?;
    let wanted = wanted(implies)?;
    write_deleted(edit, &wanted.name, false, steps)?;
    let other = match edit.tag_named(&wanted.name)? {
        Some(other) => other,
        None => {
            let category = wanted.category.unwrap_or(Category::General);
            let id = edit.tag_for(&wanted.name, category)?;
            steps.push(Step::Named {
                tag: id,
                before: None,
                after: Some(Named {
                    name: wanted.name.clone(),
                    category,
                }),
            });
            existing(edit, id)?
        }
    };
    if other.id == tag {
        return refused("A tag cannot imply itself.");
    }
    write_implication(edit, tag, other.id, true, steps)?;
    Ok(format!("{} now implies {}", this.name, other.name))
}

fn existing(edit: &Edit, tag: TagId) -> Result<Tag> {
    match edit.tag(tag)? {
        Some(tag) => Ok(tag),
        None => refused("That tag is gone."),
    }
}

fn wanted(typed: &str) -> Result<typed::Wanted> {
    typed::one(typed).map_err(Error::Refused)
}

/// Each of these writes one thing, if it differs, and remembers the step. A
/// name given to a tag or an alias stops being one that taggers leave out.
fn write_name(
    edit: &Edit,
    tag: TagId,
    after: Option<(&str, Category)>,
    steps: &mut Vec<Step>,
) -> Result<()> {
    let before = edit.tag(tag)?.map(|tag| Named {
        name: tag.name,
        category: tag.category,
    });
    let after = after.map(|(name, category)| Named {
        name: name.to_owned(),
        category,
    });
    if before != after {
        if let Some(after) = &after
            && before
                .as_ref()
                .is_none_or(|before| before.name != after.name)
        {
            write_deleted(edit, &after.name, false, steps)?;
        }
        let to = after.as_ref().map(|to| (to.name.as_str(), to.category));
        edit.write_tag(tag, to)?;
        steps.push(Step::Named { tag, before, after });
    }
    Ok(())
}

fn write_alias(edit: &Edit, name: &str, after: Option<TagId>, steps: &mut Vec<Step>) -> Result<()> {
    let before = edit.alias_target(name)?;
    if before != after {
        if after.is_some() {
            write_deleted(edit, name, false, steps)?;
        }
        match after {
            Some(tag) => edit.add_alias(name, tag)?,
            None => edit.remove_alias(name)?,
        }
        steps.push(Step::Alias {
            name: name.to_owned(),
            before,
            after,
        });
    }
    Ok(())
}

pub(super) fn write_deleted(
    edit: &Edit,
    name: &str,
    after: bool,
    steps: &mut Vec<Step>,
) -> Result<()> {
    let before = edit.is_deleted_name(name)?;
    if before != after {
        edit.set_deleted(name, after)?;
        steps.push(Step::Deleted {
            name: name.to_owned(),
            before,
            after,
        });
    }
    Ok(())
}

fn write_implication(
    edit: &Edit,
    tag: TagId,
    implies: TagId,
    after: bool,
    steps: &mut Vec<Step>,
) -> Result<()> {
    let before = edit
        .implications_of(tag)?
        .iter()
        .any(|rule| rule.tag == tag && rule.implies == implies);
    if before != after {
        if after {
            edit.add_implication(tag, implies)?;
        } else {
            edit.remove_implication(tag, implies)?;
        }
        steps.push(Step::Implication {
            tag,
            implies,
            before,
            after,
        });
    }
    Ok(())
}

fn write_tagging(
    edit: &Edit,
    picture: PictureId,
    tag: TagId,
    before: Option<Tagging>,
    after: Option<Tagging>,
    steps: &mut Vec<Step>,
) -> Result<()> {
    if before != after {
        edit.restore_tag(picture, tag, after.as_ref())?;
        steps.push(Step::Tag {
            picture,
            tag,
            before,
            after,
        });
    }
    Ok(())
}

fn pictures(count: usize) -> String {
    match count {
        1 => "1 picture".to_owned(),
        count => format!("{count} pictures"),
    }
}

fn refused<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Refused(why.into()))
}
