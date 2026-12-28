//! What automatic taggers have found.
//!
//! A tagger gives each tag it knows a score from 0 to 1 for a picture. Those of
//! at least [`SCORE_FLOOR`] are kept, a few bytes each, so that the tags can be
//! chosen again with another threshold without looking at the picture again.
//! The tags that pass are written to `picture_tags` like any others, from
//! [`Source::Tagger`], so a hand or an import always outranks them.
//!
//! A picture has the tags of one tagger at a time. A tag taken off by hand
//! stays off, and a deleted tag is not made again. A rating stays until another
//! tagger that gives ratings looks, or automatic tags are removed.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use super::read::has_file;
use super::{
    Category, Edit, Error, FolderId, Library, PictureId, Rating, Records, Result, Source, TagId,
    let_others_write, now, tag_name,
};

/// Scores under this are not kept, so no threshold can reach them later.
pub const SCORE_FLOOR: f32 = 0.1;
/// A tag only just passed if its score is less than this above what it needed.
pub const UNSURE_MARGIN: f32 = 0.1;

/// How long [`Library::apply_threshold`] writes before it lets others.
const SLICE: Duration = Duration::from_millis(50);
/// How much of the database it holds in memory meanwhile, in SQLite's units:
/// 64 MB, as kibibytes.
const CACHE: i64 = -65_536;
/// Scores are kept in this many steps.
const STEPS: f32 = 255.0;

/// How sure a tagger was of one tag.
#[derive(Clone, Debug, PartialEq)]
pub struct TagScore {
    /// As the tagger writes it.
    pub name: String,
    pub category: Category,
    /// From 0 to 1.
    pub score: f32,
}

/// What a tagger said about one picture.
#[derive(Clone, Debug, PartialEq)]
pub struct TaggerResult {
    pub picture: PictureId,
    pub tags: Vec<TagScore>,
    /// How sure it was of each rating. Empty from a tagger that gives none.
    pub ratings: Vec<(Rating, f32)>,
}

/// What [`Edit::record_results`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recorded {
    /// Whose records were written, to tell search.
    pub pictures: Vec<PictureId>,
    /// Results dropped because the user wants their pictures left alone.
    pub left_alone: usize,
    /// Scores dropped because their names cannot be tags here.
    pub skipped: usize,
}

/// Which tagger looked at a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaggedBy {
    pub tagger: String,
    pub version: String,
    /// Seconds since 1970.
    pub when: i64,
}

/// What is recorded about a picture's automatic tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Automatic {
    /// `None` if no tagger has looked at it.
    pub by: Option<TaggedBy>,
    /// How many of its automatic tags only just passed.
    pub unsure: u32,
    /// The user took its automatic tags off, to be left alone.
    pub removed: bool,
    /// Marked to be tagged again.
    pub again: bool,
}

/// How far [`Library::apply_threshold`] has got.
pub struct Applying<'a> {
    pub done: usize,
    pub total: usize,
    /// Pictures whose tags just changed, to tell search.
    pub changed: &'a [PictureId],
}

/// A score as it is kept, with the number of its name in `tagger_words`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Kept {
    pub word: i64,
    pub score: u8,
}

/// Packs scores, which must be in the order of their words: for each, how far
/// its word is past the one before, seven bits to a byte, then the score.
pub(super) fn pack(scores: &[Kept]) -> Vec<u8> {
    let mut packed = Vec::with_capacity(scores.len() * 3);
    let mut last = 0;
    for kept in scores {
        let mut step = (kept.word - last) as u64;
        last = kept.word;
        while step >= 0x80 {
            packed.push(step as u8 | 0x80);
            step >>= 7;
        }
        packed.push(step as u8);
        packed.push(kept.score);
    }
    packed
}

