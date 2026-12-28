//! What merged tags were, so that a merge can be listed and taken back, and
//! what taggers said of a name that is now another tag's.
//!
//! A record is of the tag that went away. Which tag its name leads to now is
//! what the alias of that name says, so a record holds through later renames
//! and merges of the tag that was kept. The numbers of the two tags say which
//! later merges built on it.
//!
//! Merges made before there were records left only the alias, as renames and
//! aliases added by hand did. The names of those are noted when the library is
//! upgraded.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};

use super::automatic::unpack;
use super::{Category, DeletedImplication, Edit, PictureId, Result, Tag, TagId, Tagging, tag_name};

/// A tag as it was when it was merged into another.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeRecord {
    /// The number the tag had, to have it again.
    pub tag: TagId,
    /// The number of the tag it was merged into.
    pub into: TagId,
    pub name: String,
    pub category: Category,
    /// Its other names, which went to the tag that was kept.
    pub aliases: Vec<String>,
    pub implications: Vec<MergedImplication>,
    /// The pictures that recorded something about it.
    pub taggings: Vec<(PictureId, MergedTagging)>,
}

/// An implication that a merged tag was one end of.
#[derive(Clone, Debug, PartialEq)]
pub struct MergedImplication {
    pub rule: DeletedImplication,
    /// The kept tag got it from this one: it did not have it before.
    pub moved: bool,
}

/// What a picture recorded about a merged tag and, before the merge, about the
/// one that was kept.
#[derive(Clone, Debug, PartialEq)]
pub struct MergedTagging {
    pub had: Tagging,
    pub kept: Option<Tagging>,
}

/// A line of the list of merged tags.
#[derive(Clone, Debug, PartialEq)]
pub struct MergedName {
    pub name: String,
    /// The tag that the name now stands for.
    pub into: Tag,
    /// How many pictures were given that tag.
    pub given: usize,
    /// How many pictures the name was on. `None` if it was merged, or became an
    /// alias some other way, before that was recorded.
    pub was_on: Option<usize>,
}

/// What the last tagger to look at a picture scored for some names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NameScores {
    pub tagger: String,
    /// Its words for the name that was merged.
    pub old: Vec<Score>,
    /// Its words for the tag that was kept.
    pub kept: Vec<Score>,
}

/// One score, in the steps it is kept in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Score {
    pub score: u8,
    /// What it had to reach when tags were last chosen, if that was noted.
    pub needed: Option<i32>,
}

/// What [`super::Records::scored_as`] found.
#[derive(Default)]
pub struct Scored {
    pub pictures: HashMap<PictureId, NameScores>,
    /// What a tagger takes the merged name to be, if any knows it.
    pub category: Option<Category>,
}

const LIST: &str = "
    SELECT a.name, t.id, t.name, t.category, r.id,
        (SELECT count(*) FROM merge_taggings WHERE record_id = r.id AND NOT removed)
    FROM aliases AS a
    JOIN tags AS t ON t.id = a.tag_id
    LEFT JOIN merge_records AS r
        ON r.id = (SELECT max(id) FROM merge_records WHERE name = a.name)
    WHERE r.id IS NOT NULL
        OR EXISTS (SELECT 1 FROM merged_before AS b WHERE b.name = a.name)
    ORDER BY t.name, r.id, a.name";

/// Every merged name, by the tag it leads to: the tags given to the most
/// pictures first, and the names of each in the order they were merged.
pub(super) fn list(db: &Connection) -> Result<Vec<MergedName>> {
    let mut count =
        db.prepare_cached("SELECT count(*) FROM picture_tags WHERE tag_id = ?1 AND NOT removed")?;
    // Counted once for each tag, however many names lead to it.
    let mut given = HashMap::new();
    let mut statement = db.prepare_cached(LIST)?;
    let mut rows = statement.query([])?;
    let mut list = Vec::new();
    while let Some(row) = rows.next()? {
        let into = Tag {
            id: row.get(1)?,
            name: row.get(2)?,
            category: row.get(3)?,
        };
        let given = match given.get(&into.id) {
            Some(&given) => given,
            None => {
                let found = count.query_row([into.id], |row| row.get::<_, i64>(0))? as usize;
                given.insert(into.id, found);
                found
            }
        };
        let was_on = match row.get::<_, Option<i64>>(4)? {
            Some(_) => Some(row.get::<_, i64>(5)? as usize),
            None => None,
        };
        list.push(MergedName {
            name: row.get(0)?,
            into,
            given,
            was_on,
        });
    }
    // Keeps the names of a tag together and in their order.
    list.sort_by(|a, b| {
        b.given
            .cmp(&a.given)
            .then_with(|| a.into.name.cmp(&b.into.name))
    });
    Ok(list)
}

