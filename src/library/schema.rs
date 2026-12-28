//! The layout of the database, and bringing an older one up to date.

use rusqlite::{Connection, TransactionBehavior};

use super::{Error, Result};

/// Marks the file as ours ("BMLB"), in SQLite's header.
const APPLICATION_ID: i32 = 0x424d_4c42;

/// Each entry takes the layout from the one before it to the next. A library
/// records how many it has had. Once released, an entry is never changed: add
/// another.
pub const MIGRATIONS: &[&str] = &[
    // 1
    "
    CREATE TABLE folders (
        id INTEGER PRIMARY KEY,
        -- Where the folder is on this computer.
        path NOT NULL UNIQUE
    );

    CREATE TABLE pictures (
        id INTEGER PRIMARY KEY,
        -- BLAKE3 of the file's contents.
        hash BLOB NOT NULL UNIQUE,
        size INTEGER NOT NULL,
        width INTEGER NOT NULL,
        height INTEGER NOT NULL,
        kind TEXT NOT NULL,
        -- How long one loop of an animation lasts. NULL for a still.
        duration_ms INTEGER,
        -- Seconds since 1970.
        added INTEGER NOT NULL,
        rating TEXT CHECK (rating IN ('g', 's', 'q', 'e')),
        -- Who set the rating. A rating cleared by hand is NULL, set by hand.
        rating_by TEXT,
        stars INTEGER NOT NULL DEFAULT 0 CHECK (stars BETWEEN 0 AND 5),
        favorite INTEGER NOT NULL DEFAULT 0 CHECK (favorite IN (0, 1))
    );

    CREATE TABLE files (
        folder_id INTEGER NOT NULL REFERENCES folders ON DELETE CASCADE,
        -- Relative to the folder, with '/' between its parts.
        path NOT NULL,
        picture_id INTEGER NOT NULL REFERENCES pictures ON DELETE CASCADE,
        -- The file's date, in nanoseconds since 1970.
        modified INTEGER NOT NULL,
        missing INTEGER NOT NULL DEFAULT 0 CHECK (missing IN (0, 1)),
        PRIMARY KEY (folder_id, path)
    ) WITHOUT ROWID;
    CREATE INDEX files_by_picture ON files (picture_id);

    CREATE TABLE tags (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE,
        category TEXT NOT NULL
            CHECK (category IN ('general', 'character', 'series', 'artist', 'meta'))
    );

    CREATE TABLE picture_tags (
        picture_id INTEGER NOT NULL REFERENCES pictures ON DELETE CASCADE,
        tag_id INTEGER NOT NULL REFERENCES tags ON DELETE CASCADE,
        -- 'hand', 'import' or 'tagger:<name>'.
        source TEXT NOT NULL,
        confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
        -- Taken off by hand. Kept so that nothing but a hand puts it back.
        removed INTEGER NOT NULL DEFAULT 0 CHECK (removed IN (0, 1)),
        PRIMARY KEY (picture_id, tag_id)
    ) WITHOUT ROWID;
    CREATE INDEX picture_tags_by_tag ON picture_tags (tag_id);

    -- Other names for a tag.
    CREATE TABLE aliases (
        name TEXT PRIMARY KEY,
        tag_id INTEGER NOT NULL REFERENCES tags ON DELETE CASCADE
    ) WITHOUT ROWID;

    -- A picture with the first tag also counts as having the second.
    CREATE TABLE implications (
        tag_id INTEGER NOT NULL REFERENCES tags ON DELETE CASCADE,
        implies_id INTEGER NOT NULL REFERENCES tags ON DELETE CASCADE,
        PRIMARY KEY (tag_id, implies_id),
        CHECK (tag_id <> implies_id)
    ) WITHOUT ROWID;
    ",
    // 2
    "
    CREATE TABLE saved_searches (
        name TEXT PRIMARY KEY,
        -- As typed in the search bar.
        search TEXT NOT NULL
    ) WITHOUT ROWID;
    ",
    // 3
    // A tag's number is never given to another, so that an undo which still
    // holds it can only mean that tag.
    "
    CREATE TABLE new_tags (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL UNIQUE,
        category TEXT NOT NULL
            CHECK (category IN ('general', 'character', 'series', 'artist', 'meta'))
    );
    INSERT INTO new_tags (id, name, category) SELECT id, name, category FROM tags;
    DROP TABLE tags;
    ALTER TABLE new_tags RENAME TO tags;
    ",
    // 4
    // What automatic taggers have found. See `automatic.rs`.
    "
    CREATE TABLE taggers (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE
    );

    -- A name a tagger gives, as it writes it, so that scores can hold a number.
    CREATE TABLE tagger_words (
        id INTEGER PRIMARY KEY,
        tagger_id INTEGER NOT NULL REFERENCES taggers ON DELETE CASCADE,
        name TEXT NOT NULL,
        category TEXT NOT NULL
            CHECK (category IN ('general', 'character', 'series', 'artist', 'meta')),
        UNIQUE (tagger_id, name, category)
    );

    -- One small row for each picture a tagger or the user has had a say about,
    -- apart from the scores, so that reading all of them stays quick.
    CREATE TABLE autotags (
        picture_id INTEGER PRIMARY KEY REFERENCES pictures ON DELETE CASCADE,
        -- Who looked at it last. NULL if none has.
        tagger_id INTEGER REFERENCES taggers,
        version TEXT,
        -- Seconds since 1970.
        tagged INTEGER,
        -- How many of its automatic tags only just passed.
        unsure INTEGER NOT NULL DEFAULT 0,
        -- The user took its automatic tags off, to be left alone.
        removed INTEGER NOT NULL DEFAULT 0 CHECK (removed IN (0, 1)),
        -- To be tagged again. Its tags stay until then.
        again INTEGER NOT NULL DEFAULT 0 CHECK (again IN (0, 1))
    );

    -- What `tagger_id` in `autotags` scored.
    CREATE TABLE tagger_scores (
        picture_id INTEGER PRIMARY KEY REFERENCES pictures ON DELETE CASCADE,
        scores BLOB NOT NULL
    );

    -- A tagger's tag that only just passed.
    ALTER TABLE picture_tags ADD COLUMN unsure INTEGER NOT NULL DEFAULT 0
        CHECK (unsure IN (0, 1));
    ",
    // 5
    // Tagging in the background. See `queue.rs`.
    "
    -- \"Tag new pictures automatically\".
    ALTER TABLE folders ADD COLUMN tag_new INTEGER NOT NULL DEFAULT 1
        CHECK (tag_new IN (0, 1));

    -- The user asked for this one to be tagged, whatever its folders say.
    ALTER TABLE autotags ADD COLUMN asked INTEGER NOT NULL DEFAULT 0
        CHECK (asked IN (0, 1));
    -- The file cannot be read as a picture.
    ALTER TABLE autotags ADD COLUMN unreadable INTEGER NOT NULL DEFAULT 0
        CHECK (unreadable IN (0, 1));

    -- One row, about this library on this computer.
    CREATE TABLE tagging_run (
        -- The newest picture looked at for new ones to queue. NULL while there
        -- is no tagger.
        seen INTEGER,
        -- Pictures got through in the run that is going on.
        done INTEGER NOT NULL DEFAULT 0,
        retagging INTEGER NOT NULL DEFAULT 0 CHECK (retagging IN (0, 1))
    );
    INSERT INTO tagging_run (seen) VALUES (NULL);
    ",
    // 6
    "
    -- The names and aliases of deleted tags, which taggers leave out until
    -- someone brings them back.
    CREATE TABLE deleted_tags (
        name TEXT PRIMARY KEY
    ) WITHOUT ROWID;
    ",
    // 7
    // What deleted tags were, to list them and put them back. See
    // `deleted.rs`.
    "
    CREATE TABLE deleted_records (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        -- The number the tag had. NULL if it was deleted in another library.
        tag_id INTEGER,
        name TEXT NOT NULL,
        category TEXT NOT NULL
            CHECK (category IN ('general', 'character', 'series', 'artist', 'meta'))
    );
    CREATE INDEX deleted_records_by_name ON deleted_records (name);

    CREATE TABLE deleted_aliases (
        record_id INTEGER NOT NULL REFERENCES deleted_records ON DELETE CASCADE,
        name TEXT NOT NULL,
        PRIMARY KEY (record_id, name)
    ) WITHOUT ROWID;
    CREATE INDEX deleted_aliases_by_name ON deleted_aliases (name);

    CREATE TABLE deleted_implications (
        record_id INTEGER NOT NULL REFERENCES deleted_records ON DELETE CASCADE,
        -- The other end: its number, if that is known here, and its name.
        other_id INTEGER,
        other TEXT NOT NULL,
        -- Whether the deleted tag implied the other.
        implies INTEGER NOT NULL CHECK (implies IN (0, 1)),
        PRIMARY KEY (record_id, other, implies)
    ) WITHOUT ROWID;

    CREATE TABLE deleted_taggings (
        record_id INTEGER NOT NULL REFERENCES deleted_records ON DELETE CASCADE,
        picture_id INTEGER NOT NULL REFERENCES pictures ON DELETE CASCADE,
        source TEXT NOT NULL,
        confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
        removed INTEGER NOT NULL CHECK (removed IN (0, 1)),
        unsure INTEGER NOT NULL CHECK (unsure IN (0, 1)),
        PRIMARY KEY (record_id, picture_id)
    ) WITHOUT ROWID;
    CREATE INDEX deleted_taggings_by_picture ON deleted_taggings (picture_id);
    ",
    // 8
    // What merged tags were, to list the merges and take them back. See
    // `merged.rs`.
    "
    CREATE TABLE merge_records (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        -- The numbers of the tag that was merged, and of the one that was
        -- kept.
        tag_id INTEGER NOT NULL,
        into_id INTEGER NOT NULL,
        name TEXT NOT NULL,
        category TEXT NOT NULL
            CHECK (category IN ('general', 'character', 'series', 'artist', 'meta'))
    );
    CREATE INDEX merge_records_by_name ON merge_records (name);

    CREATE TABLE merge_aliases (
        record_id INTEGER NOT NULL REFERENCES merge_records ON DELETE CASCADE,
        name TEXT NOT NULL,
        PRIMARY KEY (record_id, name)
    ) WITHOUT ROWID;
    CREATE INDEX merge_aliases_by_name ON merge_aliases (name);

    CREATE TABLE merge_implications (
        record_id INTEGER NOT NULL REFERENCES merge_records ON DELETE CASCADE,
        -- The other end: its number, if that is known here, and its name.
        other_id INTEGER,
        other TEXT NOT NULL,
        -- Whether the merged tag implied the other.
        implies INTEGER NOT NULL CHECK (implies IN (0, 1)),
        -- Whether the kept tag got it from this merge.
        moved INTEGER NOT NULL CHECK (moved IN (0, 1)),
        PRIMARY KEY (record_id, other, implies)
    ) WITHOUT ROWID;

    CREATE TABLE merge_taggings (
        record_id INTEGER NOT NULL REFERENCES merge_records ON DELETE CASCADE,
        picture_id INTEGER NOT NULL REFERENCES pictures ON DELETE CASCADE,
        -- What the picture recorded about the merged tag.
        source TEXT NOT NULL,
        confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
        removed INTEGER NOT NULL CHECK (removed IN (0, 1)),
        unsure INTEGER NOT NULL CHECK (unsure IN (0, 1)),
        -- What it recorded about the kept tag before. All NULL if nothing.
        kept_source TEXT,
        kept_confidence REAL,
        kept_removed INTEGER,
        kept_unsure INTEGER,
        PRIMARY KEY (record_id, picture_id)
    ) WITHOUT ROWID;
    CREATE INDEX merge_taggings_by_picture ON merge_taggings (picture_id);

    -- The aliases there were before merges were recorded. Some are merged
    -- tags, and which cannot be told.
    CREATE TABLE merged_before (
        name TEXT PRIMARY KEY
    ) WITHOUT ROWID;
    INSERT INTO merged_before (name) SELECT name FROM aliases;

    -- What a score had to reach when tags were last chosen, in the steps that
    -- scores are kept in. NULL until that is noted.
    ALTER TABLE tagger_words ADD COLUMN needed INTEGER;
    ",
    // 9
    "
    -- \"Watch this folder for new pictures\".
    ALTER TABLE folders ADD COLUMN watch INTEGER NOT NULL DEFAULT 0
        CHECK (watch IN (0, 1));
    ",
];

