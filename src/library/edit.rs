//! Changing what the library holds.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Params, Transaction, params};

use super::path::{location, to_value};
use super::{
    Category, Error, FolderId, NewPicture, PictureId, Rating, Records, RelativePath, Result,
    Source, TagId, Tagging, now, tag_name,
};

/// Changes being made as one. See [`super::Library::edit`].
///
/// Changes that a user can undo return what was there before.
pub struct Edit<'a>(Transaction<'a>);

impl<'a> Edit<'a> {
    pub(super) fn new(transaction: Transaction<'a>) -> Self {
        Self(transaction)
    }

    pub(super) fn connection(&self) -> &Connection {
        &self.0
    }

    pub(super) fn commit(self) -> Result<()> {
        Ok(self.0.commit()?)
    }

    /// Adds the folder at `path`, or finds it if it is already there.
    pub fn add_folder(&self, path: &Path) -> Result<FolderId> {
        let path = location(path)?;
        self.run(
            "INSERT INTO folders (path) VALUES (?1) ON CONFLICT (path) DO NOTHING",
            [to_value(&path)],
        )?;
        let id = self.0.query_row(
            "SELECT id FROM folders WHERE path = ?1",
            [to_value(&path)],
            |row| row.get(0),
        )?;
        Ok(id)
    }

    /// Records that a folder is now somewhere else. Its files and their tags
    /// stay as they are.
    pub fn move_folder(&self, folder: FolderId, to: &Path) -> Result<()> {
        let to = location(to)?;
        let taken: Option<FolderId> = self
            .0
            .query_row(
                "SELECT id FROM folders WHERE path = ?1",
                [to_value(&to)],
                |row| row.get(0),
            )
            .optional()?;
        if taken.is_some_and(|other| other != folder) {
            return refused("that folder is already in the library");
        }
        self.change_one(
            "UPDATE folders SET path = ?2 WHERE id = ?1",
            params![folder, to_value(&to)],
            "folder",
        )
    }

    /// Switches "Watch this folder for new pictures" of a folder.
    pub fn set_watch(&self, folder: FolderId, on: bool) -> Result<()> {
        self.change_one(
            "UPDATE folders SET watch = ?2 WHERE id = ?1",
            params![folder, on],
            "folder",
        )
    }

    /// Forgets a folder and where its files were. The pictures and their tags
    /// stay, and come back if the files are added again.
    pub fn remove_folder(&self, folder: FolderId) -> Result<()> {
        self.run("DELETE FROM folders WHERE id = ?1", [folder])?;
        Ok(())
    }

    /// Adds a picture, or finds the one with the same contents, whose record is
    /// left as it is.
    pub fn add_picture(&self, picture: &NewPicture) -> Result<PictureId> {
        self.run(
            "INSERT INTO pictures (hash, size, width, height, kind, duration_ms, added) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (hash) DO NOTHING",
            params![
                picture.hash,
                picture.size as i64,
                picture.width,
                picture.height,
                picture.kind,
                picture.duration.map(|length| length.as_millis() as i64),
                picture.added.unwrap_or_else(now),
            ],
        )?;
        let id = self
            .0
            .prepare_cached("SELECT id FROM pictures WHERE hash = ?1")?
            .query_row([picture.hash], |row| row.get(0))?;
        Ok(id)
    }

    /// Records that the file at `path` in `folder` holds `picture`, and is
    /// there. `modified` is its date in nanoseconds since 1970. Returns the
    /// picture it held before, which is another one if the file was changed.
    pub fn record_file(
        &self,
        folder: FolderId,
        path: &RelativePath,
        picture: PictureId,
        modified: i64,
    ) -> Result<Option<PictureId>> {
        let before = self
            .0
            .prepare_cached("SELECT picture_id FROM files WHERE folder_id = ?1 AND path = ?2")?
            .query_row(params![folder, path], |row| row.get(0))
            .optional()?;
        self.run(
            "INSERT INTO files (folder_id, path, picture_id, modified) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (folder_id, path) \
             DO UPDATE SET picture_id = ?3, modified = ?4, missing = 0",
            params![folder, path, picture, modified],
        )?;
        Ok(before)
    }

    pub fn set_missing(&self, folder: FolderId, path: &RelativePath, missing: bool) -> Result<()> {
        self.change_one(
            "UPDATE files SET missing = ?3 WHERE folder_id = ?1 AND path = ?2",
            params![folder, path, missing],
            "file",
        )
    }

    /// Drops the record of a file, as when it was found again elsewhere. The
    /// picture and its tags stay.
    pub fn forget_file(&self, folder: FolderId, path: &RelativePath) -> Result<()> {
        self.run(
            "DELETE FROM files WHERE folder_id = ?1 AND path = ?2",
            params![folder, path],
        )?;
        Ok(())
    }

