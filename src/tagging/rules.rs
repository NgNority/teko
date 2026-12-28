//! Changes to the tags themselves: names, categories, aliases, merges and
//! implied tags. Each is written as steps that [`super::change::History`] can
//! take back.

use std::collections::HashSet;

use crate::library::{
    Category, DeletedImplication, DeletedRecord, Edit, Error, MergeRecord, MergedImplication,
    MergedTagging, PictureId, Records, Result, Tag, TagId, Tagging,
};

use super::change::{Named, Step};
use super::{merged, typed};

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
    /// Puts back the deleted tag of this name, with what it had. Taggers may
    /// give it again.
    Restore(String),
    /// Makes `tag` one with the tag named `into`: its pictures, aliases and
    /// implications go there, and its name becomes an alias of it.
    Merge {
        tag: TagId,
        into: String,
    },
    /// [`Self::Merge`], of several tags at once, by their names.
    MergeAll {
        tags: Vec<String>,
        into: String,
    },
    /// Takes back the merge of the tag that had this name: see
    /// [`super::merged`].
    RemoveMerge(String),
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
        TagChange::Restore(name) => (restore(edit, name, steps)?, None),
        TagChange::Merge { tag, into } => {
            let (label, into) = merge_all(edit, &[*tag], into, steps)?;
            (label, Some(into))
        }
        TagChange::MergeAll { tags, into } => {
            let mut numbers = Vec::with_capacity(tags.len());
            for name in tags {
                let Some(tag) = edit.tag_named(name)? else {
                    return refused(format!("There is no tag called {name}."));
                };
                // Two names can be one tag.
                if !numbers.contains(&tag.id) {
                    numbers.push(tag.id);
                }
            }
            let (label, into) = merge_all(edit, &numbers, into, steps)?;
            (label, Some(into))
        }
        TagChange::RemoveMerge(name) => (remove_merge(edit, name, steps)?, None),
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
            if edit.alias_target(&name)? != Some(*tag) {
                forget(edit, &name, steps)?;
            }
            write_alias(edit, &name, Some(*tag), steps)?;
            (format!("{name} now means {}", this.name), Some(*tag))
        }
        TagChange::RemoveAlias { tag, name } => {
            write_alias(edit, name, None, steps)?;
            forget(edit, name, steps)?;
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
            Some(_) => {
                write_alias(edit, &name, None, steps)?;
                forget(edit, &name, steps)?;
            }
            None => {}
        }
    }
    write_name(edit, tag, Some((&name, category)), steps)?;
    if name != old.name && keep_alias {
        forget(edit, &old.name, steps)?;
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
    let taggings = edit.taggings_with(tag)?;
    let aliases = edit.aliases_of(tag)?;
    let rules = edit.implications_of(tag)?;

    // What it was, to put it back by.
    let mut implications = Vec::with_capacity(rules.len());
    for rule in &rules {
        let implies = rule.tag == tag;
        let other = existing(edit, if implies { rule.implies } else { rule.tag })?;
        implications.push(DeletedImplication {
            other: Some(other.id),
            name: other.name,
            implies,
        });
    }
    let record = DeletedRecord {
        tag: Some(tag),
        name: old.name.clone(),
        category: old.category,
        aliases: aliases.clone(),
        implications,
        taggings,
    };
    let id = edit.add_deleted_record(&record)?;

    let mut had = 0;
    for (picture, tagging) in &record.taggings {
        had += usize::from(!tagging.removed);
        write_tagging(edit, *picture, tag, Some(tagging.clone()), None, steps)?;
    }
    for name in &aliases {
        write_alias(edit, name, None, steps)?;
    }
    for rule in rules {
        write_implication(edit, rule.tag, rule.implies, false, steps)?;
    }
    write_name(edit, tag, None, steps)?;
    // Or the next tagging would make it again.
    for name in aliases.iter().chain([&old.name]) {
        write_deleted(edit, name, true, steps)?;
    }
    steps.push(Step::Record {
        id,
        before: None,
        after: Some(Box::new(record)),
    });
    Ok(format!("Deleted {} from {}", old.name, pictures(had)))
}