pub(super) fn unpack(packed: &[u8]) -> Result<Vec<Kept>> {
    let damaged = || Error::Refused("the tagger's scores are damaged".to_owned());
    let mut bytes = packed.iter().copied();
    let mut scores = Vec::with_capacity(packed.len() / 2);
    let mut word = 0;
    while let Some(mut byte) = bytes.next() {
        let (mut step, mut shift) = (0u64, 0);
        loop {
            if shift > 56 {
                return Err(damaged());
            }
            step |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                break;
            }
            shift += 7;
            byte = bytes.next().ok_or_else(damaged)?;
        }
        word += step as i64;
        let score = bytes.next().ok_or_else(damaged)?;
        scores.push(Kept { word, score });
    }
    Ok(scores)
}

fn steps(score: f32) -> Result<u8> {
    if !(0.0..=1.0).contains(&score) {
        return Err(Error::Refused("a score is from 0 to 1".to_owned()));
    }
    Ok((score * STEPS).round() as u8)
}

/// A name a tagger gives, and what a score must reach for it, in steps.
struct Word {
    name: String,
    category: Category,
    needed: i32,
}

impl Word {
    fn new(name: String, category: Category, needed: &impl Fn(&str, Category) -> f32) -> Self {
        let needed = (needed(&name, category) * STEPS).round() as i32;
        Self {
            name,
            category,
            needed,
        }
    }
}

/// A tag a picture is to have from a tagger.
#[derive(Clone, Copy)]
struct Given {
    confidence: f32,
    unsure: bool,
}