    /// Says whether taggers are to leave `name` out, as after its tag was
    /// deleted. Making a tag or an alias of that name, or asking
    /// [`Self::tag_for`] for it, takes this back.
    pub fn set_deleted(&self, name: &str, deleted: bool) -> Result<()> {
        let name = usable_name(name)?;
        let statement = if deleted {
            "INSERT INTO deleted_tags (name) VALUES (?1) ON CONFLICT (name) DO NOTHING"
        } else {
            "DELETE FROM deleted_tags WHERE name = ?1"
        };
        self.run(statement, [name])?;
        Ok(())
    }

    /// The tag called `name` or aliased to it. If there is none, it is made in
    /// `category`. A tag that is already there keeps its own.
    ///
    /// Taggers no longer leave `name` out, so one must ask
    /// [`Records::is_deleted_name`] first.
    pub fn tag_for(&self, name: &str, category: Category) -> Result<TagId> {
        let found = self.tag_named(name)?;
        if let Some(name) = tag_name(name) {
            self.run("DELETE FROM deleted_tags WHERE name = ?1", [name])?;
        }
        if let Some(tag) = found {
            return Ok(tag.id);
        }
        let name = usable_name(name)?;
        self.run(
            "INSERT INTO tags (name, category) VALUES (?1, ?2)",
            params![name, category],
        )?;
        Ok(TagId(self.0.last_insert_rowid()))
    }

    /// Returns the category it had.
    pub fn set_category(&self, tag: TagId, category: Category) -> Result<Category> {
        let Some(before) = self.tag(tag)? else {
            return refused("there is no such tag");
        };
        self.run(
            "UPDATE tags SET category = ?2 WHERE id = ?1",
            params![tag, category],
        )?;
        Ok(before.category)
    }

    /// Gives the tag numbered `tag` this name and category, making it again if
    /// it was deleted. With `None`, deletes it, and with it its aliases, its
    /// implications and what pictures say of it.
    pub fn write_tag(&self, tag: TagId, to: Option<(&str, Category)>) -> Result<()> {
        let Some((name, category)) = to else {
            self.run("DELETE FROM tags WHERE id = ?1", [tag])?;
            return Ok(());
        };
        let name = usable_name(name)?;
        if self
            .tag_exactly(&name)?
            .is_some_and(|other| other.id != tag)
        {
            return refused(format!("there is already a tag called {name}"));
        }
        if self.tag(tag)?.is_none_or(|before| before.name != name) {
            self.set_deleted(&name, false)?;
        }
        self.run(
            "INSERT INTO tags (id, name, category) VALUES (?1, ?2, ?3) \
             ON CONFLICT (id) DO UPDATE SET name = ?2, category = ?3",
            params![tag, name, category],
        )?;
        Ok(())
    }

    /// Puts a tag on a picture. A hand overrides anything. An import does not
    /// change what a hand has done, and a tagger changes neither, so a tag
    /// removed by hand stays off.
    pub fn add_tag(
        &self,
        picture: PictureId,
        tag: TagId,
        source: &Source,
        confidence: f32,
    ) -> Result<Option<Tagging>> {
        if !(0.0..=1.0).contains(&confidence) {
            return refused("a confidence is from 0 to 1");
        }
        let before = self.tagging(picture, tag)?;
        let allowed = before.as_ref().is_none_or(|before| {
            if before.removed {
                *source == Source::Hand
            } else {
                source.rank() >= before.source.rank()
            }
        });
        if allowed {
            let tagging = Tagging {
                source: source.clone(),
                confidence,
                removed: false,
                unsure: false,
            };
            self.write_tagging(picture, tag, &tagging)?;
        }
        Ok(before)
    }

    /// Takes a tag off a picture by hand, and remembers that. A picture without
    /// the tag is left alone.
    pub fn remove_tag(&self, picture: PictureId, tag: TagId) -> Result<Option<Tagging>> {
        let before = self.tagging(picture, tag)?;
        self.run(
            "UPDATE picture_tags SET removed = 1 WHERE picture_id = ?1 AND tag_id = ?2",
            params![picture, tag],
        )?;
        self.count_unsure(picture)?;
        Ok(before)
    }

    /// Puts back exactly what [`Self::add_tag`] or [`Self::remove_tag`]
    /// returned, to undo it.
    pub fn restore_tag(
        &self,
        picture: PictureId,
        tag: TagId,
        before: Option<&Tagging>,
    ) -> Result<()> {
        match before {
            Some(before) => self.write_tagging(picture, tag, before),
            None => {
                self.run(
                    "DELETE FROM picture_tags WHERE picture_id = ?1 AND tag_id = ?2",
                    params![picture, tag],
                )?;
                self.count_unsure(picture)
            }
        }
    }

