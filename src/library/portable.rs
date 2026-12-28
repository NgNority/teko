//! What moving a library to another computer asks of the database: reading an
//! exported copy, rewriting the folders of one, and merging one library into
//! another. The rest is in [`crate::transfer`].

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use rusqlite::{Connection, ErrorCode, OptionalExtension, params};

use super::automatic::{Kept, pack, unpack};
use super::path::to_value;
use super::{
    Category, Edit, Error, FolderId, Library, PictureId, Records, RelativePath, Result, TagId,
    schema,
};

/// The date of a file that was taken on trust from another library and has not
/// been read here. No file has it, so the next look at the folder reads it.
pub const UNVERIFIED: i64 = i64::MIN;

/// How much of the database to hold in memory while merging, in SQLite's
/// units: 64 MB, as kibibytes.
const MERGE_CACHE: i64 = -65_536;

/// What a merge did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Merged {
    /// Every picture here that the other library had too.
    pub pictures: Vec<PictureId>,
    /// Pictures the library did not have before.
    pub new_pictures: usize,
    pub new_tags: usize,
}

/// A folder of an exported library with its pictures.
pub struct ExportedFolder {
    /// Relative to the exported file.
    pub path: String,
    /// "Tag new pictures automatically".
    pub tag_new: bool,
    /// "Watch this folder for new pictures".
    pub watch: bool,
    pub files: Vec<ExportedFile>,
}

/// A file in the rewritten folders of an exported library.
pub struct ExportedFile {
    pub path: RelativePath,
    pub picture: PictureId,
    pub modified: i64,
}

impl Library {
    /// Opens a copy of another library's file, upgrading it if it is older.
    /// Unlike [`Library::open`], a file that is empty is not made into a new
    /// library.
    pub fn open_existing(file: &Path) -> Result<Self> {
        Self::open_existing_with(file, schema::MIGRATIONS)
    }

    pub(super) fn open_existing_with(file: &Path, migrations: &[&str]) -> Result<Self> {
        let db = Connection::open(file)?;
        let version = schema::version(&db, migrations).map_err(not_a_database)?;
        if version == 0 {
            return Err(Error::NotALibrary);
        }
        drop(db);
        Self::open_with(file, migrations)
    }

    /// Rewrites the file with only what the library holds now. SQLite leaves
    /// what was deleted or changed in the unused space, where anyone who has the
    /// file can read it.
    pub fn compact(&self) -> Result<()> {
        self.db.execute_batch("VACUUM")?;
        Ok(())
    }

    /// Puts everything back in the one file, so that it can be copied on its
    /// own, and closes the library.
    pub fn close_as_one_file(self) -> Result<()> {
        self.db
            .pragma_update_and_check(None, "journal_mode", "DELETE", |_| Ok(()))?;
        self.db.close().map_err(|(_, error)| error.into())
    }

    /// Adds what the library in `file` holds to this one, then makes the
    /// changes in `then`, all or nothing. `file` must have been through
    /// [`Self::open_existing`].
    ///
    /// Tags are combined. One deleted here comes back if someone put it on a
    /// picture or gave it an alias or implication there, not because a tagger
    /// did. Where both have a say about a picture, this library's
    /// rating, stars and tags taken off by hand stay, though a rating or a
    /// removal by hand outranks an automatic one. A picture keeps the tags of
    /// one tagger: this library's, if one has looked at it here. Nothing else
    /// is deleted.
    pub fn merge<T>(
        &mut self,
        file: &Path,
        then: impl FnOnce(&Edit) -> Result<T>,
    ) -> Result<(Merged, T)> {
        let name = file.to_str().ok_or_else(|| {
            Error::Refused(format!("{} is not a name SQLite can take", file.display()))
        })?;
        self.back_up_before_merge()?;
        // A large library has millions of tags to put in place, which is
        // several times slower if the parts being written do not stay in memory.
        let cache: i64 = self
            .db
            .query_row("PRAGMA main.cache_size", [], |row| row.get(0))?;
        self.db
            .pragma_update(Some("main"), "cache_size", MERGE_CACHE)?;
        self.db.execute("ATTACH DATABASE ?1 AS incoming", [name])?;
        let done = self.edit(|edit| {
            let merged = edit.merge_attached()?;
            Ok((merged, then(edit)?))
        });
        let detached = self.db.execute("DETACH DATABASE incoming", []);
        let restored = self.db.pragma_update(Some("main"), "cache_size", cache);
        let done = done?;
        detached?;
        restored?;
        Ok(done)
    }