/// The record numbered `id`, if there is one.
pub(super) fn record(db: &Connection, id: i64) -> Result<Option<MergeRecord>> {
    let found = db
        .prepare_cached("SELECT tag_id, into_id, name, category FROM merge_records WHERE id = ?1")?
        .query_row([id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()?;
    let Some((tag, into, name, category)) = found else {
        return Ok(None);
    };
    let aliases = db
        .prepare_cached("SELECT name FROM merge_aliases WHERE record_id = ?1 ORDER BY name")?
        .query_map([id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let implications = db
        .prepare_cached(
            "SELECT other_id, other, implies, moved FROM merge_implications \
             WHERE record_id = ?1 ORDER BY other, implies",
        )?
        .query_map([id], |row| {
            Ok(MergedImplication {
                rule: DeletedImplication {
                    other: row.get(0)?,
                    name: row.get(1)?,
                    implies: row.get(2)?,
                },
                moved: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let taggings = db
        .prepare_cached(
            "SELECT picture_id, source, confidence, removed, unsure, \
                    kept_source, kept_confidence, kept_removed, kept_unsure \
             FROM merge_taggings WHERE record_id = ?1 ORDER BY picture_id",
        )?
        .query_map([id], |row| {
            let had = Tagging {
                source: row.get(1)?,
                confidence: row.get(2)?,
                removed: row.get(3)?,
                unsure: row.get(4)?,
            };
            let kept = match row.get(5)? {
                Some(source) => Some(Tagging {
                    source,
                    confidence: row.get(6)?,
                    removed: row.get(7)?,
                    unsure: row.get(8)?,
                }),
                None => None,
            };
            Ok((row.get(0)?, MergedTagging { had, kept }))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(MergeRecord {
        tag,
        into,
        name,
        category,
        aliases,
        implications,
        taggings,
    }))
}

/// What taggers scored for the names in `old` and, on the pictures that have
/// one of those or are in `also`, for the names in `kept`.
pub(super) fn scored_as(
    db: &Connection,
    old: &HashSet<String>,
    kept: &HashSet<String>,
    also: &HashSet<PictureId>,
) -> Result<Scored> {
    let mut scored = Scored::default();
    // For each word that matters: whether it is for the old name, and what its
    // score has to reach.
    let mut words: HashMap<i64, (bool, Option<i32>)> = HashMap::new();
    let mut statement = db.prepare("SELECT id, name, category, needed FROM tagger_words")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let Some(name) = tag_name(&row.get::<_, String>(1)?) else {
            continue;
        };
        let is_old = old.contains(&name);
        if is_old || kept.contains(&name) {
            words.insert(row.get(0)?, (is_old, row.get(3)?));
            if is_old {
                scored.category = Some(row.get(2)?);
            }
        }
    }
    // Without a word for the old name, only the pictures asked for matter.
    if also.is_empty() && !words.values().any(|&(is_old, _)| is_old) {
        return Ok(scored);
    }
    let mut statement = db.prepare(
        "SELECT s.picture_id, s.scores, t.name FROM tagger_scores AS s \
         JOIN autotags AS a ON a.picture_id = s.picture_id \
         JOIN taggers AS t ON t.id = a.tagger_id",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let picture: PictureId = row.get(0)?;
        let mut found = NameScores::default();
        for kept in unpack(&row.get::<_, Vec<u8>>(1)?)? {
            if let Some(&(is_old, needed)) = words.get(&kept.word) {
                let score = Score {
                    score: kept.score,
                    needed,
                };
                if is_old {
                    found.old.push(score);
                } else {
                    found.kept.push(score);
                }
            }
        }
        if !found.old.is_empty() || also.contains(&picture) {
            found.tagger = row.get(2)?;
            scored.pictures.insert(picture, found);
        }
    }
    Ok(scored)
}

impl Edit<'_> {
    /// Keeps a new record of a merged tag, and returns its number. Numbers are
    /// never used again, and rise, so a later merge has a higher one.
    pub fn add_merge_record(&self, record: &MergeRecord) -> Result<i64> {
        self.run(
            "INSERT INTO merge_records (tag_id, into_id, name, category) VALUES (?1, ?2, ?3, ?4)",
            params![record.tag, record.into, record.name, record.category],
        )?;
        let id = self.connection().last_insert_rowid();
        self.fill_merge_record(id, record)?;
        Ok(id)
    }

    /// Makes the record numbered `id` what `to` says, or drops it.
    pub fn put_merge_record(&self, id: i64, to: Option<&MergeRecord>) -> Result<()> {
        // What hangs off it goes with it.
        self.run("DELETE FROM merge_records WHERE id = ?1", [id])?;
        let Some(record) = to else {
            return Ok(());
        };
        self.run(
            "INSERT INTO merge_records (id, tag_id, into_id, name, category) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, record.tag, record.into, record.name, record.category],
        )?;
        self.fill_merge_record(id, record)
    }

    /// Notes whether the alias `name` was there before merges were recorded.
    pub fn set_merged_before(&self, name: &str, before: bool) -> Result<()> {
        let statement = if before {
            "INSERT INTO merged_before (name) VALUES (?1) ON CONFLICT (name) DO NOTHING"
        } else {
            "DELETE FROM merged_before WHERE name = ?1"
        };
        self.run(statement, [name])?;
        Ok(())
    }

    fn fill_merge_record(&self, id: i64, record: &MergeRecord) -> Result<()> {
        for alias in &record.aliases {
            self.run(
                "INSERT INTO merge_aliases (record_id, name) VALUES (?1, ?2) \
                 ON CONFLICT DO NOTHING",
                params![id, alias],
            )?;
        }
        for MergedImplication { rule, moved } in &record.implications {
            self.run(
                "INSERT INTO merge_implications (record_id, other_id, other, implies, moved) \
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
                params![id, rule.other, rule.name, rule.implies, moved],
            )?;
        }
        for (picture, MergedTagging { had, kept }) in &record.taggings {
            self.run(
                "INSERT INTO merge_taggings \
                     (record_id, picture_id, source, confidence, removed, unsure, \
                      kept_source, kept_confidence, kept_removed, kept_unsure) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id,
                    picture,
                    had.source,
                    had.confidence,
                    had.removed,
                    had.unsure,
                    kept.as_ref().map(|kept| &kept.source),
                    kept.as_ref().map(|kept| kept.confidence),
                    kept.as_ref().map(|kept| kept.removed),
                    kept.as_ref().map(|kept| kept.unsure),
                ],
            )?;
        }
        Ok(())
    }
}
