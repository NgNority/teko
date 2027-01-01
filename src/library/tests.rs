use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;

use super::backup::backups;
use super::schema::MIGRATIONS;
use super::*;
use crate::testing::TempDir;

fn open(dir: &TempDir) -> Library {
    Library::open(&dir.path().join("library.db")).unwrap()
}

fn relative(path: &str) -> RelativePath {
    RelativePath::new(Path::new(path)).unwrap()
}

fn still(contents: &str) -> NewPicture {
    NewPicture {
        hash: ContentHash::of(contents.as_bytes()),
        size: contents.len() as u64,
        width: 800,
        height: 600,
        kind: Kind::Png,
        duration: None,
        added: None,
    }
}

/// A library with one picture, at `pictures/one.png`.
fn with_one(library: &mut Library, pictures: &Path) -> (FolderId, PictureId) {
    library
        .edit(|edit| {
            let folder = edit.add_folder(pictures)?;
            let picture = edit.add_picture(&still("one"))?;
            edit.record_file(folder, &relative("one.png"), picture, 1)?;
            Ok((folder, picture))
        })
        .unwrap()
}

fn tag_by_hand(library: &mut Library, picture: PictureId, name: &str) -> TagId {
    library
        .edit(|edit| {
            let tag = edit.tag_for(name, Category::General)?;
            edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
            Ok(tag)
        })
        .unwrap()
}

fn names(library: &Library, picture: PictureId) -> Vec<String> {
    library
        .tags_of(picture)
        .unwrap()
        .into_iter()
        .map(|on| on.tag.name)
        .collect()
}

#[test]
fn the_library_is_kept_with_the_data_not_the_cache() {
    let file = Library::default_file().unwrap();
    // On a computer where booru-manager ran, it can still be in that folder.
    assert!(file.ends_with("teko/library.db") || file.ends_with("booru-manager/library.db"));
    // On Windows the two folders are one, so compare with what is deleted.
    let thumbnails = crate::cache::Cache::default_folder().unwrap();
    assert!(!file.starts_with(thumbnails));
}

#[test]
fn everything_survives_closing_and_reopening() {
    let dir = TempDir::new("library-reopen");
    let pictures = dir.path().join("pictures");
    let new = NewPicture {
        kind: Kind::Gif,
        duration: Some(Duration::from_millis(1500)),
        added: Some(1_000),
        ..still("moving")
    };

    let mut library = open(&dir);
    let (folder, picture, tag, other) = library
        .edit(|edit| {
            let folder = edit.add_folder(&pictures)?;
            let picture = edit.add_picture(&new)?;
            edit.record_file(folder, &relative("sub/moving.gif"), picture, 123_456_789)?;
            let tag = edit.tag_for("Hatsune  Miku", Category::Character)?;
            let other = edit.tag_for("vocaloid", Category::Series)?;
            edit.add_tag(picture, tag, &Source::Tagger("some model".to_owned()), 0.75)?;
            edit.add_alias("miku", tag)?;
            edit.add_implication(tag, other)?;
            edit.set_rating(picture, Some(Rating::Sensitive), &Source::Hand)?;
            edit.set_stars(picture, 4)?;
            edit.set_favorite(picture, true)?;
            Ok((folder, picture, tag, other))
        })
        .unwrap();
    drop(library);

    let library = open(&dir);
    assert_eq!(
        library.folders().unwrap(),
        [Folder {
            id: folder,
            path: pictures.clone()
        }]
    );
    assert_eq!(
        library.files().unwrap(),
        [FileRecord {
            folder,
            path: relative("sub/moving.gif"),
            picture,
            size: 6,
            modified: 123_456_789,
            missing: false,
        }]
    );
    assert_eq!(
        library.pictures().unwrap(),
        [Picture {
            id: picture,
            hash: new.hash,
            size: 6,
            width: 800,
            height: 600,
            kind: Kind::Gif,
            duration: new.duration,
            added: 1_000,
            rating: Some(Rating::Sensitive),
            rating_by: Some(Source::Hand),
            stars: 4,
            favorite: true,
        }]
    );
    let miku = Tag {
        id: tag,
        name: "hatsune_miku".to_owned(),
        category: Category::Character,
    };
    assert_eq!(
        library.tags_of(picture).unwrap(),
        [PictureTag {
            tag: miku.clone(),
            source: Source::Tagger("some model".to_owned()),
            confidence: 0.75,
        }]
    );
    assert_eq!(library.tag_named("Miku").unwrap(), Some(miku));
    assert_eq!(
        library.aliases().unwrap(),
        [Alias {
            name: "miku".to_owned(),
            tag
        }]
    );
    assert_eq!(
        library.picture_by_hash(new.hash).unwrap(),
        library.picture(picture).unwrap()
    );
    assert_eq!(
        library.implications().unwrap(),
        [Implication {
            tag,
            implies: other
        }]
    );
    let mut pairs = Vec::new();
    library
        .for_each_picture_tag(i64::MIN..=i64::MAX, |picture, tag| {
            pairs.push((picture, tag))
        })
        .unwrap();
    assert_eq!(pairs, [(picture, tag)]);
}