    /// A merge cannot be taken back, so a copy from before it is kept.
    fn back_up_before_merge(&self) -> Result<()> {
        let holds_something: bool = self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM pictures) OR EXISTS (SELECT 1 FROM tags)",
            [],
            |row| row.get(0),
        )?;
        if holds_something {
            let folder = self.backup_folder();
            fs::create_dir_all(&folder)?;
            // Named apart from the daily copies and those from upgrades.
            let file = folder.join("before-import.db");
            let new = folder.join("before-import.new");
            let _ = fs::remove_file(&new);
            self.snapshot(&new)?;
            fs::rename(new, file)?;
        }
        Ok(())
    }
}

impl Edit<'_> {
    /// See [`Library::merge`].
    fn merge_attached(&self) -> Result<Merged> {
        let db = self.connection();
        let count = |table: &str| -> Result<usize> {
            let query = format!("SELECT count(*) FROM main.{table}");
            Ok(db.query_row(&query, [], |row| row.get::<_, i64>(0))? as usize)
        };
        let (pictures, tags) = (count("pictures")?, count("tags")?);

        db.execute_batch(
            "DROP TABLE IF EXISTS temp.tag_map;
             CREATE TEMP TABLE tag_map (theirs INTEGER PRIMARY KEY, ours INTEGER NOT NULL);",
        )?;
        // Names deleted there are deleted here too, unless they are in use here.
        db.execute(
            "INSERT INTO main.deleted_tags (name) \
             SELECT name FROM incoming.deleted_tags AS d \
             WHERE NOT EXISTS (SELECT 1 FROM main.tags WHERE tags.name = d.name) \
                 AND NOT EXISTS (SELECT 1 FROM main.aliases WHERE aliases.name = d.name) \
             ON CONFLICT (name) DO NOTHING",
            [],
        )?;

        // A tag is the one with its name here, or the one its name is an alias
        // of here.
        let theirs: Vec<(TagId, String, Category)> = db
            .prepare("SELECT id, name, category FROM incoming.tags ORDER BY id")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, name, category) in theirs {
            // A tagger's word alone does not bring a deleted tag back. What is
            // left out of the map is left out of everything below.
            if self.is_deleted_name(&name)? && !self.used_by_someone(id)? {
                continue;
            }
            let ours = self.tag_for(&name, category)?;
            db.prepare_cached("INSERT INTO temp.tag_map VALUES (?1, ?2)")?
                .execute(params![id, ours])?;
        }

        self.settle_automatic()?;

        // Stars of 0 say nothing, and nor does a rating nobody set. One from a
        // tagger gives way to a hand or an import.
        // Whether their rating is taken. Rows without one have NULL for who.
        let take = "(rating_by IS NULL AND NOT (\
                        ifnull(excluded.rating_by LIKE 'tagger:%', 0) \
                        AND excluded.hash IN (SELECT hash FROM temp.settled))) \
                    OR (ifnull(rating_by LIKE 'tagger:%', 0) \
                        AND ifnull(excluded.rating_by IN ('hand', 'import'), 0))";
        let pictures_in = format!(
            "INSERT INTO main.pictures (hash, size, width, height, kind, duration_ms, added, \
                                        rating, rating_by, stars, favorite) \
             SELECT hash, size, width, height, kind, duration_ms, added, \
                    rating, rating_by, stars, favorite FROM incoming.pictures WHERE true \
             ON CONFLICT (hash) DO UPDATE SET \
                 rating = iif({take}, excluded.rating, rating), \
                 rating_by = iif({take}, excluded.rating_by, rating_by), \
                 stars = iif(stars = 0, excluded.stars, stars), \
                 favorite = max(favorite, excluded.favorite), \
                 added = min(added, excluded.added)"
        );
        db.execute(&pictures_in, [])?;

        self.merge_taggings()?;
        self.merge_automatic()?;

        // One here keeps what it searches for.
        db.execute(
            "INSERT INTO main.saved_searches (name, search) \
             SELECT name, search FROM incoming.saved_searches WHERE true \
             ON CONFLICT (name) DO NOTHING",
            [],
        )?;

        // An alias already here keeps its meaning, and a tag stays a tag.
        db.execute(
            "INSERT INTO main.aliases (name, tag_id) \
             SELECT a.name, tag_map.ours FROM incoming.aliases AS a \
             JOIN temp.tag_map ON tag_map.theirs = a.tag_id \
             WHERE NOT EXISTS (SELECT 1 FROM main.tags WHERE tags.name = a.name) \
             ON CONFLICT (name) DO NOTHING",
            [],
        )?;

        // One of their aliases brings its name back.
        db.execute(
            "DELETE FROM main.deleted_tags WHERE name IN (SELECT name FROM main.aliases)",
            [],
        )?;

        let implications: Vec<(TagId, TagId)> = db
            .prepare(
                "SELECT one.ours, other.ours FROM incoming.implications AS i \
                 JOIN temp.tag_map AS one ON one.theirs = i.tag_id \
                 JOIN temp.tag_map AS other ON other.theirs = i.implies_id \
                 WHERE one.ours <> other.ours",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (tag, implies) in implications {
            match self.add_implication(tag, implies) {
                // It would close a loop with one that is here.
                Ok(()) | Err(Error::Refused(_)) => {}
                Err(error) => return Err(error),
            }
        }

        self.merge_deleted()?;
        self.merge_merges()?;

        db.execute_batch("DROP TABLE temp.tag_map; DROP TABLE temp.settled")?;
        let theirs = db
            .prepare(
                "SELECT mine.id FROM incoming.pictures AS theirs \
                 JOIN main.pictures AS mine ON mine.hash = theirs.hash",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Merged {
            pictures: theirs,
            new_pictures: count("pictures")? - pictures,
            new_tags: count("tags")? - tags,
        })
    }

    /// What the other library kept of its deleted tags, for the names that are
    /// left out here now and that this library has no record of. Needs
    /// `temp.settled`.
    fn merge_deleted(&self) -> Result<()> {
        let db = self.connection();
        let records: Vec<i64> = db
            .prepare(
                "SELECT id FROM incoming.deleted_records AS d \
                 WHERE EXISTS (SELECT 1 FROM main.deleted_tags AS n WHERE n.name = d.name) \
                     AND NOT EXISTS (\
                         SELECT 1 FROM main.deleted_records AS r WHERE r.name = d.name) \
                 ORDER BY id",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for theirs in records {
            // Its number there means nothing here.
            self.run(
                "INSERT INTO main.deleted_records (name, category) \
                 SELECT name, category FROM incoming.deleted_records WHERE id = ?1",
                [theirs],
            )?;
            let ours = db.last_insert_rowid();
            self.run(
                "INSERT INTO main.deleted_aliases (record_id, name) \
                 SELECT ?2, name FROM incoming.deleted_aliases WHERE record_id = ?1",
                params![theirs, ours],
            )?;
            self.run(
                "INSERT INTO main.deleted_implications (record_id, other, implies) \
                 SELECT ?2, other, implies FROM incoming.deleted_implications \
                 WHERE record_id = ?1",
                params![theirs, ours],
            )?;
            // As for the tags of pictures whose automatic ones stay as they are.
            self.run(
                "INSERT INTO main.deleted_taggings \
                     (record_id, picture_id, source, confidence, removed, unsure) \
                 SELECT ?2, mine.id, t.source, t.confidence, t.removed, t.unsure \
                 FROM incoming.deleted_taggings AS t \
                 JOIN incoming.pictures AS theirs ON theirs.id = t.picture_id \
                 JOIN main.pictures AS mine ON mine.hash = theirs.hash \
                 WHERE t.record_id = ?1 AND NOT (t.source LIKE 'tagger:%' AND NOT t.removed \
                     AND mine.hash IN (SELECT hash FROM temp.settled))",
                params![theirs, ours],
            )?;
        }
        Ok(())
    }

    /// What the other library kept of its merged tags, for the names that are
    /// aliases of the same tag here and that this library has no record of.
    /// Needs `temp.tag_map` and `temp.settled`.
    fn merge_merges(&self) -> Result<()> {
        let db = self.connection();
        // Names that lead to the same tag in both.
        const SAME: &str = "SELECT a.name FROM incoming.aliases AS a \
             JOIN temp.tag_map ON tag_map.theirs = a.tag_id \
             JOIN main.aliases AS mine ON mine.name = a.name AND mine.tag_id = tag_map.ours";
        db.execute(
            &format!(
                "INSERT INTO main.merged_before (name) \
                 SELECT name FROM incoming.merged_before WHERE name IN ({SAME}) \
                 ON CONFLICT (name) DO NOTHING"
            ),
            [],
        )?;
        // In their order, which says which merge came after which.
        let records: Vec<i64> = db
            .prepare(&format!(
                "SELECT id FROM incoming.merge_records AS d WHERE d.name IN ({SAME}) \
                     AND NOT EXISTS (SELECT 1 FROM main.merge_records AS r WHERE r.name = d.name) \
                 ORDER BY id"
            ))?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut numbers = HashMap::new();
        for theirs in records {
            let (merged, into): (i64, i64) = db.query_row(
                "SELECT tag_id, into_id FROM incoming.merge_records WHERE id = ?1",
                [theirs],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let merged = self.number_here(merged, &mut numbers)?;
            let into = self.number_here(into, &mut numbers)?;
            self.run(
                "INSERT INTO main.merge_records (tag_id, into_id, name, category) \
                 SELECT ?2, ?3, name, category FROM incoming.merge_records WHERE id = ?1",
                params![theirs, merged, into],
            )?;
            let ours = db.last_insert_rowid();
            self.run(
                "INSERT INTO main.merge_aliases (record_id, name) \
                 SELECT ?2, name FROM incoming.merge_aliases WHERE record_id = ?1",
                params![theirs, ours],
            )?;
            self.run(
                "INSERT INTO main.merge_implications (record_id, other, implies, moved) \
                 SELECT ?2, other, implies, moved FROM incoming.merge_implications \
                 WHERE record_id = ?1",
                params![theirs, ours],
            )?;
            // As for the tags of pictures whose automatic ones stay as they are.
            self.run(
                "INSERT INTO main.merge_taggings \
                     (record_id, picture_id, source, confidence, removed, unsure, \
                      kept_source, kept_confidence, kept_removed, kept_unsure) \
                 SELECT ?2, mine.id, t.source, t.confidence, t.removed, t.unsure, \
                        t.kept_source, t.kept_confidence, t.kept_removed, t.kept_unsure \
                 FROM incoming.merge_taggings AS t \
                 JOIN incoming.pictures AS theirs ON theirs.id = t.picture_id \
                 JOIN main.pictures AS mine ON mine.hash = theirs.hash \
                 WHERE t.record_id = ?1 AND NOT (t.source LIKE 'tagger:%' AND NOT t.removed \
                     AND mine.hash IN (SELECT hash FROM temp.settled))",
                params![theirs, ours],
            )?;
        }
        Ok(())
    }

    /// The number that stands here for the tag numbered `theirs` in a record of
    /// a merge. One that was merged away there gets a number no tag has had or
    /// will have, so that the records still say which merge built on which.
    fn number_here(&self, theirs: i64, numbers: &mut HashMap<i64, i64>) -> Result<i64> {
        if let Some(&ours) = numbers.get(&theirs) {
            return Ok(ours);
        }
        let db = self.connection();
        let mapped = db
            .prepare_cached("SELECT ours FROM temp.tag_map WHERE theirs = ?1")?
            .query_row([theirs], |row| row.get(0))
            .optional()?;
        let ours = match mapped {
            Some(ours) => ours,
            None => {
                // No tag can be called this, and numbers are not used again.
                self.run(
                    "INSERT INTO main.tags (name, category) VALUES ('-', 'general')",
                    [],
                )?;
                let ours = db.last_insert_rowid();
                self.run("DELETE FROM main.tags WHERE id = ?1", [ours])?;
                ours
            }
        };
        numbers.insert(theirs, ours);
        Ok(ours)
    }

    /// Whether, in the other library, a hand or an import put the tag on a
    /// picture, or it has an alias or an implication.
    fn used_by_someone(&self, theirs: TagId) -> Result<bool> {
        let found = self
            .connection()
            .prepare_cached(
                "SELECT 1 WHERE EXISTS (SELECT 1 FROM incoming.picture_tags \
                         WHERE tag_id = ?1 AND NOT removed AND source NOT LIKE 'tagger:%') \
                     OR EXISTS (SELECT 1 FROM incoming.aliases WHERE tag_id = ?1) \
                     OR EXISTS (SELECT 1 FROM incoming.implications \
                         WHERE tag_id = ?1 OR implies_id = ?1)",
            )?
            .exists([theirs])?;
        Ok(found)
    }

    /// Before anything is merged: notes in `temp.settled` the pictures whose
    /// automatic tags stay as they are here, and clears what the others are to
    /// get from there.
    fn settle_automatic(&self) -> Result<()> {
        let db = self.connection();
        db.execute_batch(
            "DROP TABLE IF EXISTS temp.settled;
             CREATE TEMP TABLE settled (hash BLOB PRIMARY KEY) WITHOUT ROWID;
             INSERT INTO temp.settled
                 SELECT hash FROM main.autotags JOIN main.pictures ON id = picture_id
                 WHERE tagger_id IS NOT NULL OR removed;",
        )?;
        // Tags here that no record stands for, as after a file was edited, give
        // way to what the other library knows.
        let replaced: Vec<PictureId> = db
            .prepare(
                "SELECT mine.id FROM incoming.autotags AS a \
                 JOIN incoming.pictures AS theirs ON theirs.id = a.picture_id \
                 JOIN main.pictures AS mine ON mine.hash = theirs.hash \
                 WHERE (a.tagger_id IS NOT NULL OR a.removed) \
                     AND mine.hash NOT IN (SELECT hash FROM temp.settled)",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for picture in replaced {
            self.run(
                "DELETE FROM main.picture_tags WHERE picture_id = ?1 \
                 AND source LIKE 'tagger:%' AND NOT removed",
                [picture],
            )?;
            self.run(
                "UPDATE main.pictures SET rating = NULL, rating_by = NULL \
                 WHERE id = ?1 AND rating_by LIKE 'tagger:%'",
                [picture],
            )?;
        }
        Ok(())
    }

    /// What taggers found, for the pictures not in `temp.settled`. Then the
    /// counts that the merged tags change.
    fn merge_automatic(&self) -> Result<()> {
        let db = self.connection();
        db.execute_batch(
            "INSERT INTO main.taggers (name)
                 SELECT name FROM incoming.taggers WHERE true
                 ON CONFLICT (name) DO NOTHING;
             INSERT INTO main.tagger_words (tagger_id, name, category, needed)
                 SELECT ours.id, w.name, w.category, w.needed FROM incoming.tagger_words AS w
                 JOIN incoming.taggers AS t ON t.id = w.tagger_id
                 JOIN main.taggers AS ours ON ours.name = t.name
                 WHERE true
                 ON CONFLICT (tagger_id, name, category) DO NOTHING;
             INSERT INTO main.autotags
                     (picture_id, tagger_id, version, tagged, unsure, removed, again,
                     asked, unreadable)
                 SELECT mine.id, ours.id, a.version, a.tagged, a.unsure, a.removed, a.again,
                     a.asked, a.unreadable
                 FROM incoming.autotags AS a
                 JOIN incoming.pictures AS theirs ON theirs.id = a.picture_id
                 JOIN main.pictures AS mine ON mine.hash = theirs.hash
                 LEFT JOIN incoming.taggers AS t ON t.id = a.tagger_id
                 LEFT JOIN main.taggers AS ours ON ours.name = t.name
                 WHERE mine.hash NOT IN (SELECT hash FROM temp.settled)
                 ON CONFLICT (picture_id) DO UPDATE SET
                     tagger_id = excluded.tagger_id, version = excluded.version,
                     tagged = excluded.tagged, removed = excluded.removed,
                     again = max(again, excluded.again), asked = max(asked, excluded.asked),
                     unreadable = excluded.unreadable;",
        )?;

        // Words are numbered differently here.
        let words: HashMap<i64, i64> = db
            .prepare(
                "SELECT w.id, mine.id FROM incoming.tagger_words AS w \
                 JOIN incoming.taggers AS t ON t.id = w.tagger_id \
                 JOIN main.taggers AS ours ON ours.name = t.name \
                 JOIN main.tagger_words AS mine ON mine.tagger_id = ours.id \
                     AND mine.name = w.name AND mine.category = w.category",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut theirs = db.prepare(
            "SELECT mine.id, s.scores FROM incoming.tagger_scores AS s \
             JOIN incoming.pictures AS theirs ON theirs.id = s.picture_id \
             JOIN main.pictures AS mine ON mine.hash = theirs.hash \
             WHERE mine.hash NOT IN (SELECT hash FROM temp.settled)",
        )?;
        let mut rows = theirs.query([])?;
        while let Some(row) = rows.next()? {
            let picture: PictureId = row.get(0)?;
            let mut scores: Vec<Kept> = unpack(&row.get::<_, Vec<u8>>(1)?)?
                .into_iter()
                .filter_map(|kept| {
                    Some(Kept {
                        word: *words.get(&kept.word)?,
                        score: kept.score,
                    })
                })
                .collect();
            scores.sort_unstable_by_key(|kept| kept.word);
            self.run(
                "INSERT INTO main.tagger_scores (picture_id, scores) VALUES (?1, ?2) \
                 ON CONFLICT (picture_id) DO UPDATE SET scores = ?2",
                params![picture, pack(&scores)],
            )?;
        }

        db.execute(
            "UPDATE main.autotags SET unsure = (\
                 SELECT count(*) FROM main.picture_tags AS t \
                 WHERE t.picture_id = autotags.picture_id \
                     AND t.unsure AND NOT t.removed AND t.source LIKE 'tagger:%') \
             WHERE picture_id IN (\
                 SELECT mine.id FROM incoming.pictures AS theirs \
                 JOIN main.pictures AS mine ON mine.hash = theirs.hash)",
            [],
        )?;
        Ok(())
    }

    /// The part of [`Self::merge_attached`] that is large: every tag on every
    /// picture. What is here stays, unless the other has it from a higher
    /// source, or took off by hand what a tagger gave here. Automatic tags do
    /// not come to the pictures in `temp.settled`. Needs `temp.tag_map`.
    fn merge_taggings(&self) -> Result<()> {
        let db = self.connection();
        // Two of their tags can be one here: then the one that is on has to go
        // first, and everything is sorted for it. Otherwise it goes in the
        // order it is kept in, which is much faster.
        let two_in_one: bool = db.query_row(
            "SELECT count(*) > count(DISTINCT ours) FROM temp.tag_map",
            [],
            |row| row.get(0),
        )?;
        let order = if two_in_one {
            "ORDER BY t.removed, t.source <> 'hand', t.source <> 'import'"
        } else {
            ""
        };
        // With nothing here yet, the indexes are quicker to make afterwards.
        let empty: bool = db.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM main.picture_tags)",
            [],
            |row| row.get(0),
        )?;
        let mut indexes: Vec<(String, String)> = Vec::new();
        if empty {
            indexes = db
                .prepare(
                    "SELECT name, sql FROM main.sqlite_schema \
                     WHERE type = 'index' AND tbl_name = 'picture_tags' AND sql IS NOT NULL",
                )?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
        }
        for (name, _) in &indexes {
            db.execute_batch(&format!("DROP INDEX main.{name}"))?;
        }
        let settled: bool =
            db.query_row("SELECT EXISTS (SELECT 1 FROM temp.settled)", [], |row| {
                row.get(0)
            })?;
        let not_settled = if settled {
            "NOT (t.source LIKE 'tagger:%' AND NOT t.removed \
                 AND mine.hash IN (SELECT hash FROM temp.settled))"
        } else {
            "true"
        };
        // `CROSS JOIN` keeps SQLite to going through this library's pictures
        // in order.
        let merge = format!(
            "INSERT INTO main.picture_tags \
                 (picture_id, tag_id, source, confidence, removed, unsure) \
             SELECT mine.id, tag_map.ours, t.source, t.confidence, t.removed, t.unsure \
             FROM main.pictures AS mine \
             CROSS JOIN incoming.pictures AS theirs ON theirs.hash = mine.hash \
             CROSS JOIN incoming.picture_tags AS t ON t.picture_id = theirs.id \
             CROSS JOIN temp.tag_map ON tag_map.theirs = t.tag_id \
             WHERE {not_settled} {order} \
             ON CONFLICT (picture_id, tag_id) DO UPDATE SET \
                 source = excluded.source, confidence = excluded.confidence, \
                 removed = excluded.removed, unsure = excluded.unsure \
             WHERE NOT removed AND CASE WHEN excluded.removed \
                 THEN source LIKE 'tagger:%' \
                 ELSE CASE excluded.source WHEN 'hand' THEN 2 WHEN 'import' THEN 1 ELSE 0 END \
                     > CASE source WHEN 'hand' THEN 2 WHEN 'import' THEN 1 ELSE 0 END \
                 END"
        );
        db.execute(&merge, [])?;
        for (_, sql) in &indexes {
            db.execute_batch(sql)?;
        }
        Ok(())
    }

    /// Records, on another library's word, that the file at `path` in `folder`
    /// holds `picture`. The file is read at the next look to make sure. One
    /// already recorded is left as it is.
    pub fn record_unverified(
        &self,
        folder: FolderId,
        path: &RelativePath,
        picture: PictureId,
    ) -> Result<()> {
        self.connection()
            .prepare_cached(
                "INSERT INTO files (folder_id, path, picture_id, modified) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT (folder_id, path) DO NOTHING",
            )?
            .execute(params![folder, path, picture, UNVERIFIED])?;
        Ok(())
    }

    /// Replaces the folders and their files, in a copy of a library that is
    /// being exported with its pictures. A folder's path is kept as it is
    /// given: it is relative to the exported file.
    pub fn replace_folders(&self, folders: &[ExportedFolder]) -> Result<()> {
        let db = self.connection();
        db.execute("DELETE FROM folders", [])?;
        for ExportedFolder {
            path,
            tag_new,
            watch,
            files,
        } in folders
        {
            db.execute(
                "INSERT INTO folders (path, tag_new, watch) VALUES (?1, ?2, ?3)",
                params![to_value(path.as_ref()), tag_new, watch],
            )?;
            let folder = FolderId(db.last_insert_rowid());
            for file in files {
                self.record_file(folder, &file.path, file.picture, file.modified)?;
            }
        }
        Ok(())
    }
}

fn not_a_database(error: Error) -> Error {
    match &error {
        Error::Database(rusqlite::Error::SqliteFailure(failure, _))
            if failure.code == ErrorCode::NotADatabase =>
        {
            Error::NotALibrary
        }
        _ => error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn a_library_from_an_older_version_is_upgraded_and_then_merged() {
        let dir = TempDir::new("portable-older");
        let [theirs, ours] = ["theirs.db", "ours.db"].map(|name| dir.path().join(name));
        let now = schema::MIGRATIONS;
        let next = [now, &["ALTER TABLE tags ADD COLUMN note"]].concat();

        let mut older = Library::open_with(&theirs, now).unwrap();
        older
            .edit(|edit| edit.tag_for("kept", Category::General))
            .unwrap();
        older.close_as_one_file().unwrap();
        Library::open_existing_with(&theirs, &next)
            .unwrap()
            .close_as_one_file()
            .unwrap();
        let version: u32 = Connection::open(&theirs)
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version as usize, next.len());

        let mut library = Library::open_with(&ours, &next).unwrap();
        let (merged, ()) = library.merge(&theirs, |_| Ok(())).unwrap();
        assert_eq!(merged.new_tags, 1);
    }

    #[test]
    fn two_of_their_tags_can_be_one_here() {
        use super::super::{ContentHash, Kind, NewPicture, Records, Source};

        let dir = TempDir::new("portable-two-in-one");
        let [theirs, ours, empty] =
            ["theirs.db", "ours.db", "empty.db"].map(|name| dir.path().join(name));
        let picture = NewPicture {
            hash: ContentHash::of(b"one"),
            size: 3,
            width: 1,
            height: 1,
            kind: Kind::Png,
            duration: None,
            added: None,
        };
        let mut other = Library::open(&theirs).unwrap();
        other
            .edit(|edit| {
                let id = edit.add_picture(&picture)?;
                // Taken off under one name, and on under the other.
                let off = edit.tag_for("kitty", Category::General)?;
                edit.add_tag(id, off, &Source::Hand, 1.0)?;
                edit.remove_tag(id, off)?;
                let on = edit.tag_for("cat", Category::General)?;
                edit.add_tag(id, on, &Source::Hand, 1.0)
            })
            .unwrap();
        other.close_as_one_file().unwrap();

        let mut library = Library::open(&ours).unwrap();
        library
            .edit(|edit| {
                let cat = edit.tag_for("feline", Category::General)?;
                edit.add_alias("cat", cat)?;
                edit.add_alias("kitty", cat)
            })
            .unwrap();
        library.merge(&theirs, |_| Ok(())).unwrap();
        let id = library.picture_by_hash(picture.hash).unwrap().unwrap().id;
        let tags = library.tags_of(id).unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].tag.name, "feline");

        // The index by tag is there again after filling an empty library.
        let mut library = Library::open(&empty).unwrap();
        library.merge(&theirs, |_| Ok(())).unwrap();
        let indexed: bool = library
            .db
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'picture_tags_by_tag')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(indexed);
    }

    #[test]
    fn saved_searches_are_combined_and_one_of_the_same_name_stays() {
        use super::super::Records;

        let dir = TempDir::new("portable-searches");
        let [theirs, ours] = ["theirs.db", "ours.db"].map(|name| dir.path().join(name));
        let mut other = Library::open(&theirs).unwrap();
        other
            .edit(|edit| {
                edit.save_search("Cats", "cat")?;
                edit.save_search("Wide", "ratio:16:9")
            })
            .unwrap();
        other.close_as_one_file().unwrap();

        let mut library = Library::open(&ours).unwrap();
        library
            .edit(|edit| edit.save_search("Cats", "cat -dog"))
            .unwrap();
        library.merge(&theirs, |_| Ok(())).unwrap();
        let searches = library.saved_searches().unwrap();
        let searches: Vec<_> = searches
            .iter()
            .map(|saved| (saved.name.as_str(), saved.search.as_str()))
            .collect();
        assert_eq!(searches, [("Cats", "cat -dog"), ("Wide", "ratio:16:9")]);
    }

    #[test]
    fn an_import_does_not_bring_a_deleted_tag_back_on_a_taggers_word() {
        use super::super::{ContentHash, Kind, NewPicture, Records, Source};

        let dir = TempDir::new("portable-deleted");
        let [theirs, ours] = ["theirs.db", "ours.db"].map(|name| dir.path().join(name));
        let picture = NewPicture {
            hash: ContentHash::of(b"one"),
            size: 3,
            width: 1,
            height: 1,
            kind: Kind::Png,
            duration: None,
            added: None,
        };
        let tagger = Source::Tagger("wd".to_owned());
        let mut other = Library::open(&theirs).unwrap();
        other
            .edit(|edit| {
                let id = edit.add_picture(&picture)?;
                for (name, source) in [
                    ("auto", &tagger),
                    ("mine", &Source::Hand),
                    ("aliased", &tagger),
                ] {
                    let tag = edit.tag_for(name, Category::General)?;
                    edit.add_tag(id, tag, source, 1.0)?;
                }
                let dog = edit.tag_for("dog", Category::General)?;
                edit.add_alias("puppy", dog)?;
                edit.set_deleted("gone_there", true)
            })
            .unwrap();
        other.close_as_one_file().unwrap();

        let mut library = Library::open(&ours).unwrap();
        library
            .edit(|edit| {
                for name in ["auto", "mine", "puppy"] {
                    edit.set_deleted(name, true)?;
                }
                Ok(())
            })
            .unwrap();
        library.merge(&theirs, |_| Ok(())).unwrap();
        let id = library.picture_by_hash(picture.hash).unwrap().unwrap().id;
        let names: Vec<String> = library
            .tags_of(id)
            .unwrap()
            .into_iter()
            .map(|on| on.tag.name)
            .collect();
        assert_eq!(names, ["aliased", "mine"]);
        assert_eq!(library.tag_named("auto").unwrap(), None);
        // What someone uses there is no longer deleted here.
        assert!(library.is_deleted_name("auto").unwrap());
        assert!(!library.is_deleted_name("mine").unwrap());
        assert!(!library.is_deleted_name("puppy").unwrap());
        // And what was deleted there now is here.
        assert!(library.is_deleted_name("gone_there").unwrap());
    }

    #[test]
    fn what_is_kept_of_deleted_tags_travels() {
        use super::super::{
            ContentHash, DeletedImplication, DeletedRecord, Kind, NewPicture, Records, Source,
            Tagging,
        };

        let dir = TempDir::new("portable-records");
        let [theirs, ours] = ["theirs.db", "ours.db"].map(|name| dir.path().join(name));
        let picture = |content: &[u8]| NewPicture {
            hash: ContentHash::of(content),
            size: 3,
            width: 1,
            height: 1,
            kind: Kind::Png,
            duration: None,
            added: None,
        };
        let tagging = Tagging {
            source: Source::Hand,
            confidence: 1.0,
            removed: false,
            unsure: false,
        };
        let mut other = Library::open(&theirs).unwrap();
        other
            .edit(|edit| {
                let id = edit.add_picture(&picture(b"one"))?;
                for name in ["cat", "used_here"] {
                    edit.add_deleted_record(&DeletedRecord {
                        tag: Some(super::TagId(7)),
                        name: name.to_owned(),
                        category: Category::Artist,
                        aliases: vec![format!("{name}_too")],
                        implications: vec![DeletedImplication {
                            other: Some(super::TagId(8)),
                            name: "animal".to_owned(),
                            implies: true,
                        }],
                        taggings: vec![(id, tagging.clone())],
                    })?;
                    edit.set_deleted(name, true)?;
                }
                Ok(())
            })
            .unwrap();
        other.close_as_one_file().unwrap();

        let mut library = Library::open(&ours).unwrap();
        let id = library
            .edit(|edit| {
                // So that the pictures are numbered differently here.
                edit.add_picture(&picture(b"two"))?;
                edit.tag_for("used_here", Category::General)?;
                edit.add_picture(&picture(b"one"))
            })
            .unwrap();
        // Twice, to the same effect.
        for _ in 0..2 {
            library.merge(&theirs, |_| Ok(())).unwrap();
        }
        let listed = library.deleted_tags().unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0].name, "cat");
        assert_eq!(listed[0].pictures, 1);
        let records = library.deleted_records_named("cat").unwrap();
        assert_eq!(records.len(), 1);
        let record = library.deleted_record(records[0]).unwrap().unwrap();
        assert_eq!(record.tag, None);
        assert_eq!(record.aliases, ["cat_too"]);
        assert_eq!(record.implications[0].other, None);
        assert_eq!(record.taggings, [(id, tagging.clone())]);
    }

    #[test]
    fn a_merge_that_fails_changes_nothing() {
        let dir = TempDir::new("portable-fails");
        let [theirs, ours] = ["theirs.db", "ours.db"].map(|name| dir.path().join(name));
        let mut other = Library::open(&theirs).unwrap();
        other
            .edit(|edit| edit.tag_for("theirs", Category::General))
            .unwrap();
        other.close_as_one_file().unwrap();
        let mut library = Library::open(&ours).unwrap();
        let failed = library.merge(&theirs, |_| -> Result<()> {
            Err(Error::Refused("no".to_owned()))
        });
        assert!(failed.is_err());
        assert_eq!(super::super::Records::tags(&library).unwrap(), []);
        // And the file is let go of, to try again.
        library.merge(&theirs, |_| Ok(())).unwrap();
    }
}
