//! Working out what taking a merge back would do, to say so before it is done
//! and then to do it. See [`super::rules`].
//!
//! What a hand or an import has said of a picture is taken from the record of
//! the merge and from what was changed since. What a tagger has said is taken
//! from its scores, where it has them.

use std::collections::{HashMap, HashSet};

use crate::library::{
    Category, Error, MergeRecord, NameScores, PictureId, Records, Result, Score, Source, Tag,
    Tagging, UNSURE_MARGIN,
};

use super::rules::combined;

/// Scores are kept in this many steps.
const STEPS: f32 = 255.0;

/// What taking back a merge would do.
pub(super) struct Removal {
    /// The tag that the name leads to now.
    pub kept: Tag,
    /// What the merge recorded. `None` for one from before merges were
    /// recorded.
    pub record: Option<MergeRecord>,
    /// The category the name comes back in.
    pub category: Category,
    /// The other names that go back to it.
    pub aliases: Vec<String>,
    pub pictures: Vec<(PictureId, Parted)>,
    /// Records of later merges that built on this one.
    pub later: Vec<Later>,
}

/// A later merge's record, as it is and as it is to be.
pub(super) struct Later {
    pub id: i64,
    /// It took the tag that this one had been merged into along into another,
    /// rather than merging one more into it.
    moved: bool,
    pub before: MergeRecord,
    pub after: MergeRecord,
}

/// What one picture is to record once the two tags are apart.
#[derive(Debug, PartialEq)]
pub(super) struct Parted {
    /// Of the tag that comes back.
    pub old: Option<Tagging>,
    /// Of the kept tag, now and afterwards.
    pub current: Option<Tagging>,
    pub kept: Option<Tagging>,
}

/// What the list says of a merge before it is taken back.
#[derive(Debug, PartialEq)]
pub struct Preview {
    pub name: String,
    pub into: String,
    /// The merge was recorded, so it can be taken back exactly.
    pub recorded: bool,
    /// How many pictures had the name when it was merged.
    pub had: usize,
    /// How many would have it again.
    pub pictures: usize,
}

pub(super) fn preview(records: &impl Records, name: &str) -> Result<Preview> {
    let removal = plan(records, name)?;
    let had = removal.record.as_ref().map_or(0, |record| {
        let taggings = record.taggings.iter();
        taggings.filter(|(_, on)| !on.had.removed).count()
    });
    let pictures = removal.pictures.iter();
    let pictures = pictures
        .filter(|(_, parted)| parted.old.as_ref().is_some_and(|old| !old.removed))
        .count();
    Ok(Preview {
        name: name.to_owned(),
        into: removal.kept.name,
        recorded: removal.record.is_some(),
        had,
        pictures,
    })
}