#[test]
fn a_moved_or_copied_file_keeps_its_tags() {
    let dir = TempDir::new("library-move");
    let pictures = dir.path().join("pictures");
    fs::create_dir_all(pictures.join("later")).unwrap();
    fs::write(pictures.join("one.png"), b"one").unwrap();
    let mut library = open(&dir);
    let (folder, picture) = with_one(&mut library, &pictures);
    tag_by_hand(&mut library, picture, "sky");
    assert_eq!(
        ContentHash::of_file(&pictures.join("one.png")).unwrap(),
        still("one").hash
    );

    fs::rename(pictures.join("one.png"), pictures.join("later/two.png")).unwrap();
    let found = library
        .edit(|edit| {
            let again = NewPicture {
                hash: ContentHash::of_file(&pictures.join("later/two.png"))?,
                ..still("one")
            };
            let found = edit.add_picture(&again)?;
            edit.record_file(folder, &relative("later/two.png"), found, 1)?;
            edit.forget_file(folder, &relative("one.png"))?;
            Ok(found)
        })
        .unwrap();

    assert_eq!(found, picture);
    assert_eq!(names(&library, found), ["sky"]);
    let files = library.files_of(picture).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(
        files[0].path.under(&pictures),
        pictures.join("later").join("two.png")
    );
}

#[test]
fn a_changed_file_is_another_picture_and_the_old_one_keeps_its_tags() {
    let dir = TempDir::new("library-changed");
    let mut library = open(&dir);
    let (folder, old) = with_one(&mut library, dir.path());
    tag_by_hand(&mut library, old, "sky");

    let (new, before) = library
        .edit(|edit| {
            let new = edit.add_picture(&still("edited"))?;
            let before = edit.record_file(folder, &relative("one.png"), new, 2)?;
            Ok((new, before))
        })
        .unwrap();

    assert_eq!(before, Some(old));
    assert!(names(&library, new).is_empty());
    assert_eq!(names(&library, old), ["sky"]);
}

#[test]
fn a_missing_file_and_a_removed_folder_keep_their_tags() {
    let dir = TempDir::new("library-missing");
    let mut library = open(&dir);
    let (folder, picture) = with_one(&mut library, dir.path());
    tag_by_hand(&mut library, picture, "sky");

    library
        .edit(|edit| edit.set_missing(folder, &relative("one.png"), true))
        .unwrap();
    assert!(library.files().unwrap()[0].missing);
    // Seeing it again clears that.
    library
        .edit(|edit| edit.record_file(folder, &relative("one.png"), picture, 1))
        .unwrap();
    assert!(!library.files().unwrap()[0].missing);

    library.edit(|edit| edit.remove_folder(folder)).unwrap();
    assert!(library.folders().unwrap().is_empty());
    assert!(library.files().unwrap().is_empty());
    let (_, again) = with_one(&mut library, dir.path());
    assert_eq!(again, picture);
    assert_eq!(names(&library, again), ["sky"]);
}