/// How many migrations the database has had: 0 for a new one. Refuses a file
/// that is not ours, or is from a newer version.
pub fn version(db: &Connection, migrations: &[&str]) -> Result<u32> {
    // Read as one statement, so that all three are from the same moment even if
    // another copy of the app is making the library just then.
    let (id, version, tables): (i32, u32, u32) = db.query_row(
        "SELECT (SELECT * FROM pragma_application_id), (SELECT * FROM pragma_user_version), \
         (SELECT count(*) FROM sqlite_schema)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if id != APPLICATION_ID && (id != 0 || version != 0 || tables != 0) {
        return Err(Error::NotALibrary);
    }
    let supported = migrations.len() as u32;
    if version > supported {
        return Err(Error::Newer {
            found: version,
            supported,
        });
    }
    Ok(version)
}

/// Applies the migrations the database has not had, all or none.
pub fn upgrade(db: &mut Connection, migrations: &[&str]) -> Result<()> {
    let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Read again: another connection may have upgraded it while we waited.
    let done = version(&transaction, migrations)?;
    for migration in &migrations[done as usize..] {
        transaction.execute_batch(migration)?;
    }
    let broken = transaction
        .prepare("PRAGMA foreign_key_check")?
        .exists([])?;
    if broken {
        return Err(Error::Refused(
            "upgrading the library would have left it inconsistent".to_owned(),
        ));
    }
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    transaction.pragma_update(None, "user_version", migrations.len() as u32)?;
    transaction.commit()?;
    Ok(())
}