impl Edit<'_> {
    /// Writes what the tagger called `tagger` found in some pictures, in place
    /// of what any tagger said of them before. A tag is given where its score
    /// reaches `needed`, which is called with its name as the tagger writes it.
    /// The best rating is set unless a hand or an import has set one. A result
    /// without ratings leaves the rating as it is.
    ///
    /// Pictures the user wants left alone are passed over: see
    /// [`Self::ask_to_tag`].
    pub fn record_results(
        &self,
        tagger: &str,
        version: &str,
        results: &[TaggerResult],
        needed: impl Fn(&str, Category) -> f32,
    ) -> Result<Recorded> {
        if tagger.is_empty() {
            return Err(Error::Refused("a tagger needs a name".to_owned()));
        }
        self.run(
            "INSERT INTO taggers (name) VALUES (?1) ON CONFLICT (name) DO NOTHING",
            [tagger],
        )?;
        let tagger_id: i64 = self.connection().query_row(
            "SELECT id FROM taggers WHERE name = ?1",
            [tagger],
            |row| row.get(0),
        )?;
        let source = Source::Tagger(tagger.to_owned());

        let mut recorded = Recorded::default();
        let mut numbers: HashMap<(&str, Category), i64> = HashMap::new();
        let mut words = HashMap::new();
        let mut tags = HashMap::new();
        for result in results {
            let picture = result.picture;
            let left_alone = self
                .connection()
                .prepare_cached("SELECT 1 FROM autotags WHERE picture_id = ?1 AND removed")?
                .exists([picture])?;
            if left_alone {
                recorded.left_alone += 1;
                continue;
            }

            let mut scores: BTreeMap<i64, u8> = BTreeMap::new();
            for scored in &result.tags {
                let score = steps(scored.score)?;
                if scored.score < SCORE_FLOOR {
                    continue;
                }
                if tag_name(&scored.name).is_none() {
                    recorded.skipped += 1;
                    continue;
                }
                let key = (scored.name.as_str(), scored.category);
                let number = match numbers.get(&key) {
                    Some(&number) => number,
                    None => {
                        let number = self.word(tagger_id, key.0, key.1)?;
                        numbers.insert(key, number);
                        let word = Word::new(key.0.to_owned(), key.1, &needed);
                        self.note_threshold(number, word.needed)?;
                        words.insert(number, word);
                        number
                    }
                };
                let best = scores.entry(number).or_default();
                *best = score.max(*best);
            }
            let scores: Vec<Kept> = scores
                .into_iter()
                .map(|(word, score)| Kept { word, score })
                .collect();

            self.run(
                "INSERT INTO tagger_scores (picture_id, scores) VALUES (?1, ?2) \
                 ON CONFLICT (picture_id) DO UPDATE SET scores = ?2",
                params![picture, pack(&scores)],
            )?;
            self.run(
                "INSERT INTO autotags (picture_id, tagger_id, version, tagged) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT (picture_id) \
                 DO UPDATE SET tagger_id = ?2, version = ?3, tagged = ?4, again = 0, \
                 asked = 0, unreadable = 0",
                params![picture, tagger_id, version, now()],
            )?;
            let wanted = self.wanted(&scores, &words, &mut tags)?;
            self.give(picture, &source, wanted)?;
            self.rate(picture, &source, &result.ratings)?;
            recorded.pictures.push(picture);
        }
        Ok(recorded)
    }

    /// Takes off what taggers gave these pictures, or with `None` every
    /// picture: tags, ratings and scores. Tags that a hand or an import gave
    /// stay. With `leave_alone`, as when the user asks for this, they are not
    /// tagged again unless asked. Otherwise no tagger has looked at them.
    /// Returns the pictures to tell search about.
    pub fn remove_automatic(
        &self,
        pictures: Option<&[PictureId]>,
        leave_alone: bool,
    ) -> Result<Vec<PictureId>> {
        let pictures = match pictures {
            Some(pictures) => pictures.to_vec(),
            None => self
                .connection()
                .prepare(
                    "SELECT picture_id FROM autotags \
                     UNION SELECT picture_id FROM picture_tags \
                         WHERE source LIKE 'tagger:%' AND NOT removed \
                     UNION SELECT id FROM pictures WHERE rating_by LIKE 'tagger:%'",
                )?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?,
        };
        for &picture in &pictures {
            self.run(
                "DELETE FROM picture_tags WHERE picture_id = ?1 \
                 AND source LIKE 'tagger:%' AND NOT removed",
                [picture],
            )?;
            // Nor does putting a deleted tag back give them again.
            self.run(
                "DELETE FROM deleted_taggings WHERE picture_id = ?1 \
                 AND source LIKE 'tagger:%' AND NOT removed",
                [picture],
            )?;
            // And taking back a merge does not either.
            self.run(
                "DELETE FROM merge_taggings WHERE picture_id = ?1 \
                 AND source LIKE 'tagger:%' AND NOT removed",
                [picture],
            )?;
            self.run(
                "UPDATE merge_taggings SET kept_source = NULL, kept_confidence = NULL, \
                     kept_removed = NULL, kept_unsure = NULL \
                 WHERE picture_id = ?1 AND kept_source LIKE 'tagger:%' AND NOT kept_removed",
                [picture],
            )?;
            self.unrate(picture)?;
            self.run("DELETE FROM tagger_scores WHERE picture_id = ?1", [picture])?;
            self.run("DELETE FROM autotags WHERE picture_id = ?1", [picture])?;
            if leave_alone {
                self.run(
                    "INSERT INTO autotags (picture_id, removed) VALUES (?1, 1)",
                    [picture],
                )?;
            }
        }
        Ok(pictures)
    }

    /// The user asks for these pictures to be tagged, also ones they wanted
    /// left alone. They are then in [`super::Records::left_to_tag_again`].
    pub fn ask_to_tag(&self, pictures: &[PictureId]) -> Result<()> {
        for &picture in pictures {
            self.run(
                "INSERT INTO autotags (picture_id, again, asked) VALUES (?1, 1, 1) \
                 ON CONFLICT (picture_id) \
                 DO UPDATE SET again = 1, asked = 1, removed = 0, unreadable = 0",
                [picture],
            )?;
        }
        Ok(())
    }

    /// Marks every picture that a tagger has looked at, in `folders` or with
    /// `None` anywhere, to be tagged again. Their tags stay until then. Those
    /// that none has looked at are in [`super::Records::not_looked_at`] as it
    /// is. Returns how many were marked.
    pub fn tag_again(&self, folders: Option<&[FolderId]>) -> Result<usize> {
        let query = format!(
            "UPDATE autotags SET again = 1 \
             WHERE tagger_id IS NOT NULL AND NOT removed AND NOT unreadable AND {}",
            has_file("autotags.picture_id", folders)
        );
        Ok(self.connection().execute(&query, [])?)
    }

    /// Says a tagger looked at `picture` at another time than now.
    #[cfg(test)]
    pub(crate) fn set_tagged_when(&self, picture: PictureId, when: i64) -> Result<()> {
        self.run(
            "UPDATE autotags SET tagged = ?2 WHERE picture_id = ?1",
            params![picture, when],
        )?;
        Ok(())
    }

    /// Adds to `words` those of a tagger numbered past `newest`.
    fn read_words(
        &self,
        tagger: i64,
        newest: &mut i64,
        needed: &impl Fn(&str, Category) -> f32,
        words: &mut HashMap<i64, Word>,
    ) -> Result<()> {
        let mut statement = self.connection().prepare_cached(
            "SELECT id, name, category FROM tagger_words \
             WHERE tagger_id = ?1 AND id > ?2 ORDER BY id",
        )?;
        let mut rows = statement.query([tagger, *newest])?;
        let mut read = Vec::new();
        while let Some(row) = rows.next()? {
            *newest = row.get(0)?;
            let word = Word::new(row.get(1)?, row.get(2)?, needed);
            read.push((*newest, word.needed));
            words.insert(*newest, word);
        }
        drop(rows);
        for (number, needed) in read {
            self.note_threshold(number, needed)?;
        }
        Ok(())
    }

    /// Notes what a score of each word of the tagger called `tagger` has to
    /// reach, so that what it found can still be told when a merge is taken
    /// back.
    pub fn note_thresholds(
        &self,
        tagger: &str,
        needed: impl Fn(&str, Category) -> f32,
    ) -> Result<()> {
        let found: Option<i64> = self
            .connection()
            .prepare_cached("SELECT id FROM taggers WHERE name = ?1")?
            .query_row([tagger], |row| row.get(0))
            .optional()?;
        if let Some(tagger) = found {
            self.read_words(tagger, &mut 0, &needed, &mut HashMap::new())?;
        }
        Ok(())
    }

    fn note_threshold(&self, word: i64, needed: i32) -> Result<()> {
        self.run(
            "UPDATE tagger_words SET needed = ?2 WHERE id = ?1 AND needed IS NOT ?2",
            params![word, needed],
        )?;
        Ok(())
    }

    /// The number of a tagger's word, which is made if it is new.
    fn word(&self, tagger: i64, name: &str, category: Category) -> Result<i64> {
        let db = self.connection();
        let found = db
            .prepare_cached(
                "SELECT id FROM tagger_words \
                 WHERE tagger_id = ?1 AND name = ?2 AND category = ?3",
            )?
            .query_row(params![tagger, name, category], |row| row.get(0))
            .optional()?;
        if let Some(number) = found {
            return Ok(number);
        }
        self.run(
            "INSERT INTO tagger_words (tagger_id, name, category) VALUES (?1, ?2, ?3)",
            params![tagger, name, category],
        )?;
        Ok(db.last_insert_rowid())
    }

    /// The tags that `scores` give, leaving out those that were deleted. `tags`
    /// remembers which tag each word is, if any, and must not be kept past
    /// this edit.
    fn wanted(
        &self,
        scores: &[Kept],
        words: &HashMap<i64, Word>,
        tags: &mut HashMap<i64, Option<TagId>>,
    ) -> Result<HashMap<TagId, Given>> {
        let mut wanted: HashMap<TagId, Given> = HashMap::new();
        for kept in scores {
            let Some(word) = words.get(&kept.word) else {
                continue;
            };
            let past = i32::from(kept.score) - word.needed;
            if past < 0 {
                continue;
            }
            let tag = match tags.get(&kept.word) {
                Some(&tag) => tag,
                None => {
                    let tag = if self.is_deleted_name(&word.name)? {
                        None
                    } else {
                        Some(self.tag_for(&word.name, word.category)?)
                    };
                    tags.insert(kept.word, tag);
                    tag
                }
            };
            let Some(tag) = tag else {
                continue;
            };
            let given = Given {
                confidence: f32::from(kept.score) / STEPS,
                unsure: (past as f32) / STEPS < UNSURE_MARGIN,
            };
            // Two words can be one tag here, by an alias.
            wanted
                .entry(tag)
                .and_modify(|other| {
                    other.confidence = other.confidence.max(given.confidence);
                    other.unsure &= given.unsure;
                })
                .or_insert(given);
        }
        Ok(wanted)
    }

    /// Makes `wanted` the tags that the picture has from a tagger, leaving
    /// those of a hand or an import, and those taken off. Returns whether any
    /// tag changed.
    fn give(
        &self,
        picture: PictureId,
        source: &Source,
        mut wanted: HashMap<TagId, Given>,
    ) -> Result<bool> {
        let had: Vec<(TagId, Source, f32, bool, bool)> = self
            .connection()
            .prepare_cached(
                "SELECT tag_id, source, confidence, removed, unsure FROM picture_tags \
                 WHERE picture_id = ?1",
            )?
            .query_map([picture], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut changed = false;
        let mut unsure = 0;
        for (tag, from, confidence, removed, was_unsure) in had {
            let given = wanted.remove(&tag);
            if removed || !matches!(from, Source::Tagger(_)) {
                continue;
            }
            match given {
                Some(given) => {
                    unsure += u32::from(given.unsure);
                    let same = from == *source
                        && confidence == given.confidence
                        && was_unsure == given.unsure;
                    if !same {
                        self.run(
                            "UPDATE picture_tags SET source = ?3, confidence = ?4, unsure = ?5 \
                             WHERE picture_id = ?1 AND tag_id = ?2",
                            params![picture, tag, source, given.confidence, given.unsure],
                        )?;
                        changed = true;
                    }
                }
                None => {
                    self.run(
                        "DELETE FROM picture_tags WHERE picture_id = ?1 AND tag_id = ?2",
                        params![picture, tag],
                    )?;
                    changed = true;
                }
            }
        }
        for (tag, given) in wanted {
            unsure += u32::from(given.unsure);
            self.run(
                "INSERT INTO picture_tags (picture_id, tag_id, source, confidence, unsure) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![picture, tag, source, given.confidence, given.unsure],
            )?;
            changed = true;
        }
        self.run(
            "UPDATE autotags SET unsure = ?2 WHERE picture_id = ?1 AND unsure <> ?2",
            params![picture, unsure],
        )?;
        Ok(changed)
    }

    fn rate(&self, picture: PictureId, source: &Source, ratings: &[(Rating, f32)]) -> Result<()> {
        let mut best: Option<(Rating, f32)> = None;
        for &(rating, score) in ratings {
            steps(score)?;
            if best.is_none_or(|(_, other)| score > other) {
                best = Some((rating, score));
            }
        }
        if let Some((rating, _)) = best {
            self.set_rating(picture, Some(rating), source)?;
        }
        Ok(())
    }

    /// Takes off a rating that a tagger set.
    fn unrate(&self, picture: PictureId) -> Result<()> {
        self.run(
            "UPDATE pictures SET rating = NULL, rating_by = NULL \
             WHERE id = ?1 AND rating_by LIKE 'tagger:%'",
            [picture],
        )?;
        Ok(())
    }
}