#[test]
fn a_folder_can_be_moved() {
    let dir = TempDir::new("library-folder");
    let mut library = open(&dir);
    let old = dir.path().join("old");
    let (folder, _) = with_one(&mut library, &old);
    let second = library
        .edit(|edit| edit.add_folder(&dir.path().join("second")))
        .unwrap();
    // The same folder, typed another way.
    let typed = format!("{}{}", old.display(), std::path::MAIN_SEPARATOR);
    assert_eq!(
        library
            .edit(|edit| edit.add_folder(Path::new(&typed)))
            .unwrap(),
        folder
    );

    let new = dir.path().join("new");
    library.edit(|edit| edit.move_folder(folder, &new)).unwrap();
    assert_eq!(library.folders().unwrap()[0].path, new);
    assert_eq!(library.files_in(folder).unwrap().len(), 1);
    let taken = library.edit(|edit| edit.move_folder(second, &new));
    assert!(matches!(taken, Err(Error::Refused(_))));
}

#[test]
fn a_hand_outranks_an_import_which_outranks_a_tagger() {
    let dir = TempDir::new("library-ranks");
    let mut library = open(&dir);
    let (_, picture) = with_one(&mut library, dir.path());
    let tag = tag_by_hand(&mut library, picture, "sky");
    let tagger = Source::Tagger("model".to_owned());

    let by = |library: &mut Library, source: &Source, confidence: f32| {
        library
            .edit(|edit| edit.add_tag(picture, tag, source, confidence))
            .unwrap();
        let tagging = library.tagging(picture, tag).unwrap().unwrap();
        (tagging.source, tagging.removed)
    };

    assert_eq!(by(&mut library, &tagger, 0.5), (Source::Hand, false));
    assert_eq!(
        by(&mut library, &Source::Import, 1.0),
        (Source::Hand, false)
    );

    library.edit(|edit| edit.remove_tag(picture, tag)).unwrap();
    assert!(names(&library, picture).is_empty());
    // Removed by hand: nothing else puts it back.
    assert_eq!(by(&mut library, &tagger, 0.9), (Source::Hand, true));
    assert_eq!(by(&mut library, &Source::Import, 1.0), (Source::Hand, true));
    assert_eq!(by(&mut library, &Source::Hand, 1.0), (Source::Hand, false));

    let other = library
        .edit(|edit| {
            let other = edit.tag_for("cloud", Category::General)?;
            edit.add_tag(picture, other, &tagger, 0.4)?;
            edit.add_tag(picture, other, &Source::Import, 1.0)?;
            edit.add_tag(picture, other, &tagger, 0.2)?;
            // Removing what a picture does not have records nothing.
            let unused = edit.tag_for("rain", Category::General)?;
            edit.remove_tag(picture, unused)?;
            assert_eq!(edit.tagging(picture, unused)?, None);
            Ok(other)
        })
        .unwrap();
    let tagging = library.tagging(picture, other).unwrap().unwrap();
    assert_eq!(tagging.source, Source::Import);
    assert_eq!(tagging.confidence, 1.0);
}

#[test]
fn changes_to_tags_and_ratings_can_be_put_back() {
    let dir = TempDir::new("library-undo");
    let mut library = open(&dir);
    let (_, picture) = with_one(&mut library, dir.path());
    let tagger = Source::Tagger("model".to_owned());

    library
        .edit(|edit| {
            let tag = edit.tag_for("sky", Category::General)?;
            let none = edit.add_tag(picture, tag, &tagger, 0.5)?;
            let tagged = edit.remove_tag(picture, tag)?;
            edit.restore_tag(picture, tag, tagged.as_ref())?;
            assert_eq!(edit.tagging(picture, tag)?, tagged);
            edit.restore_tag(picture, tag, none.as_ref())?;
            assert_eq!(edit.tagging(picture, tag)?, None);

            let rating = |edit: &Edit| {
                let picture = edit.picture(picture)?.unwrap();
                Ok::<_, Error>((picture.rating, picture.rating_by))
            };
            let unrated = edit.set_rating(picture, Some(Rating::Explicit), &tagger)?;
            let guessed = edit.set_rating(picture, None, &Source::Hand)?;
            // Cleared by hand, so a tagger leaves it alone.
            edit.set_rating(picture, Some(Rating::Explicit), &tagger)?;
            assert_eq!(rating(edit)?, (None, Some(Source::Hand)));
            edit.restore_rating(picture, guessed.0, guessed.1.as_ref())?;
            assert_eq!(
                rating(edit)?,
                (Some(Rating::Explicit), Some(tagger.clone()))
            );
            edit.restore_rating(picture, unrated.0, unrated.1.as_ref())?;
            assert_eq!(rating(edit)?, (None, None));
            Ok(())
        })
        .unwrap();
}