    fn write_tagging(&self, picture: PictureId, tag: TagId, tagging: &Tagging) -> Result<()> {
        self.run(
            "INSERT INTO picture_tags (picture_id, tag_id, source, confidence, removed, unsure) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (picture_id, tag_id) \
             DO UPDATE SET source = ?3, confidence = ?4, removed = ?5, unsure = ?6",
            params![
                picture,
                tag,
                tagging.source,
                tagging.confidence,
                tagging.removed,
                tagging.unsure
            ],
        )?;
        self.count_unsure(picture)
    }

    /// Sets the rating, or with `None` takes it off. It does nothing if someone
    /// of a higher rank than `source` has had their say: see [`Self::add_tag`].
    pub fn set_rating(
        &self,
        picture: PictureId,
        rating: Option<Rating>,
        source: &Source,
    ) -> Result<(Option<Rating>, Option<Source>)> {
        let Some(before) = self.picture(picture)? else {
            return refused("there is no such picture");
        };
        let allowed = before
            .rating_by
            .as_ref()
            .is_none_or(|by| source.rank() >= by.rank());
        if allowed {
            self.restore_rating(picture, rating, Some(source))?;
        }
        Ok((before.rating, before.rating_by))
    }

    /// Puts back what [`Self::set_rating`] returned, to undo it.
    pub fn restore_rating(
        &self,
        picture: PictureId,
        rating: Option<Rating>,
        by: Option<&Source>,
    ) -> Result<()> {
        self.change_one(
            "UPDATE pictures SET rating = ?2, rating_by = ?3 WHERE id = ?1",
            params![picture, rating, by],
            "picture",
        )
    }

    /// Gives `to` what was said about `from`: its tags, also those taken off,
    /// its rating, stars and favourite, and when it was added. For a file that
    /// was edited, which to its owner is the same picture. Does nothing if
    /// anything has been said about `to`.
    ///
    /// No tagger has looked at `to` as far as the library then knows, because
    /// the picture changed. If `from` was to be left alone by taggers, so is
    /// `to`.
    pub fn carry_over(&self, from: PictureId, to: PictureId) -> Result<()> {
        let untouched = self
            .0
            .prepare_cached(
                "SELECT 1 FROM pictures WHERE id = ?1 AND rating_by IS NULL \
                 AND stars = 0 AND NOT favorite \
                 AND NOT EXISTS (SELECT 1 FROM picture_tags WHERE picture_id = ?1) \
                 AND NOT EXISTS (SELECT 1 FROM autotags WHERE picture_id = ?1 AND removed)",
            )?
            .exists([to])?;
        if from == to || !untouched {
            return Ok(());
        }
        self.run(
            "INSERT INTO picture_tags (picture_id, tag_id, source, confidence, removed, unsure) \
             SELECT ?2, tag_id, source, confidence, removed, unsure FROM picture_tags \
             WHERE picture_id = ?1",
            params![from, to],
        )?;
        // So that a deleted tag, put back, is on the edited file too.
        self.run(
            "INSERT INTO deleted_taggings \
                 (record_id, picture_id, source, confidence, removed, unsure) \
             SELECT record_id, ?2, source, confidence, removed, unsure FROM deleted_taggings \
             WHERE picture_id = ?1 \
             ON CONFLICT (record_id, picture_id) DO NOTHING",
            params![from, to],
        )?;
        // And so that taking back a merge reaches the edited file.
        self.run(
            "INSERT INTO merge_taggings \
                 (record_id, picture_id, source, confidence, removed, unsure, \
                  kept_source, kept_confidence, kept_removed, kept_unsure) \
             SELECT record_id, ?2, source, confidence, removed, unsure, \
                    kept_source, kept_confidence, kept_removed, kept_unsure \
             FROM merge_taggings WHERE picture_id = ?1 \
             ON CONFLICT (record_id, picture_id) DO NOTHING",
            params![from, to],
        )?;
        self.run("DELETE FROM autotags WHERE picture_id = ?1", [to])?;
        self.run("DELETE FROM tagger_scores WHERE picture_id = ?1", [to])?;
        self.run(
            "INSERT INTO autotags (picture_id, removed) \
             SELECT ?2, 1 FROM autotags WHERE picture_id = ?1 AND removed",
            params![from, to],
        )?;
        self.run(
            "UPDATE pictures SET (rating, rating_by, stars, favorite, added) = \
             (SELECT rating, rating_by, stars, favorite, added FROM pictures WHERE id = ?1) \
             WHERE id = ?2",
            params![from, to],
        )?;
        Ok(())
    }

    /// From 0, for none, to 5.
    pub fn set_stars(&self, picture: PictureId, stars: u8) -> Result<()> {
        if stars > 5 {
            return refused("a picture has at most 5 stars");
        }
        self.change_one(
            "UPDATE pictures SET stars = ?2 WHERE id = ?1",
            params![picture, stars],
            "picture",
        )
    }