/// Puts back every tag deleted under this name, as one. If a tag is called that
/// now, it gets what they had. Aliases and names that something else has taken
/// stay with it.
fn restore(edit: &Edit, name: &str, steps: &mut Vec<Step>) -> Result<String> {
    let mut records = Vec::new();
    for id in edit.deleted_records_named(name)? {
        records.extend(edit.deleted_record(id)?.map(|record| (id, record)));
    }
    let Some((_, latest)) = records.last() else {
        if !edit.is_deleted_name(name)? {
            return refused(format!("{name} is not among the deleted tags."));
        }
        // Deleted by a version of the app that kept the name alone.
        write_deleted(edit, name, false, steps)?;
        return Ok(format!("Taggers can give {name} again"));
    };

    let tag = match edit.tag_exactly(name)? {
        Some(tag) => {
            write_deleted(edit, name, false, steps)?;
            tag.id
        }
        None => {
            if let Some(other) = edit.alias_target(name)? {
                let other = existing(edit, other)?.name;
                return refused(format!(
                    "{name} is now an alias of {other}. Remove that alias to restore it."
                ));
            }
            make_again(edit, latest.tag, name, latest.category, steps)?
        }
    };

    let mut had = HashSet::new();
    let mut taken = Vec::new();
    let mut dropped = false;
    for (id, record) in &records {
        for (picture, theirs) in &record.taggings {
            let ours = edit.tagging(*picture, tag)?;
            let both = combined(theirs.clone(), ours.clone());
            if !both.removed {
                had.insert(*picture);
            }
            write_tagging(edit, *picture, tag, ours, Some(both), steps)?;
        }
        for alias in &record.aliases {
            let free = edit.tag_exactly(alias)?.is_none()
                && edit.alias_target(alias)?.is_none_or(|other| other == tag);
            if free {
                write_alias(edit, alias, Some(tag), steps)?;
            } else if !taken.contains(alias) {
                taken.push(alias.clone());
            }
        }
        for implication in &record.implications {
            dropped |= !imply_again(edit, tag, name, implication, steps)?;
        }
        steps.push(Step::Record {
            id: *id,
            before: Some(Box::new(record.clone())),
            after: None,
        });
        edit.put_deleted_record(*id, None)?;
    }

    let mut label = format!("Restored {name} to {}", pictures(had.len()));
    if !taken.is_empty() {
        let taken = taken.join(", ");
        label.push_str(&format!(". In use elsewhere, so left there: {taken}"));
    }
    if dropped {
        label.push_str(". An implication that would have made a loop was left out");
    }
    Ok(label)
}

/// Makes a tag called `name`, which nothing is, with the number it had if it
/// can.
fn make_again(
    edit: &Edit,
    had: Option<TagId>,
    name: &str,
    category: Category,
    steps: &mut Vec<Step>,
) -> Result<TagId> {
    if let Some(id) = had
        && edit.tag(id)?.is_none()
    {
        write_name(edit, id, Some((name, category)), steps)?;
        return Ok(id);
    }
    write_deleted(edit, name, false, steps)?;
    let id = edit.tag_for(name, category)?;
    steps.push(Step::Named {
        tag: id,
        before: None,
        after: Some(Named {
            name: name.to_owned(),
            category,
        }),
    });
    Ok(id)
}

/// Puts back one implication of the restored `tag`. If the other end is itself
/// deleted, its record takes it over, so that it comes back with that one.
/// Returns false if it would have made a loop.
fn imply_again(
    edit: &Edit,
    tag: TagId,
    name: &str,
    implication: &DeletedImplication,
    steps: &mut Vec<Step>,
) -> Result<bool> {
    let numbered = match implication.other {
        Some(id) => edit.tag(id)?,
        None => None,
    };
    let other = match numbered {
        Some(other) => Some(other),
        None => edit.tag_named(&implication.name)?,
    };
    if let Some(other) = other {
        if other.id == tag {
            return Ok(true);
        }
        let (from, to) = if implication.implies {
            (tag, other.id)
        } else {
            (other.id, tag)
        };
        return match write_implication(edit, from, to, true, steps) {
            Ok(()) => Ok(true),
            Err(Error::Refused(_)) => Ok(false),
            Err(error) => Err(error),
        };
    }
    let Some(id) = edit.deleted_record_of(implication.other, &implication.name)? else {
        return Ok(true);
    };
    let Some(before) = edit.deleted_record(id)? else {
        return Ok(true);
    };
    let back = DeletedImplication {
        other: Some(tag),
        name: name.to_owned(),
        implies: !implication.implies,
    };
    if !before.implications.contains(&back) {
        let mut after = before.clone();
        after
            .implications
            .retain(|had| (&had.name, had.implies) != (&back.name, back.implies));
        after.implications.push(back);
        edit.put_deleted_record(id, Some(&after))?;
        steps.push(Step::Record {
            id,
            before: Some(Box::new(before)),
            after: Some(Box::new(after)),
        });
    }
    Ok(true)
}