#[test]
fn names_are_tidied_and_aliases_and_implications_are_checked() {
    assert_eq!(tag_name("  Long   Hair "), Some("long_hair".to_owned()));
    assert_eq!(tag_name("fate_(series)"), Some("fate_(series)".to_owned()));
    assert_eq!(tag_name("ÉCOLE"), Some("école".to_owned()));
    assert_eq!(tag_name(":d"), Some(":d".to_owned()));
    for bad in ["", "  ", "-hat", "~hat", "*_hair", "a,b", "or", "a\0b"] {
        assert_eq!(tag_name(bad), None, "{bad:?}");
    }

    let dir = TempDir::new("library-names");
    let mut library = open(&dir);
    library
        .edit(|edit| {
            let a = edit.tag_for("a", Category::Artist)?;
            let b = edit.tag_for("b", Category::General)?;
            let c = edit.tag_for("c", Category::General)?;
            assert_eq!(edit.tag_for("A", Category::Meta)?, a);
            assert_eq!(edit.tag(a)?.unwrap().category, Category::Artist);
            assert_eq!(edit.set_category(a, Category::Meta)?, Category::Artist);
            assert!(edit.tag_for("-d", Category::General).is_err());

            edit.add_alias("alpha", a)?;
            assert_eq!(edit.tag_for("Alpha", Category::General)?, a);
            assert!(edit.add_alias("b", a).is_err());
            edit.add_alias("alpha", b)?;
            assert_eq!(edit.tag_named("alpha")?.unwrap().id, b);
            edit.remove_alias("alpha")?;
            assert_eq!(edit.tag_named("alpha")?, None);

            edit.add_implication(a, b)?;
            edit.add_implication(b, c)?;
            edit.add_implication(a, b)?;
            assert!(edit.add_implication(a, a).is_err());
            assert!(edit.add_implication(c, a).is_err());
            assert_eq!(edit.implications()?.len(), 2);
            edit.remove_implication(b, c)?;
            edit.add_implication(c, a)?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn what_cannot_be_done_is_refused() {
    let dir = TempDir::new("library-refused");
    let mut library = open(&dir);
    let nowhere = PictureId(99);
    assert!(library.edit(|edit| edit.set_stars(nowhere, 1)).is_err());
    assert!(
        library
            .edit(|edit| edit.set_favorite(nowhere, true))
            .is_err()
    );
    let (_, picture) = with_one(&mut library, dir.path());
    assert!(library.edit(|edit| edit.set_stars(picture, 6)).is_err());
    let unsure = library.edit(|edit| {
        let tag = edit.tag_for("sky", Category::General)?;
        edit.add_tag(picture, tag, &Source::Hand, 1.5)
    });
    assert!(matches!(unsure, Err(Error::Refused(_))));
    // A tag that does not exist cannot be put on a picture.
    let unknown = library.edit(|edit| edit.add_tag(picture, TagId(99), &Source::Hand, 1.0));
    assert!(matches!(unknown, Err(Error::Database(_))));
}

#[test]
fn a_failed_edit_changes_nothing() {
    let dir = TempDir::new("library-failed");
    let mut library = open(&dir);
    let (_, picture) = with_one(&mut library, dir.path());

    let failed: Result<()> = library.edit(|edit| {
        let tag = edit.tag_for("sky", Category::General)?;
        edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
        Err(Error::Refused("stopped".to_owned()))
    });

    assert!(failed.is_err());
    assert!(library.tags().unwrap().is_empty());
    tag_by_hand(&mut library, picture, "cloud");
    assert_eq!(names(&library, picture), ["cloud"]);
}

/// Set for the copy of this test that stops in the middle of a write.
const INTERRUPT: &str = "TEKO_INTERRUPT_WRITE";
const INTERRUPTED: i32 = 86;

/// The test runs itself again as another process, which ends part way through a
/// large write, as if the app were killed.
#[test]
fn an_interrupted_write_leaves_the_library_usable() {
    if let Some(file) = std::env::var_os(INTERRUPT) {
        let mut library = Library::open(Path::new(&file)).unwrap();
        let _: Result<()> = library.edit(|edit| {
            // Enough that SQLite has to put some of it on disk before the end.
            for number in 0..50_000 {
                let picture = edit.add_picture(&still(&format!("half {number}")))?;
                let tag = edit.tag_for("half", Category::General)?;
                edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
            }
            // Ends the process without closing or rolling back anything.
            std::process::exit(INTERRUPTED);
        });
    }

    let dir = TempDir::new("library-interrupted");
    let file = dir.path().join("library.db");
    let mut library = open(&dir);
    let (_, picture) = with_one(&mut library, dir.path());
    tag_by_hand(&mut library, picture, "sky");
    drop(library);

    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "library::tests::an_interrupted_write_leaves_the_library_usable",
        ])
        .env(INTERRUPT, &file)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(INTERRUPTED));
    let log = fs::metadata(dir.path().join("library.db-wal")).unwrap();
    assert!(log.len() > 100_000, "nothing was written: {}", log.len());

    let mut library = open(&dir);
    let health: String = library
        .db
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(health, "ok");
    assert_eq!(library.pictures().unwrap().len(), 1);
    assert_eq!(names(&library, picture), ["sky"]);
    tag_by_hand(&mut library, picture, "cloud");
    assert_eq!(names(&library, picture), ["cloud", "sky"]);
}