impl Library {
    /// Chooses again the tags of every picture that the tagger called `tagger`
    /// looked at, from the scores it gave. `needed` is as in
    /// [`Edit::record_results`].
    ///
    /// It writes a little at a time, and other writers get their turn in
    /// between, so call it off the UI thread. `each` hears how far it has got,
    /// and can stop it by returning `false`. What has been done then stays:
    /// calling again finishes it. Returns whether it got to the end.
    pub fn apply_threshold(
        &mut self,
        tagger: &str,
        needed: impl Fn(&str, Category) -> f32,
        each: impl FnMut(Applying) -> bool,
    ) -> Result<bool> {
        self.apply_in_slices(SLICE, tagger, needed, each)
    }

    /// [`Self::apply_threshold`], letting others write after about `slice`.
    fn apply_in_slices(
        &mut self,
        slice: Duration,
        tagger: &str,
        needed: impl Fn(&str, Category) -> f32,
        mut each: impl FnMut(Applying) -> bool,
    ) -> Result<bool> {
        // Much quicker when what is being changed stays in memory.
        let cache: i64 = self
            .db
            .query_row("PRAGMA cache_size", [], |row| row.get(0))?;
        self.db.pragma_update(None, "cache_size", CACHE)?;
        let applied = self.apply(slice, tagger, &needed, &mut each);
        self.db.pragma_update(None, "cache_size", cache)?;
        applied
    }

