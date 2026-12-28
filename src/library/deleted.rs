//! What deleted tags were, so that they can be listed and put back.
//!
//! Which names taggers leave out is kept apart from this: see
//! [`Edit::set_deleted`].

use rusqlite::{Connection, params};

use super::{Category, Edit, PictureId, Result, TagId, Tagging};

/// A tag as it was when it was deleted.
#[derive(Clone, Debug, PartialEq)]
pub struct DeletedRecord {
    /// The number the tag had, to have it again. `None` if it was deleted in
    /// another library.
    pub tag: Option<TagId>,
    pub name: String,
    pub category: Category,
    pub aliases: Vec<String>,
    pub implications: Vec<DeletedImplication>,
    /// What each picture recorded about it, also that it was taken off.
    pub taggings: Vec<(PictureId, Tagging)>,
}

/// An implication that a deleted tag was one end of.
#[derive(Clone, Debug, PartialEq)]
pub struct DeletedImplication {
    /// The other end: its number, if that is known here, and its name.
    pub other: Option<TagId>,
    pub name: String,
    /// Whether the deleted tag implied the other, rather than the other way.
    pub implies: bool,
}

/// A line of the list of deleted tags.
#[derive(Clone, Debug, PartialEq)]
pub struct DeletedTag {
    pub name: String,
    /// `None` if only the name was kept, as for a tag deleted by an older
    /// version of the app.
    pub category: Option<Category>,
    pub aliases: Vec<String>,
    /// How many pictures would get it back.
    pub pictures: usize,
    /// A tag is called this now, so restoring adds to it.
    pub in_use: bool,
}

/// The records and, after them, the names that none of them explains.
const LIST: &str = "
    SELECT d.name, d.category,
        (SELECT count(DISTINCT t.picture_id) FROM deleted_taggings AS t
            JOIN deleted_records AS r ON r.id = t.record_id
            WHERE r.name = d.name AND NOT t.removed),
        EXISTS (SELECT 1 FROM tags WHERE tags.name = d.name),
        d.id
    FROM deleted_records AS d
    WHERE d.id = (SELECT max(id) FROM deleted_records AS r WHERE r.name = d.name)
    UNION ALL
    SELECT n.name, NULL, 0, 0, 0 FROM deleted_tags AS n
    WHERE NOT EXISTS (SELECT 1 FROM deleted_records AS r WHERE r.name = n.name)
        AND NOT EXISTS (SELECT 1 FROM deleted_aliases AS a WHERE a.name = n.name)
    ORDER BY 5 DESC, 1";

/// Every deleted tag, one line for each name, the latest first.
pub(super) fn list(db: &Connection) -> Result<Vec<DeletedTag>> {
    let mut aliases = db.prepare_cached(
        "SELECT DISTINCT a.name FROM deleted_aliases AS a \
         JOIN deleted_records AS r ON r.id = a.record_id WHERE r.name = ?1 ORDER BY a.name",
    )?;
    let mut statement = db.prepare_cached(LIST)?;
    let mut rows = statement.query([])?;
    let mut list = Vec::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        list.push(DeletedTag {
            category: row.get(1)?,
            aliases: aliases
                .query_map([&name], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?,
            pictures: row.get::<_, i64>(2)? as usize,
            in_use: row.get(3)?,
            name,
        });
    }
    Ok(list)
}

/// The record numbered `id`, if there is one.
pub(super) fn record(db: &Connection, id: i64) -> Result<Option<DeletedRecord>> {
    let mut statement =
        db.prepare_cached("SELECT tag_id, name, category FROM deleted_records WHERE id = ?1")?;
    let mut rows = statement.query([id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let (tag, name, category) = (row.get(0)?, row.get(1)?, row.get(2)?);
    let aliases = db
        .prepare_cached("SELECT name FROM deleted_aliases WHERE record_id = ?1 ORDER BY name")?
        .query_map([id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let implications = db
        .prepare_cached(
            "SELECT other_id, other, implies FROM deleted_implications \
             WHERE record_id = ?1 ORDER BY other, implies",
        )?
        .query_map([id], |row| {
            Ok(DeletedImplication {
                other: row.get(0)?,
                name: row.get(1)?,
                implies: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let taggings = db
        .prepare_cached(
            "SELECT picture_id, source, confidence, removed, unsure FROM deleted_taggings \
             WHERE record_id = ?1 ORDER BY picture_id",
        )?
        .query_map([id], |row| {
            let tagging = Tagging {
                source: row.get(1)?,
                confidence: row.get(2)?,
                removed: row.get(3)?,
                unsure: row.get(4)?,
            };
            Ok((row.get(0)?, tagging))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(DeletedRecord {
        tag,
        name,
        category,
        aliases,
        implications,
        taggings,
    }))
}

impl Edit<'_> {
    /// Keeps a new record of a deleted tag, and returns its number. Numbers are
    /// never used again.
    pub fn add_deleted_record(&self, record: &DeletedRecord) -> Result<i64> {
        self.run(
            "INSERT INTO deleted_records (tag_id, name, category) VALUES (?1, ?2, ?3)",
            params![record.tag, record.name, record.category],
        )?;
        let id = self.connection().last_insert_rowid();
        self.fill_deleted_record(id, record)?;
        Ok(id)
    }

    /// Makes the record numbered `id` what `to` says, or drops it.
    pub fn put_deleted_record(&self, id: i64, to: Option<&DeletedRecord>) -> Result<()> {
        // What hangs off it goes with it.
        self.run("DELETE FROM deleted_records WHERE id = ?1", [id])?;
        let Some(record) = to else {
            return Ok(());
        };
        self.run(
            "INSERT INTO deleted_records (id, tag_id, name, category) VALUES (?1, ?2, ?3, ?4)",
            params![id, record.tag, record.name, record.category],
        )?;
        self.fill_deleted_record(id, record)
    }

    fn fill_deleted_record(&self, id: i64, record: &DeletedRecord) -> Result<()> {
        for alias in &record.aliases {
            self.run(
                "INSERT INTO deleted_aliases (record_id, name) VALUES (?1, ?2) \
                 ON CONFLICT DO NOTHING",
                params![id, alias],
            )?;
        }
        for implication in &record.implications {
            self.run(
                "INSERT INTO deleted_implications (record_id, other_id, other, implies) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
                params![id, implication.other, implication.name, implication.implies],
            )?;
        }
        for (picture, tagging) in &record.taggings {
            self.run(
                "INSERT INTO deleted_taggings \
                     (record_id, picture_id, source, confidence, removed, unsure) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id,
                    picture,
                    tagging.source,
                    tagging.confidence,
                    tagging.removed,
                    tagging.unsure
                ],
            )?;
        }
        Ok(())
    }
}