#[test]
fn aliases_from_before_merges_were_recorded_are_noted_on_upgrade() {
    let dir = TempDir::new("library-merged-before");
    let file = dir.path().join("library.db");
    let library = Library::open_with(&file, &MIGRATIONS[..7]).unwrap();
    library
        .db
        .execute_batch(
            "INSERT INTO tags (id, name, category) VALUES (1, 'rabbit_ears', 'general');
             INSERT INTO aliases (name, tag_id) VALUES ('bunny_ears', 1);",
        )
        .unwrap();
    drop(library);
    let mut library = Library::open(&file).unwrap();
    library
        .edit(|edit| edit.add_alias("usagimimi", TagId(1)))
        .unwrap();
    let listed = library.merged_names().unwrap();
    let listed: Vec<_> = listed
        .iter()
        .map(|name| (name.name.as_str(), name.was_on))
        .collect();
    // Not the one added since.
    assert_eq!(listed, [("bunny_ears", None)]);
}

#[test]
fn a_deleted_tags_number_is_not_used_again_also_after_an_upgrade() {
    let dir = TempDir::new("library-numbers");
    let file = dir.path().join("library.db");
    // As made before numbers were kept apart.
    let mut library = Library::open_with(&file, &MIGRATIONS[..2]).unwrap();
    let (_, picture) = with_one(&mut library, dir.path());
    // As that version wrote it: today's `tag_for` and `add_tag` need today's
    // layout.
    library
        .db
        .execute(
            "INSERT INTO tags (name, category) VALUES ('sky', 'general')",
            [],
        )
        .unwrap();
    let sky = TagId(library.db.last_insert_rowid());
    library
        .db
        .execute(
            "INSERT INTO picture_tags (picture_id, tag_id, source, confidence) \
             VALUES (?1, ?2, 'hand', 1.0)",
            [picture.0, sky.0],
        )
        .unwrap();
    drop(library);

    let mut library = open(&dir);
    assert_eq!(names(&library, picture), ["sky"]);
    assert_eq!(library.tag_named("sky").unwrap().unwrap().id, sky);
    library
        .edit(|edit| {
            edit.write_tag(sky, None)?;
            // And what pictures said of it went with it.
            assert_eq!(edit.tagging(picture, sky)?, None);
            assert_ne!(edit.tag_for("cloud", Category::General)?, sky);
            Ok(())
        })
        .unwrap();
}