pub(super) fn plan(records: &impl Records, name: &str) -> Result<Removal> {
    let gone = || Error::Refused(format!("{name} is not a merged name any more."));
    let target = records.alias_target(name)?.ok_or_else(gone)?;
    let kept = records.tag(target)?.ok_or_else(gone)?;
    if records.tag_exactly(name)?.is_some() {
        return Err(gone());
    }
    let latest = records.merge_records_named(name)?.pop();
    let record = match latest {
        Some(id) => records.merge_record(id)?,
        None => None,
    };
    if record.is_none() && !records.is_merged_before(name)? {
        return Err(gone());
    }

    let mut aliases = Vec::new();
    for alias in record.iter().flat_map(|record| &record.aliases) {
        let free = records.tag_exactly(alias)?.is_none()
            && records
                .alias_target(alias)?
                .is_none_or(|other| other == kept.id);
        if free && alias != name {
            aliases.push(alias.clone());
        }
    }
    let old_names: HashSet<String> = aliases.iter().cloned().chain([name.to_owned()]).collect();
    let mut kept_names: HashSet<String> = records.aliases_of(kept.id)?.into_iter().collect();
    kept_names.insert(kept.name.clone());
    kept_names.retain(|name| !old_names.contains(name));

    let had: HashMap<PictureId, _> = record
        .iter()
        .flat_map(|record| record.taggings.iter().cloned())
        .collect();
    let also = had.keys().copied().collect();
    let scored = records.scored_as(&old_names, &kept_names, &also)?;
    let now: HashMap<PictureId, Tagging> = records.taggings_with(kept.id)?.into_iter().collect();

    // Merges made after this one that built on it: those of more tags into the
    // same one, and those that took that one along into another.
    let mut later = Vec::new();
    if let (Some(mine), Some(record)) = (latest, &record) {
        let mut holder = record.into;
        for (id, merged, into) in records.merges_after(mine)? {
            if (merged == holder || into == holder)
                && let Some(record) = records.merge_record(id)?
            {
                later.push(Later {
                    id,
                    moved: merged == holder,
                    before: record.clone(),
                    after: record,
                });
            }
            if merged == holder {
                holder = into;
            }
        }
    }

    let mut all: Vec<PictureId> = had.keys().chain(scored.pictures.keys()).copied().collect();
    all.sort_unstable_by_key(|picture| picture.0);
    all.dedup();
    let mut pictures = Vec::with_capacity(all.len());
    let mut dropped = HashSet::new();
    for picture in all {
        let had = had.get(&picture);
        let current = now.get(&picture);
        // What the merge left, and what was there without it.
        let mut was = had.map(|on| combined(on.had.clone(), on.kept.clone()));
        let mut back = had.and_then(|on| on.kept.clone());
        // Later merges built on that, so it is taken out of their records too.
        for (place, merge) in later.iter_mut().enumerate() {
            let Some(before) = was.clone() else {
                break;
            };
            let taggings = &mut merge.after.taggings;
            let found = taggings.binary_search_by_key(&picture.0, |(picture, _)| picture.0);
            let Ok(at) = found else {
                // It was gone before the tag was taken along.
                if merge.moved {
                    was = None;
                }
                continue;
            };
            let on = &mut taggings[at].1;
            let held = if merge.moved {
                Some(&on.had)
            } else {
                on.kept.as_ref()
            };
            // Changed by hand in between, so it is no longer ours to take out.
            if held != Some(&before) {
                was = None;
                break;
            }
            if merge.moved {
                match &back {
                    Some(back) => on.had = back.clone(),
                    None => {
                        dropped.insert((place, picture));
                    }
                }
                was = Some(combined(before, on.kept.clone()));
                back = match back {
                    Some(back) => Some(combined(back, on.kept.clone())),
                    None => on.kept.clone(),
                };
            } else {
                on.kept = back.clone();
                was = Some(combined(on.had.clone(), Some(before)));
                back = Some(combined(on.had.clone(), back));
            }
        }

        let scores = scored.pictures.get(&picture);
        let old = match had {
            Some(on) if manual(&on.had) => Some(on.had.clone()),
            _ => {
                let theirs = had.map(|on| &on.had);
                match scores {
                    Some(scores) => found(scores, &scores.old, theirs.or(current)).or_else(|| {
                        // Without a threshold to go by, what was so then.
                        let unsettled = scores.old.iter().any(|score| score.needed.is_none());
                        theirs.filter(|_| unsettled).cloned()
                    }),
                    None => theirs.cloned(),
                }
            }
        };
        // A picture that the merge did not touch, and on which the tag does
        // not come back, or was since taken off by hand.
        if had.is_none() && (old.is_none() || current.is_some_and(|on| on.removed)) {
            continue;
        }
        let kept_after = current.and_then(|current| {
            let unchanged = was.as_ref() == Some(current);
            if manual(current) && !unchanged {
                return Some(current.clone());
            }
            if let Some(back) = back.as_ref().filter(|back| manual(back)) {
                return Some(back.clone());
            }
            let kept_found = scores.and_then(|scores| found(scores, &scores.kept, Some(current)));
            if kept_found.is_some() {
                kept_found
            } else if unchanged {
                back.clone()
            } else if old.is_some() {
                // The tagger gave it for the name that now has its own tag.
                None
            } else {
                Some(current.clone())
            }
        });
        pictures.push((
            picture,
            Parted {
                old,
                current: current.cloned(),
                kept: kept_after,
            },
        ));
    }
    for (place, merge) in later.iter_mut().enumerate() {
        let taggings = &mut merge.after.taggings;
        taggings.retain(|(picture, _)| !dropped.contains(&(place, *picture)));
    }
    later.retain(|merge| merge.before != merge.after);

    let category = match &record {
        Some(record) => record.category,
        None => scored.category.unwrap_or(kept.category),
    };
    Ok(Removal {
        kept,
        record,
        category,
        aliases,
        pictures,
        later,
    })
}

/// Whether a hand or an import said it, rather than a tagger.
fn manual(tagging: &Tagging) -> bool {
    tagging.removed || !matches!(tagging.source, Source::Tagger(_))
}

/// The tag the tagger gives for the highest of these scores that passes. Where
/// no threshold was noted, a score passes if it is the one behind `known`, a
/// tag that the tagger did give.
fn found(by: &NameScores, scores: &[Score], known: Option<&Tagging>) -> Option<Tagging> {
    let known = known.filter(|on| !manual(on));
    let passes = |score: &&Score| match score.needed {
        Some(needed) => i32::from(score.score) >= needed,
        None => {
            known.is_some_and(|on| (on.confidence * STEPS).round() as i32 == i32::from(score.score))
        }
    };
    let best = scores
        .iter()
        .filter(passes)
        .max_by_key(|score| score.score)?;
    let unsure = match best.needed {
        Some(needed) => ((i32::from(best.score) - needed) as f32) / STEPS < UNSURE_MARGIN,
        None => known.is_some_and(|on| on.unsure),
    };
    Some(Tagging {
        source: Source::Tagger(by.tagger.clone()),
        confidence: f32::from(best.score) / STEPS,
        removed: false,
        unsure,
    })
}