    pub fn set_favorite(&self, picture: PictureId, favorite: bool) -> Result<()> {
        self.change_one(
            "UPDATE pictures SET favorite = ?2 WHERE id = ?1",
            params![picture, favorite],
            "picture",
        )
    }

    /// Makes `name` another name for `tag`. An alias that pointed elsewhere now
    /// points here.
    pub fn add_alias(&self, name: &str, tag: TagId) -> Result<()> {
        let name = usable_name(name)?;
        if self.tag_named(&name)?.is_some_and(|tag| tag.name == name) {
            return refused(format!("{name} is a tag, so it cannot also be an alias"));
        }
        self.run(
            "INSERT INTO aliases (name, tag_id) VALUES (?1, ?2) \
             ON CONFLICT (name) DO UPDATE SET tag_id = ?2",
            params![name, tag],
        )?;
        self.set_deleted(&name, false)?;
        Ok(())
    }

    pub fn remove_alias(&self, name: &str) -> Result<()> {
        self.run("DELETE FROM aliases WHERE name = ?1", [tag_name(name)])?;
        Ok(())
    }

    /// Makes pictures with `tag` count as having `implies` too. Refuses a loop.
    pub fn add_implication(&self, tag: TagId, implies: TagId) -> Result<()> {
        // Whether `tag` can already be reached from `implies`.
        let loops = self
            .0
            .prepare_cached(
                "WITH RECURSIVE reached (id) AS (\
                     SELECT ?2 \
                     UNION \
                     SELECT implies_id FROM implications JOIN reached ON tag_id = reached.id\
                 ) SELECT 1 FROM reached WHERE id = ?1",
            )?
            .exists(params![tag, implies])?;
        if loops {
            return refused("that would make tags imply each other in a loop");
        }
        self.run(
            "INSERT INTO implications (tag_id, implies_id) VALUES (?1, ?2) \
             ON CONFLICT (tag_id, implies_id) DO NOTHING",
            params![tag, implies],
        )?;
        Ok(())
    }

    pub fn remove_implication(&self, tag: TagId, implies: TagId) -> Result<()> {
        self.run(
            "DELETE FROM implications WHERE tag_id = ?1 AND implies_id = ?2",
            params![tag, implies],
        )?;
        Ok(())
    }

    /// Keeps `search` under `name`, in place of any already kept under it.
    pub fn save_search(&self, name: &str, search: &str) -> Result<()> {
        let name = search_name(name)?;
        self.run(
            "INSERT INTO saved_searches (name, search) VALUES (?1, ?2) \
             ON CONFLICT (name) DO UPDATE SET search = ?2",
            params![name, search.trim()],
        )?;
        Ok(())
    }

    /// Refuses a name that another saved search has.
    pub fn rename_search(&self, from: &str, to: &str) -> Result<()> {
        let to = search_name(to)?;
        if from != to
            && self
                .0
                .prepare_cached("SELECT 1 FROM saved_searches WHERE name = ?1")?
                .exists([to])?
        {
            return refused(format!("there is already a saved search called {to}"));
        }
        self.change_one(
            "UPDATE saved_searches SET name = ?2 WHERE name = ?1",
            params![from, to],
            "saved search",
        )
    }

    pub fn delete_search(&self, name: &str) -> Result<()> {
        self.run("DELETE FROM saved_searches WHERE name = ?1", [name])?;
        Ok(())
    }

    /// Keeps the picture's count of automatic tags that only just passed in
    /// step with its tags.
    fn count_unsure(&self, picture: PictureId) -> Result<()> {
        self.run(
            "UPDATE autotags SET unsure = (\
                 SELECT count(*) FROM picture_tags WHERE picture_id = ?1 \
                 AND unsure AND NOT removed AND source LIKE 'tagger:%') \
             WHERE picture_id = ?1",
            [picture],
        )?;
        Ok(())
    }

    /// Runs one statement, kept ready for the next time: adding a folder runs
    /// the same ones thousands of times.
    pub(super) fn run(&self, statement: &str, params: impl Params) -> Result<usize> {
        Ok(self.0.prepare_cached(statement)?.execute(params)?)
    }

    pub(super) fn change_one(
        &self,
        statement: &str,
        params: impl Params,
        what: &str,
    ) -> Result<()> {
        if self.run(statement, params)? == 0 {
            return refused(format!("there is no such {what}"));
        }
        Ok(())
    }
}

fn search_name(typed: &str) -> Result<&str> {
    let name = typed.trim();
    if name.is_empty() {
        return refused("a saved search needs a name");
    }
    Ok(name)
}

fn usable_name(typed: &str) -> Result<String> {
    tag_name(typed).ok_or_else(|| Error::Refused(format!("{typed:?} cannot be a tag name")))
}

fn refused<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Refused(why.into()))
}