    fn apply(
        &mut self,
        slice: Duration,
        tagger: &str,
        needed: &impl Fn(&str, Category) -> f32,
        each: &mut impl FnMut(Applying) -> bool,
    ) -> Result<bool> {
        let found = self
            .db
            .query_row("SELECT id FROM taggers WHERE name = ?1", [tagger], |row| {
                row.get::<_, i64>(0)
            })
            .optional()?;
        let Some(tagger_id) = found else {
            return Ok(true);
        };
        let total = self.db.query_row(
            "SELECT count(*) FROM autotags WHERE tagger_id = ?1",
            [tagger_id],
            |row| row.get::<_, i64>(0),
        )? as usize;
        let source = Source::Tagger(tagger.to_owned());

        let mut words = HashMap::new();
        let mut newest_word = 0;
        let (mut done, mut last) = (0, i64::MIN);
        loop {
            let_others_write();
            // Not `Self::edit`, so that this does not count itself as waiting.
            let transaction = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let edit = Edit::new(transaction);
            let started = Instant::now();
            // Also those that a run has added since the last time.
            edit.read_words(tagger_id, &mut newest_word, needed, &mut words)?;
            let mut changed = Vec::new();
            let mut tags = HashMap::new();
            let finished = loop {
                let next: Vec<(PictureId, Vec<u8>)> = edit
                    .connection()
                    .prepare_cached(
                        "SELECT picture_id, scores FROM autotags \
                         JOIN tagger_scores USING (picture_id) \
                         WHERE tagger_id = ?1 AND picture_id > ?2 \
                         ORDER BY picture_id LIMIT 32",
                    )?
                    .query_map(params![tagger_id, last], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                if next.is_empty() {
                    break true;
                }
                for (picture, scores) in next {
                    let wanted = edit.wanted(&unpack(&scores)?, &words, &mut tags)?;
                    if edit.give(picture, &source, wanted)? {
                        changed.push(picture);
                    }
                    last = picture.0;
                    done += 1;
                }
                if started.elapsed() >= slice {
                    break false;
                }
            };
            edit.commit()?;
            // Moves what was written into the database here, so that it is not
            // left to the next edit by hand, which would have to wait for it.
            self.db
                .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))?;
            let go_on = each(Applying {
                done: done.min(total),
                total,
                changed: &changed,
            });
            if finished {
                return Ok(true);
            }
            if !go_on {
                return Ok(false);
            }
        }
    }
}

#[cfg(test)]
mod speed;
#[cfg(test)]
mod tests;
