//! Which pictures wait for a tagger, and how far the tagging of them has got.
//!
//! A picture waits while `autotags.again` is set for it. That is kept in the
//! library, so that closing the app loses no place. A picture is put there
//!
//! - when it is new and in a folder that is on: [`Edit::queue_new`];
//! - by [`Edit::finish_tagging`] and [`Edit::retag_all`];
//! - by [`Edit::ask_to_tag`], for pictures the user chose, whose folders do not
//!   matter.
//!
//! [`Edit::record_results`] takes it off again.

use rusqlite::{OptionalExtension, params};

use super::read::has_file;
use super::{Edit, FolderId, Library, Records, Result, let_others_write};

impl Library {
    /// [`Self::edit`] for a long job made of many short edits: whoever else is
    /// waiting to write goes first.
    pub fn edit_in_background<T>(&mut self, change: impl FnOnce(&Edit) -> Result<T>) -> Result<T> {
        let_others_write();
        self.edit(change)
    }
}

impl Edit<'_> {
    /// Switches "Tag new pictures automatically" of a folder. Turning it off
    /// takes the folder's pictures out of the queue, but for those the user
    /// asked for. The tags they have stay.
    pub fn set_tag_new(&self, folder: FolderId, on: bool) -> Result<()> {
        self.change_one(
            "UPDATE folders SET tag_new = ?2 WHERE id = ?1",
            params![folder, on],
            "folder",
        )?;
        if !on {
            let tagged = self.tagged_folders()?;
            let query = format!(
                "UPDATE autotags SET again = 0 WHERE again AND NOT asked AND NOT {}",
                has_file("autotags.picture_id", Some(&tagged))
            );
            self.connection().execute(&query, [])?;
        }
        Ok(())
    }

    /// Puts in the queue the pictures that joined a folder that is on since
    /// the last call. The first call, and the first after
    /// [`Self::forget_new`], queues none: what the library already holds waits
    /// for [`Self::finish_tagging`]. Call only while there is a tagger.
    pub fn queue_new(&self) -> Result<()> {
        let db = self.connection();
        let (seen, newest): (Option<i64>, i64) = db
            .prepare_cached(
                "SELECT seen, (SELECT ifnull(max(id), 0) FROM pictures) FROM tagging_run",
            )?
            .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        if seen == Some(newest) {
            return Ok(());
        }
        if let Some(seen) = seen {
            let tagged = self.tagged_folders()?;
            let query = format!(
                "INSERT INTO autotags (picture_id, again) \
                 SELECT id, 1 FROM pictures WHERE id > ?1 AND {} \
                 ON CONFLICT (picture_id) DO NOTHING",
                has_file("pictures.id", Some(&tagged))
            );
            db.execute(&query, [seen])?;
        }
        self.run("UPDATE tagging_run SET seen = ?1", [newest])?;
        Ok(())
    }

    /// Says that there is no tagger, so that pictures added from now on are
    /// not taken for new ones later.
    pub fn forget_new(&self) -> Result<()> {
        self.run(
            "UPDATE tagging_run SET seen = NULL WHERE seen IS NOT NULL",
            [],
        )?;
        Ok(())
    }

    /// Queues the pictures in folders that are on that no tagger has looked
    /// at.
    pub fn finish_tagging(&self) -> Result<()> {
        let tagged = self.tagged_folders()?;
        for picture in self.not_looked_at(Some(&tagged))? {
            self.run(
                "INSERT INTO autotags (picture_id, again) VALUES (?1, 1) \
                 ON CONFLICT (picture_id) DO UPDATE SET again = 1",
                [picture],
            )?;
        }
        Ok(())
    }

    /// Queues every picture in the folders that are on, whichever tagger did
    /// it before, but for those the user wants left alone. Each keeps its tags
    /// until it has new ones.
    pub fn retag_all(&self) -> Result<()> {
        let tagged = self.tagged_folders()?;
        self.tag_again(Some(&tagged))?;
        self.finish_tagging()?;
        self.run("UPDATE tagging_run SET done = 0, retagging = 1", [])?;
        Ok(())
    }

    /// Notes that a picture cannot be read. It is not queued again. A file
    /// that changes is another picture.
    pub fn set_unreadable(&self, picture: super::PictureId) -> Result<()> {
        self.run(
            "INSERT INTO autotags (picture_id, unreadable) VALUES (?1, 1) \
             ON CONFLICT (picture_id) DO UPDATE SET unreadable = 1, again = 0, asked = 0",
            [picture],
        )?;
        Ok(())
    }

    /// Counts pictures that the run has got through.
    pub fn count_done(&self, pictures: usize) -> Result<()> {
        self.run("UPDATE tagging_run SET done = done + ?1", [pictures as i64])?;
        Ok(())
    }

    /// Takes back from the count pictures that are to be tagged again.
    pub fn uncount_done(&self, pictures: usize) -> Result<()> {
        self.run(
            "UPDATE tagging_run SET done = max(done - ?1, 0)",
            [pictures as i64],
        )?;
        Ok(())
    }

    /// Gives up the run that is going on: nothing waits any more, and the
    /// pictures that were waiting keep what they have.
    pub fn stop_run(&self) -> Result<()> {
        self.run(
            "UPDATE autotags SET again = 0, asked = 0 WHERE again OR asked",
            [],
        )?;
        self.end_run()
    }

    /// The queue has been emptied: the next run counts from nothing.
    pub fn end_run(&self) -> Result<()> {
        self.run(
            "UPDATE tagging_run SET done = 0, retagging = 0 WHERE done > 0 OR retagging",
            [],
        )?;
        Ok(())
    }

    /// Whether this picture still waits for a tagger.
    pub fn is_waiting(&self, picture: super::PictureId) -> Result<bool> {
        let query = format!(
            "SELECT 1 FROM autotags WHERE picture_id = ?1 AND {}",
            super::read::waiting(&self.tagged_folders()?)
        );
        let found = self
            .connection()
            .prepare_cached(&query)?
            .query_row([picture], |_| Ok(()))
            .optional()?;
        Ok(found.is_some())
    }
}

#[cfg(test)]
mod tests;