#[test]
fn an_older_library_is_copied_and_then_upgraded() {
    let dir = TempDir::new("library-upgrade");
    let file = dir.path().join("library.db");
    let mut library = open(&dir);
    let (_, picture) = with_one(&mut library, dir.path());
    tag_by_hand(&mut library, picture, "sky");
    drop(library);

    let newer = [MIGRATIONS, &["ALTER TABLE tags ADD COLUMN note TEXT"]].concat();
    let library = Library::open_with(&file, &newer).unwrap();
    assert_eq!(names(&library, picture), ["sky"]);
    library
        .db
        .execute("UPDATE tags SET note = 'new'", [])
        .unwrap();

    // The copy is as the library was.
    let now = MIGRATIONS.len() as u32;
    let prefix = format!("upgrade-from-{now}-");
    let copies = backups(&library.backup_folder(), &prefix).unwrap();
    assert_eq!(copies.len(), 1);
    let copy = Library::open(&copies[0].1).unwrap();
    assert_eq!(names(&copy, picture), ["sky"]);
    drop((copy, library));

    // Already up to date, so it is not copied again.
    drop(Library::open_with(&file, &newer).unwrap());
    let library = open_with_error(&file);
    let now = MIGRATIONS.len() as u32;
    assert!(matches!(
        library,
        Error::Newer { found, supported } if (found, supported) == (now + 1, now)
    ));
}

fn open_with_error(file: &Path) -> Error {
    match Library::open(file) {
        Ok(_) => panic!("{} should not open", file.display()),
        Err(error) => error,
    }
}

#[test]
fn a_library_from_before_saved_searches_gets_them() {
    let dir = TempDir::new("library-first-layout");
    let file = dir.path().join("library.db");
    drop(Library::open_with(&file, &MIGRATIONS[..2]).unwrap());

    let mut library = Library::open(&file).unwrap();
    assert_eq!(library.saved_searches().unwrap(), []);
    library
        .edit(|edit| edit.save_search("cats", "cat"))
        .unwrap();
    assert_eq!(library.saved_searches().unwrap().len(), 1);
}

#[test]
fn a_failed_upgrade_leaves_the_library_as_it_was() {
    let dir = TempDir::new("library-bad-upgrade");
    let file = dir.path().join("library.db");
    let mut library = open(&dir);
    let (_, picture) = with_one(&mut library, dir.path());
    tag_by_hand(&mut library, picture, "sky");
    drop(library);

    for bad in ["this is not SQL", "DELETE FROM tags"] {
        let newer = [MIGRATIONS, &["ALTER TABLE tags ADD COLUMN note TEXT", bad]].concat();
        assert!(Library::open_with(&file, &newer).is_err(), "{bad}");
        assert_eq!(names(&open(&dir), picture), ["sky"]);
    }
}

#[test]
fn a_file_that_is_not_a_library_is_left_alone() {
    let dir = TempDir::new("library-not");
    let other = dir.path().join("other.db");
    Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE theirs (x)")
        .unwrap();
    let before = fs::read(&other).unwrap();
    assert!(matches!(open_with_error(&other), Error::NotALibrary));
    assert_eq!(fs::read(&other).unwrap(), before);

    let text = dir.path().join("notes.txt");
    fs::write(&text, "my notes, which matter to me").unwrap();
    assert!(matches!(open_with_error(&text), Error::Database(_)));
    assert_eq!(fs::read(&text).unwrap(), b"my notes, which matter to me");
}