/// Makes each of `tags` one with the tag named `into`. Returns what was done,
/// and the tag that is left.
fn merge_all(
    edit: &Edit,
    tags: &[TagId],
    into: &str,
    steps: &mut Vec<Step>,
) -> Result<(String, TagId)> {
    let name = wanted(into)?.name;
    let into = edit.tag_named(&name)?;
    let mut names = Vec::with_capacity(tags.len());
    for &tag in tags {
        names.push(existing(edit, tag)?.name);
    }
    let Some(into) = into else {
        return refused(format!(
            "There is no tag called {name}. To give {} that name, rename it.",
            names.join(", ")
        ));
    };
    if tags.contains(&into.id) {
        return refused(format!("{name} is {} itself.", into.name));
    }

    write_deleted(edit, &into.name, false, steps)?;
    let mut had = HashSet::new();
    let mut dropped = false;
    for &tag in tags {
        dropped |= merge(edit, tag, &into, &mut had, steps)?;
    }
    let mut label = format!(
        "Merged {} into {} ({})",
        names.join(", "),
        into.name,
        pictures(had.len())
    );
    if dropped {
        label.push_str(". An implication that would have made a loop was left out");
    }
    Ok((label, into.id))
}

/// Makes `tag` one with `into`, and records what it was. The pictures it was on
/// are added to `had`. Returns whether an implication was left out.
fn merge(
    edit: &Edit,
    tag: TagId,
    into: &Tag,
    had: &mut HashSet<PictureId>,
    steps: &mut Vec<Step>,
) -> Result<bool> {
    let old = existing(edit, tag)?;
    let theirs = edit.taggings_with(tag)?;
    let mut taggings = Vec::with_capacity(theirs.len());
    for (picture, theirs) in theirs {
        if !theirs.removed {
            had.insert(picture);
        }
        let ours = edit.tagging(picture, into.id)?;
        let both = combined(theirs.clone(), ours.clone());
        write_tagging(edit, picture, into.id, ours.clone(), Some(both), steps)?;
        write_tagging(edit, picture, tag, Some(theirs.clone()), None, steps)?;
        let record = MergedTagging {
            had: theirs,
            kept: ours,
        };
        taggings.push((picture, record));
    }

    let rules = edit.implications_of(tag)?;
    let mut implications = Vec::with_capacity(rules.len());
    for rule in &rules {
        let implies = rule.tag == tag;
        let other = existing(edit, if implies { rule.implies } else { rule.tag })?;
        implications.push(MergedImplication {
            rule: DeletedImplication {
                other: Some(other.id),
                name: other.name,
                implies,
            },
            moved: false,
        });
        write_implication(edit, rule.tag, rule.implies, false, steps)?;
    }
    let mut dropped = false;
    for (rule, record) in rules.into_iter().zip(&mut implications) {
        let of = |id| if id == tag { into.id } else { id };
        let (from, to) = (of(rule.tag), of(rule.implies));
        if from == to {
            continue;
        }
        let new = !has_implication(edit, from, to)?;
        match write_implication(edit, from, to, true, steps) {
            Ok(()) => record.moved = new,
            // It would close a loop with one the other tag has.
            Err(Error::Refused(_)) => dropped = true,
            Err(error) => return Err(error),
        }
    }

    let mut aliases = Vec::new();
    for alias in edit.aliases_of(tag)? {
        // An alias that a tag's name hides means nothing, and goes.
        let to = edit.tag_exactly(&alias)?.is_none().then_some(into.id);
        if to.is_some() {
            aliases.push(alias.clone());
        }
        write_alias(edit, &alias, to, steps)?;
    }
    write_name(edit, tag, None, steps)?;
    forget(edit, &old.name, steps)?;
    write_alias(edit, &old.name, Some(into.id), steps)?;

    let record = MergeRecord {
        tag,
        into: into.id,
        name: old.name,
        category: old.category,
        aliases,
        implications,
        taggings,
    };
    let id = edit.add_merge_record(&record)?;
    steps.push(Step::Merged {
        id,
        before: None,
        after: Some(Box::new(record)),
    });
    Ok(dropped)
}

