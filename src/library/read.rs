//! Reading what the library holds.

use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Params, Row, params};

use super::deleted::{self, DeletedRecord, DeletedTag};
use super::merged::{self, MergeRecord, MergedName, Scored};
use super::path::from_value;
use super::{
    Alias, Automatic, ContentHash, Edit, FileRecord, Folder, FolderId, Implication, Library,
    Picture, PictureId, PictureTag, RelativePath, Result, SavedSearch, Tag, TagId, TaggedBy,
    TaggerId, Tagging, tag_name,
};

mod sealed {
    pub trait Database {
        fn database(&self) -> &rusqlite::Connection;
    }
}

impl sealed::Database for Library {
    fn database(&self) -> &Connection {
        &self.db
    }
}

impl sealed::Database for Edit<'_> {
    fn database(&self) -> &Connection {
        self.connection()
    }
}

impl Records for Library {}
impl Records for Edit<'_> {}

/// Selects the columns [`picture`] reads.
const PICTURES: &str = "SELECT id, hash, size, width, height, kind, duration_ms, added, \
                        rating, rating_by, stars, favorite FROM pictures";
/// Selects the columns [`file`] reads.
const FILES: &str = "SELECT folder_id, path, picture_id, size, modified, missing \
                     FROM files JOIN pictures ON id = picture_id";
const TAGS: &str = "SELECT id, name, category FROM tags";

/// What can be read, from a [`Library`] or an [`Edit`].
pub trait Records: sealed::Database {
    fn folders(&self) -> Result<Vec<Folder>> {
        all(
            self.database(),
            "SELECT id, path FROM folders ORDER BY id",
            [],
            |row| {
                Ok(Folder {
                    id: row.get(0)?,
                    path: PathBuf::from(from_value(row.get_ref(1)?)?),
                })
            },
        )
    }

    /// Every file, ordered by folder and path.
    fn files(&self) -> Result<Vec<FileRecord>> {
        let query = format!("{FILES} ORDER BY folder_id, path");
        all(self.database(), &query, [], file)
    }

    fn files_in(&self, folder: FolderId) -> Result<Vec<FileRecord>> {
        let query = format!("{FILES} WHERE folder_id = ?1 ORDER BY path");
        all(self.database(), &query, [folder], file)
    }

    /// The picture in the file at `path` in `folder`, if it has been recorded.
    fn picture_at(&self, folder: FolderId, path: &RelativePath) -> Result<Option<PictureId>> {
        let query = "SELECT picture_id FROM files WHERE folder_id = ?1 AND path = ?2";
        one(self.database(), query, params![folder, path], |row| {
            row.get(0)
        })
    }

    /// The files with this picture's contents.
    fn files_of(&self, id: PictureId) -> Result<Vec<FileRecord>> {
        let query = format!("{FILES} WHERE picture_id = ?1 ORDER BY folder_id, path");
        all(self.database(), &query, [id], file)
    }

    fn pictures(&self) -> Result<Vec<Picture>> {
        let query = format!("{PICTURES} ORDER BY id");
        all(self.database(), &query, [], picture)
    }

    fn picture(&self, id: PictureId) -> Result<Option<Picture>> {
        let query = format!("{PICTURES} WHERE id = ?1");
        one(self.database(), &query, [id], picture)
    }

    fn picture_by_hash(&self, hash: ContentHash) -> Result<Option<Picture>> {
        let query = format!("{PICTURES} WHERE hash = ?1");
        one(self.database(), &query, [hash], picture)
    }

    /// What taggers and the user have had to say about a picture's automatic
    /// tags. `None` if nothing.
    fn automatic(&self, picture: PictureId) -> Result<Option<Automatic>> {
        let query = "SELECT taggers.name, version, tagged, unsure, removed, again \
                     FROM autotags LEFT JOIN taggers ON taggers.id = tagger_id \
                     WHERE picture_id = ?1";
        one(self.database(), query, [picture], |row| {
            let by = match row.get::<_, Option<String>>(0)? {
                Some(tagger) => Some(TaggedBy {
                    tagger,
                    version: row.get(1)?,
                    when: row.get(2)?,
                }),
                None => None,
            };
            Ok(Automatic {
                by,
                unsure: row.get(3)?,
                removed: row.get(4)?,
                again: row.get(5)?,
            })
        })
    }