#[test]
fn a_copy_is_made_once_a_day_and_the_last_few_are_kept() {
    let dir = TempDir::new("library-backups");
    let mut library = open(&dir);
    const DAY: u64 = 24 * 60 * 60;
    let start = 1_000_000_000;
    // Nothing to lose yet.
    assert_eq!(library.backup_if_due_at(start).unwrap(), None);

    let (_, picture) = with_one(&mut library, dir.path());
    let first = library.backup_if_due_at(start).unwrap().unwrap();
    assert_eq!(library.backup_if_due_at(start + DAY - 1).unwrap(), None);
    tag_by_hand(&mut library, picture, "sky");
    for day in 1..10 {
        assert!(
            library
                .backup_if_due_at(start + day * DAY)
                .unwrap()
                .is_some()
        );
    }

    let kept = backups(&library.backup_folder(), "daily-").unwrap();
    assert_eq!(kept.len(), 7);
    assert_eq!(kept[0].0, start + 3 * DAY);
    assert_eq!(kept[6].0, start + 9 * DAY);
    assert!(!first.exists());
    let newest = Library::open(&kept[6].1).unwrap();
    assert_eq!(names(&newest, picture), ["sky"]);
    // By the real clock, years later than any of these.
    assert!(library.backup_if_due().unwrap().is_some());
}

#[test]
fn a_snapshot_never_writes_over_a_file() {
    let dir = TempDir::new("library-snapshot");
    let mut library = open(&dir);
    let (_, picture) = with_one(&mut library, dir.path());
    tag_by_hand(&mut library, picture, "sky");

    let copy = dir.path().join("my copy 写真.db");
    library.snapshot(&copy).unwrap();
    assert_eq!(names(&Library::open(&copy).unwrap(), picture), ["sky"]);

    let theirs = dir.path().join("theirs");
    fs::write(&theirs, "keep").unwrap();
    assert!(matches!(library.snapshot(&theirs), Err(Error::Refused(_))));
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "keep");
}

#[test]
fn two_connections_can_work_on_one_library() {
    let dir = TempDir::new("library-two");
    let mut first = open(&dir);
    let second = open(&dir);
    let (_, picture) = with_one(&mut first, dir.path());
    first
        .edit(|edit| {
            let tag = edit.tag_for("sky", Category::General)?;
            edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
            // Readers carry on, and see nothing half done.
            assert!(second.tags().unwrap().is_empty());
            Ok(())
        })
        .unwrap();
    assert_eq!(names(&second, picture), ["sky"]);
}

#[test]
fn a_relative_path_uses_forward_slashes() {
    let joined: PathBuf = ["a", "b c", "d.png"].iter().collect();
    let path = RelativePath::new(&joined).unwrap();
    assert_eq!(path.as_os_str(), "a/b c/d.png");
    assert_eq!(
        path.under(Path::new("root")),
        Path::new("root").join(joined)
    );
    for bad in ["", "..", "a/../b", "."] {
        assert_eq!(RelativePath::new(Path::new(bad)), None, "{bad:?}");
    }
    assert_eq!(RelativePath::new(&std::env::temp_dir()), None);
}

/// Old archives hold names that are not text. macOS does not allow them.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_text_is_kept_exactly() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = TempDir::new("library-bytes");
    let mut library = open(&dir);
    let folder_path = dir.path().join(OsStr::from_bytes(b"folder \xff"));
    let path = RelativePath::new(Path::new(OsStr::from_bytes(b"\x93\xfa.png"))).unwrap();
    library
        .edit(|edit| {
            let folder = edit.add_folder(&folder_path)?;
            assert_eq!(edit.add_folder(&folder_path)?, folder);
            let picture = edit.add_picture(&still("one"))?;
            edit.record_file(folder, &path, picture, 1)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(library.folders().unwrap()[0].path, folder_path);
    assert_eq!(library.files().unwrap()[0].path, path);
}

#[test]
fn a_new_library_can_be_opened_by_several_threads_at_once() {
    let dir = TempDir::new("open-at-once");
    for round in 0..50 {
        let file = dir.path().join(format!("{round}.db"));
        let start = std::sync::Barrier::new(6);
        std::thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(|| {
                    start.wait();
                    Library::open(&file).unwrap();
                });
            }
        });
    }
}