/// Gives the merged name its own tag again. See [`merged::plan`].
fn remove_merge(edit: &Edit, name: &str, steps: &mut Vec<Step>) -> Result<String> {
    let removal = merged::plan(edit, name)?;
    let kept = removal.kept;
    write_alias(edit, name, None, steps)?;
    let had = removal.record.as_ref().map(|record| record.tag);
    let tag = make_again(edit, had, name, removal.category, steps)?;
    for alias in &removal.aliases {
        write_alias(edit, alias, Some(tag), steps)?;
    }

    let mut dropped = false;
    if let Some(record) = &removal.record {
        // First what the kept tag got from the merge, which could otherwise
        // make a loop with what goes back.
        for MergedImplication { rule, moved } in &record.implications {
            let numbered = match rule.other {
                Some(id) => edit.tag(id)?,
                None => None,
            };
            let other = match numbered {
                Some(other) => Some(other),
                None => edit.tag_named(&rule.name)?,
            };
            if let Some(other) = other.filter(|_| *moved) {
                let (from, to) = if rule.implies {
                    (kept.id, other.id)
                } else {
                    (other.id, kept.id)
                };
                write_implication(edit, from, to, false, steps)?;
            }
        }
        for MergedImplication { rule, .. } in &record.implications {
            dropped |= !imply_again(edit, tag, name, rule, steps)?;
        }
    }

    let mut back = 0;
    for (picture, parted) in removal.pictures {
        back += usize::from(parted.old.as_ref().is_some_and(|old| !old.removed));
        write_tagging(edit, picture, tag, None, parted.old, steps)?;
        write_tagging(edit, picture, kept.id, parted.current, parted.kept, steps)?;
    }
    for later in removal.later {
        write_record(edit, later.id, later.before, Some(later.after), steps)?;
    }
    forget(edit, name, steps)?;

    let mut label = match removal.record {
        Some(_) => format!("Removed the merge of {name} into {}", kept.name),
        None => format!("Made {name} its own tag again"),
    };
    label.push_str(&format!(" ({})", pictures(back)));
    if dropped {
        label.push_str(". An implication that would have made a loop was left out");
    }
    Ok(label)
}

/// Drops what is recorded of `name` as a merged name, as when it is made or
/// stops being an alias some other way.
fn forget(edit: &Edit, name: &str, steps: &mut Vec<Step>) -> Result<()> {
    for id in edit.merge_records_named(name)? {
        if let Some(before) = edit.merge_record(id)? {
            write_record(edit, id, before, None, steps)?;
        }
    }
    for id in edit.merge_records_with_alias(name)? {
        if let Some(before) = edit.merge_record(id)? {
            let mut after = before.clone();
            after.aliases.retain(|alias| alias != name);
            write_record(edit, id, before, Some(after), steps)?;
        }
    }
    if edit.is_merged_before(name)? {
        edit.set_merged_before(name, false)?;
        steps.push(Step::MergedBefore {
            name: name.to_owned(),
            before: true,
            after: false,
        });
    }
    Ok(())
}

fn write_record(
    edit: &Edit,
    id: i64,
    before: MergeRecord,
    after: Option<MergeRecord>,
    steps: &mut Vec<Step>,
) -> Result<()> {
    edit.put_merge_record(id, after.as_ref())?;
    steps.push(Step::Merged {
        id,
        before: Some(Box::new(before)),
        after: after.map(Box::new),
    });
    Ok(())
}

fn has_implication(records: &impl Records, tag: TagId, implies: TagId) -> Result<bool> {
    let rules = records.implications_of(tag)?;
    Ok(rules
        .iter()
        .any(|rule| rule.tag == tag && rule.implies == implies))
}

/// What a picture records once two of its tags are one. A removal by hand
/// weighs as much as a tag put on by hand. Of two that weigh the same, the one
/// that is on wins, then the surer one.
pub(super) fn combined(theirs: Tagging, ours: Option<Tagging>) -> Tagging {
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
    let before = has_implication(edit, tag, implies)?;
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