    /// Every tagger that has looked at a picture here, also one whose tags
    /// have all gone since.
    fn taggers(&self) -> Result<Vec<(TaggerId, String)>> {
        let query = "SELECT id, name FROM taggers ORDER BY id";
        all(self.database(), query, [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
    }

    /// Every picture that a tagger has looked at, in order. One small record
    /// for each, so that search stays quick to start.
    fn tagger_looks(&self) -> Result<Vec<(PictureId, TaggerLook)>> {
        let query = "SELECT picture_id, tagger_id, tagged, unsure FROM autotags \
                     WHERE tagger_id IS NOT NULL ORDER BY picture_id";
        all(self.database(), query, [], |row| {
            Ok((row.get(0)?, tagger_look(row)?))
        })
    }

    /// [`Self::tagger_looks`], of one picture.
    fn tagger_look(&self, picture: PictureId) -> Result<Option<TaggerLook>> {
        let query = "SELECT picture_id, tagger_id, tagged, unsure FROM autotags \
                     WHERE picture_id = ?1 AND tagger_id IS NOT NULL";
        one(self.database(), query, [picture], tagger_look)
    }

    /// The pictures that no tagger has looked at and that have a file, in
    /// `folders` or with `None` anywhere. Not those the user wants left alone,
    /// nor those that cannot be read.
    fn not_looked_at(&self, folders: Option<&[FolderId]>) -> Result<Vec<PictureId>> {
        let query = format!(
            "SELECT id FROM pictures WHERE NOT EXISTS (\
                 SELECT 1 FROM autotags WHERE picture_id = pictures.id \
                 AND (tagger_id IS NOT NULL OR removed OR unreadable)) \
             AND {} ORDER BY id",
            has_file("pictures.id", folders)
        );
        all(self.database(), &query, [], |row| row.get(0))
    }

    /// The pictures still marked to be tagged again that have a file, in
    /// `folders` or with `None` anywhere. See [`Edit::tag_again`].
    fn left_to_tag_again(&self, folders: Option<&[FolderId]>) -> Result<Vec<PictureId>> {
        let query = format!(
            "SELECT picture_id FROM autotags WHERE again AND NOT removed AND {} \
             ORDER BY picture_id",
            has_file("autotags.picture_id", folders)
        );
        all(self.database(), &query, [], |row| row.get(0))
    }

    /// The folders with "Tag new pictures automatically" on.
    fn tagged_folders(&self) -> Result<Vec<FolderId>> {
        let query = "SELECT id FROM folders WHERE tag_new ORDER BY id";
        all(self.database(), query, [], |row| row.get(0))
    }

    /// The folders with "Watch this folder for new pictures" on.
    fn watched_folders(&self) -> Result<Vec<FolderId>> {
        let query = "SELECT id FROM folders WHERE watch ORDER BY id";
        all(self.database(), query, [], |row| row.get(0))
    }

    /// The queue of [`super::queue`](crate::library): those the user asked for
    /// first, then the rest, the oldest first.
    fn waiting_for_tagger(&self) -> Result<Vec<Waiting>> {
        let query = format!(
            "SELECT picture_id, asked FROM autotags WHERE {} ORDER BY asked DESC, picture_id",
            waiting(&self.tagged_folders()?)
        );
        all(self.database(), &query, [], |row| {
            Ok(Waiting {
                picture: row.get(0)?,
                asked: row.get(1)?,
            })
        })
    }

    /// How far the background tagging has got.
    fn tagging_run(&self) -> Result<TaggingRun> {
        let query = "SELECT done, retagging FROM tagging_run";
        let run = one(self.database(), query, [], |row| {
            Ok(TaggingRun {
                done: row.get::<_, i64>(0)? as usize,
                retagging: row.get(1)?,
            })
        })?;
        Ok(run.unwrap_or_default())
    }

    /// By name, without regard to case.
    fn saved_searches(&self) -> Result<Vec<SavedSearch>> {
        let query = "SELECT name, search FROM saved_searches ORDER BY name COLLATE NOCASE, name";
        all(self.database(), query, [], |row| {
            Ok(SavedSearch {
                name: row.get(0)?,
                search: row.get(1)?,
            })
        })
    }

    fn tags(&self) -> Result<Vec<Tag>> {
        let query = format!("{TAGS} ORDER BY name");
        all(self.database(), &query, [], tag)
    }

    fn tag(&self, id: TagId) -> Result<Option<Tag>> {
        let query = format!("{TAGS} WHERE id = ?1");
        one(self.database(), &query, [id], tag)
    }

    /// The tag called `name`, or that `name` is an alias of. The name is taken
    /// as typed.
    fn tag_named(&self, name: &str) -> Result<Option<Tag>> {
        let Some(name) = tag_name(name) else {
            return Ok(None);
        };
        // A tag's own name comes before an alias.
        let query = "SELECT id, name, category, 0 AS rank FROM tags WHERE name = ?1 \
                     UNION ALL \
                     SELECT id, tags.name, category, 1 FROM aliases JOIN tags ON id = tag_id \
                     WHERE aliases.name = ?1 \
                     ORDER BY rank LIMIT 1";
        one(self.database(), query, [name], tag)
    }

    /// The tag whose own name is `name`, aliases aside.
    fn tag_exactly(&self, name: &str) -> Result<Option<Tag>> {
        let query = format!("{TAGS} WHERE name = ?1");
        one(self.database(), &query, [name], tag)
    }

    /// The tag that the alias `name` stands for.
    fn alias_target(&self, name: &str) -> Result<Option<TagId>> {
        let query = "SELECT tag_id FROM aliases WHERE name = ?1";
        one(self.database(), query, [name], |row| row.get(0))
    }

    /// Whether taggers are to leave `name` out, because a tag called that was
    /// deleted. See [`Edit::set_deleted`](super::Edit::set_deleted).
    fn is_deleted_name(&self, name: &str) -> Result<bool> {
        let Some(name) = tag_name(name) else {
            return Ok(false);
        };
        let query = "SELECT 1 FROM deleted_tags WHERE name = ?1";
        Ok(one(self.database(), query, [name], |_| Ok(()))?.is_some())
    }

    /// The deleted tags, the latest first.
    fn deleted_tags(&self) -> Result<Vec<DeletedTag>> {
        deleted::list(self.database())
    }

    /// The numbers of the records kept of deleted tags called `name`, the
    /// oldest first.
    fn deleted_records_named(&self, name: &str) -> Result<Vec<i64>> {
        let query = "SELECT id FROM deleted_records WHERE name = ?1 ORDER BY id";
        all(self.database(), query, [name], |row| row.get(0))
    }

    /// The number of the latest record of the deleted tag that was numbered
    /// `tag`, or else of one called `name`.
    fn deleted_record_of(&self, tag: Option<TagId>, name: &str) -> Result<Option<i64>> {
        let query = "SELECT id FROM deleted_records WHERE tag_id = ?1 OR name = ?2 \
                     ORDER BY tag_id IS ?1 DESC, id DESC LIMIT 1";
        one(self.database(), query, params![tag, name], |row| row.get(0))
    }

    fn deleted_record(&self, id: i64) -> Result<Option<DeletedRecord>> {
        deleted::record(self.database(), id)
    }

    /// The names that were merged into other tags, or may have been: see
    /// [`MergedName`].
    fn merged_names(&self) -> Result<Vec<MergedName>> {
        merged::list(self.database())
    }

    /// The numbers of the records kept of merged tags called `name`, the oldest
    /// first.
    fn merge_records_named(&self, name: &str) -> Result<Vec<i64>> {
        let query = "SELECT id FROM merge_records WHERE name = ?1 ORDER BY id";
        all(self.database(), query, [name], |row| row.get(0))
    }

    /// The numbers of the records of merged tags that had `name` as an alias,
    /// the oldest first.
    fn merge_records_with_alias(&self, name: &str) -> Result<Vec<i64>> {
        let query = "SELECT record_id FROM merge_aliases WHERE name = ?1 ORDER BY record_id";
        all(self.database(), query, [name], |row| row.get(0))
    }

    /// The merges recorded after the one numbered `id`, in their order: the
    /// number of each, of the tag it merged, and of the one that was kept.
    fn merges_after(&self, id: i64) -> Result<Vec<(i64, TagId, TagId)>> {
        let query = "SELECT id, tag_id, into_id FROM merge_records WHERE id > ?1 ORDER BY id";
        all(self.database(), query, [id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
    }

    fn merge_record(&self, id: i64) -> Result<Option<MergeRecord>> {
        merged::record(self.database(), id)
    }

    /// Whether the alias `name` was there before merges were recorded.
    fn is_merged_before(&self, name: &str) -> Result<bool> {
        let query = "SELECT 1 FROM merged_before WHERE name = ?1";
        Ok(one(self.database(), query, [name], |_| Ok(()))?.is_some())
    }

    /// What the last tagger to look at each picture scored for some names. See
    /// [`Scored`].
    fn scored_as(
        &self,
        old: &HashSet<String>,
        kept: &HashSet<String>,
        also: &HashSet<PictureId>,
    ) -> Result<Scored> {
        merged::scored_as(self.database(), old, kept, also)
    }

    /// The other names of a tag.
    fn aliases_of(&self, tag: TagId) -> Result<Vec<String>> {
        let query = "SELECT name FROM aliases WHERE tag_id = ?1 ORDER BY name";
        all(self.database(), query, [tag], |row| row.get(0))
    }

    /// The implications that `tag` is either end of.
    fn implications_of(&self, tag: TagId) -> Result<Vec<Implication>> {
        let query = "SELECT tag_id, implies_id FROM implications \
                     WHERE tag_id = ?1 OR implies_id = ?1 ORDER BY tag_id, implies_id";
        all(self.database(), query, [tag], |row| {
            Ok(Implication {
                tag: row.get(0)?,
                implies: row.get(1)?,
            })
        })
    }

    /// What every picture records about a tag, also that it was removed.
    fn taggings_with(&self, tag: TagId) -> Result<Vec<(PictureId, Tagging)>> {
        let query = "SELECT picture_id, source, confidence, removed, unsure FROM picture_tags \
                     WHERE tag_id = ?1 ORDER BY picture_id";
        all(self.database(), query, [tag], |row| {
            let tagging = Tagging {
                source: row.get(1)?,
                confidence: row.get(2)?,
                removed: row.get(3)?,
                unsure: row.get(4)?,
            };
            Ok((row.get(0)?, tagging))
        })
    }

    /// How many pictures have the tag.
    fn tag_count(&self, tag: TagId) -> Result<usize> {
        let query = "SELECT count(*) FROM picture_tags WHERE tag_id = ?1 AND NOT removed";
        let count = one(self.database(), query, [tag], |row| row.get::<_, i64>(0))?;
        Ok(count.unwrap_or(0) as usize)
    }

    /// Whether nothing refers to the tag: no picture, not even one it was
    /// taken off, and no alias or implication.
    fn tag_unused(&self, tag: TagId) -> Result<bool> {
        let query = "SELECT 1 WHERE \
                     EXISTS (SELECT 1 FROM picture_tags WHERE tag_id = ?1) \
                     OR EXISTS (SELECT 1 FROM aliases WHERE tag_id = ?1) \
                     OR EXISTS (SELECT 1 FROM implications \
                                WHERE tag_id = ?1 OR implies_id = ?1)";
        Ok(one(self.database(), query, [tag], |_| Ok(()))?.is_none())
    }

    /// The tags a picture has, by name.
    fn tags_of(&self, id: PictureId) -> Result<Vec<PictureTag>> {
        let query = "SELECT id, name, category, source, confidence \
                     FROM picture_tags JOIN tags ON id = tag_id \
                     WHERE picture_id = ?1 AND NOT removed ORDER BY name";
        all(self.database(), query, [id], |row| {
            Ok(PictureTag {
                tag: tag(row)?,
                source: row.get(3)?,
                confidence: row.get(4)?,
            })
        })
    }

    /// What is recorded about `tag` on `picture`, including that it was removed.
    fn tagging(&self, picture: PictureId, tag: TagId) -> Result<Option<Tagging>> {
        let query = "SELECT source, confidence, removed, unsure FROM picture_tags \
                     WHERE picture_id = ?1 AND tag_id = ?2";
        one(self.database(), query, params![picture, tag], |row| {
            Ok(Tagging {
                source: row.get(0)?,
                confidence: row.get(1)?,
                removed: row.get(2)?,
                unsure: row.get(3)?,
            })
        })
    }

    /// Whether any picture has the tag.
    fn tag_in_use(&self, tag: TagId) -> Result<bool> {
        let query = "SELECT 1 FROM picture_tags WHERE tag_id = ?1 AND NOT removed LIMIT 1";
        Ok(one(self.database(), query, [tag], |_| Ok(()))?.is_some())
    }

    /// Calls `each` with every tag that the pictures numbered `pictures` have,
    /// ordered by picture. For building an index without holding them all
    /// twice.
    fn for_each_picture_tag(
        &self,
        pictures: RangeInclusive<i64>,
        mut each: impl FnMut(PictureId, TagId),
    ) -> Result<()> {
        let mut statement = self.database().prepare_cached(
            "SELECT picture_id, tag_id FROM picture_tags \
             WHERE picture_id BETWEEN ?1 AND ?2 AND NOT removed \
             ORDER BY picture_id, tag_id",
        )?;
        let mut rows = statement.query([pictures.start(), pictures.end()])?;
        while let Some(row) = rows.next()? {
            each(row.get(0)?, row.get(1)?);
        }
        Ok(())
    }

    fn aliases(&self) -> Result<Vec<Alias>> {
        let query = "SELECT name, tag_id FROM aliases ORDER BY name";
        all(self.database(), query, [], |row| {
            Ok(Alias {
                name: row.get(0)?,
                tag: row.get(1)?,
            })
        })
    }

    fn implications(&self) -> Result<Vec<Implication>> {
        let query = "SELECT tag_id, implies_id FROM implications ORDER BY tag_id, implies_id";
        all(self.database(), query, [], |row| {
            Ok(Implication {
                tag: row.get(0)?,
                implies: row.get(1)?,
            })
        })
    }
}

/// The last look a tagger had at a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaggerLook {
    pub tagger: TaggerId,
    /// Seconds since 1970.
    pub when: i64,
    /// How many of the picture's automatic tags only just passed.
    pub unsure: u32,
}

/// Reads the columns of [`Records::tagger_looks`] after the picture's.
fn tagger_look(row: &Row) -> rusqlite::Result<TaggerLook> {
    Ok(TaggerLook {
        tagger: row.get(1)?,
        when: row.get(2)?,
        unsure: row.get(3)?,
    })
}

/// A picture that waits for a tagger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub picture: PictureId,
    /// The user asked for it.
    pub asked: bool,
}

/// How far the background tagging has got.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaggingRun {
    /// Pictures got through so far.
    pub done: usize,
    pub retagging: bool,
}

/// The condition on a row of `autotags` for its picture to be in the queue,
/// when `tagged` are the folders that are on.
pub(super) fn waiting(tagged: &[FolderId]) -> String {
    format!(
        "again AND NOT removed AND NOT unreadable \
         AND CASE WHEN asked THEN {} ELSE {} END",
        has_file("autotags.picture_id", None),
        has_file("autotags.picture_id", Some(tagged))
    )
}

/// Whether the picture numbered `picture` has a file that is there, in
/// `folders` or with `None` in any. `picture` is a column and names its table,
/// or it would be taken for `files`' own.
pub(super) fn has_file(picture: &str, folders: Option<&[FolderId]>) -> String {
    let within = folders.map_or_else(String::new, |folders| {
        let ids: Vec<String> = folders.iter().map(|folder| folder.0.to_string()).collect();
        format!(" AND folder_id IN ({})", ids.join(", "))
    });
    format!(
        "EXISTS (SELECT 1 FROM files \
         WHERE files.picture_id = {picture} AND NOT missing{within})"
    )
}

fn all<T>(
    db: &Connection,
    query: &str,
    params: impl Params,
    read: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut statement = db.prepare_cached(query)?;
    let rows = statement.query_map(params, read)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn one<T>(
    db: &Connection,
    query: &str,
    params: impl Params,
    read: impl FnOnce(&Row) -> rusqlite::Result<T>,
) -> Result<Option<T>> {
    let mut statement = db.prepare_cached(query)?;
    Ok(statement.query_row(params, read).optional()?)
}

fn picture(row: &Row) -> rusqlite::Result<Picture> {
    let duration: Option<i64> = row.get(6)?;
    Ok(Picture {
        id: row.get(0)?,
        hash: row.get(1)?,
        size: row.get::<_, i64>(2)? as u64,
        width: row.get(3)?,
        height: row.get(4)?,
        kind: row.get(5)?,
        duration: duration.map(|ms| Duration::from_millis(ms as u64)),
        added: row.get(7)?,
        rating: row.get(8)?,
        rating_by: row.get(9)?,
        stars: row.get(10)?,
        favorite: row.get(11)?,
    })
}

fn file(row: &Row) -> rusqlite::Result<FileRecord> {
    Ok(FileRecord {
        folder: row.get(0)?,
        path: row.get(1)?,
        picture: row.get(2)?,
        size: row.get::<_, i64>(3)? as u64,
        modified: row.get(4)?,
        missing: row.get(5)?,
    })
}

fn tag(row: &Row) -> rusqlite::Result<Tag> {
    Ok(Tag {
        id: row.get(0)?,
        name: row.get(1)?,
        category: row.get(2)?,
    })
}
