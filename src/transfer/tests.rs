use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use image::{Rgb, RgbImage};
use rusqlite::Connection;

use super::export::{self, Progress};
use super::import::{self, Imported, Incoming};
use crate::indexer::Indexer;
use crate::library::{Category, Error, Library, PictureId, Rating, Records, Source, UNVERIFIED};
use crate::searcher::{Changes, Query, Searcher};
use crate::testing::TempDir;

/// One of two computers: a library and its pictures.
struct Computer {
    dir: TempDir,
}

impl Computer {
    fn new(label: &str) -> Self {
        Self {
            dir: TempDir::new(label),
        }
    }

    /// A path as the system writes it, so that it can be compared. A relative
    /// one is in this computer's folder.
    fn path(&self, path: &str) -> PathBuf {
        if Path::new(path).is_absolute() {
            return Path::new(path).components().collect();
        }
        path.split('/')
            .fold(self.dir.path().to_owned(), |all, part| all.join(part))
    }

    fn database(&self) -> PathBuf {
        self.path("data/library.db")
    }

    fn library(&self) -> Library {
        Library::open(&self.database()).unwrap()
    }

    /// A picture that no other `shade` gives.
    fn picture(&self, path: &str, shade: u8) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        RgbImage::from_pixel(3, 2, Rgb([shade, 1, 2]))
            .save_with_format(path, image::ImageFormat::Png)
            .unwrap();
    }

    /// Adds the folders and waits until everything in the library was read.
    fn index(&self, folders: &[&str]) -> Indexer {
        let folders = folders.iter().map(|folder| self.path(folder)).collect();
        let indexer = Indexer::start(self.database(), folders, Changes::none(), || ());
        settle(&indexer);
        indexer
    }

    /// The picture recorded for the file at `path`.
    fn at(&self, path: &str) -> Option<PictureId> {
        let library = self.library();
        let path = self.path(path);
        let folders = library.folders().unwrap();
        let file = library.files().unwrap().into_iter().find(|file| {
            let folder = folders.iter().find(|folder| folder.id == file.folder);
            file.path.under(&folder.unwrap().path) == path
        });
        file.map(|file| file.picture)
    }

    fn tag(&self, path: &str, name: &str) {
        let picture = self.at(path).unwrap();
        self.library()
            .edit(|edit| {
                let tag = edit.tag_for(name, Category::General)?;
                edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
                Ok(())
            })
            .unwrap();
    }

    fn tags(&self, path: &str) -> Vec<String> {
        let picture = self.at(path).unwrap();
        let tags = self.library().tags_of(picture).unwrap();
        tags.into_iter().map(|tagged| tagged.tag.name).collect()
    }

    /// Every picture's tags, by its contents.
    fn everything(&self) -> BTreeMap<[u8; 32], Vec<String>> {
        let library = self.library();
        let pictures = library.pictures().unwrap().into_iter();
        pictures
            .map(|picture| {
                let tags = library.tags_of(picture.id).unwrap().into_iter();
                (picture.hash.0, tags.map(|tagged| tagged.tag.name).collect())
            })
            .collect()
    }

    /// Makes the folders in the file look as another system would have saved
    /// them.
    fn pretend_folders_are(&self, file: &Path, paths: &[&str]) {
        let db = Connection::open(file).unwrap();
        let ids: Vec<i64> = db
            .prepare("SELECT id FROM folders ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(ids.len(), paths.len());
        for (id, path) in ids.into_iter().zip(paths) {
            db.execute("UPDATE folders SET path = ?2 WHERE id = ?1", (id, path))
                .unwrap();
        }
    }
}

fn settle(indexer: &Indexer) {
    let ticket = indexer.rescan();
    let started = Instant::now();
    while !indexer.status().has_done(ticket) {
        assert!(started.elapsed() < Duration::from_secs(60), "stuck");
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(indexer.notices(), Vec::<String>::new());
}

/// Imports on the library's thread, as the window does.
fn apply(indexer: &Indexer, incoming: Incoming) -> Imported {
    let (sender, done) = std::sync::mpsc::channel();
    indexer.run(move |library, changes| {
        let imported = import::apply(library, &incoming, changes);
        sender.send(imported).unwrap();
    });
    let imported = done.recv().unwrap().unwrap();
    settle(indexer);
    imported
}

fn unverified(library: &Library) -> usize {
    let files = library.files().unwrap();
    files
        .iter()
        .filter(|file| file.modified == UNVERIFIED)
        .count()
}

/// The first computer: two folders, with tags on everything.
fn tagged(computer: &Computer) -> Indexer {
    for (path, shade) in [
        ("Art/one.png", 1),
        ("Art/sub/two.png", 2),
        ("Art/sub/three.png", 3),
        ("Art/reused.png", 4),
        ("Photos/five.png", 5),
    ] {
        computer.picture(path, shade);
    }
    let indexer = computer.index(&["Art", "Photos"]);
    computer.tag("Art/one.png", "cat");
    computer.tag("Art/sub/two.png", "dog");
    computer.tag("Art/sub/three.png", "bird");
    computer.tag("Art/reused.png", "fish");
    computer.tag("Photos/five.png", "horse");
    indexer
}

#[test]
fn tags_from_another_systems_folders_find_their_files_again() {
    for (number, foreign) in [
        [r"C:\Users\me\Art", r"D:\Photos"],
        ["/Users/me/Art", "/Volumes/Old Disk/Photos"],
        ["/home/me/art: new?", "/mnt/photos"],
    ]
    .into_iter()
    .enumerate()
    {
        let first = Computer::new(&format!("from-{number}"));
        drop(tagged(&first));
        let out = first.path("out");
        fs::create_dir_all(&out).unwrap();
        let exported = export::tags(&first.library(), &out, "today").unwrap();
        assert_eq!(exported.path, out.join("booru-library today.db"));
        // One file, on its own.
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
        first.pretend_folders_are(&exported.path, &foreign);
        let untouched = fs::read(&exported.path).unwrap();
        // As on a disc that cannot be written to.
        let writable = fs::metadata(&exported.path).unwrap().permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        fs::set_permissions(&exported.path, locked).unwrap();

        // The pictures were copied by hand, some renamed or moved, one not at
        // all, and one name now holds another picture.
        let second = Computer::new(&format!("to-{number}"));
        second.picture("new/Art/one.png", 1);
        second.picture("new/Art/moved/renamed.png", 2);
        second.picture("new/Art/reused.png", 9);
        second.picture("new/Photos/five.png", 5);
        second.picture("new/Art/elsewhere.png", 4);
        let indexer = second.index(&[]);

        let mut incoming = import::read(&second.database(), &exported.path).unwrap();
        assert!(!incoming.with_pictures);
        assert_eq!((incoming.pictures, incoming.tags), (5, 5));
        let old: Vec<_> = incoming.folders.iter().map(|f| f.path.clone()).collect();
        assert_eq!(old, foreign.map(PathBuf::from));
        assert!(incoming.folders.iter().all(|folder| folder.here.is_none()));
        for (folder, here) in incoming.folders.iter_mut().zip(["new/Art", "new/Photos"]) {
            let here = second.path(here);
            folder.there = import::count_there(&here, &folder.files);
            folder.here = Some(here);
        }
        // Two files are where they were, and a third name holds another.
        let there: Vec<_> = incoming.folders.iter().map(|folder| folder.there).collect();
        assert_eq!(there, [2, 1]);

        let imported = apply(&indexer, incoming);
        assert_eq!((imported.found, imported.not_found), (3, 2));
        assert_eq!(imported.merged.new_pictures, 5);
        assert_eq!(second.tags("new/Art/one.png"), ["cat"]);
        assert_eq!(second.tags("new/Art/moved/renamed.png"), ["dog"]);
        assert_eq!(second.tags("new/Photos/five.png"), ["horse"]);
        assert_eq!(second.tags("new/Art/elsewhere.png"), ["fish"]);
        // Not handed on to what took its name.
        assert_eq!(second.tags("new/Art/reused.png"), Vec::<String>::new());
        assert_eq!(unverified(&second.library()), 0);
        // Every tag is kept, also of the picture that is not there.
        let mut after = second.everything();
        after.retain(|_, tags| !tags.is_empty());
        assert_eq!(after, first.everything());
        assert_eq!(fs::read(&exported.path).unwrap(), untouched);
        // Or Windows would not let the folder be removed.
        fs::set_permissions(&exported.path, writable).unwrap();

        // It gets them back when it appears.
        second.picture("new/Art/late.png", 3);
        settle(&indexer);
        assert_eq!(second.tags("new/Art/late.png"), ["bird"]);
        drop(indexer);
        // No copy of the export is left behind.
        let left: Vec<_> = fs::read_dir(second.path("data"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with("import-"))
            .collect();
        assert_eq!(left, Vec::<String>::new());
    }
}

/// Whether the bytes of `file` hold `text` anywhere, also where SQLite no
/// longer looks.
fn holds(file: &Path, text: &str) -> bool {
    let bytes = fs::read(file).unwrap();
    bytes
        .windows(text.len())
        .any(|part| part == text.as_bytes())
}

#[test]
fn an_export_holds_no_folder_path_that_it_no_longer_needs() {
    let first = Computer::new("private");
    drop(tagged(&first));
    // Part of every path on this computer, however it is written.
    let ours = first.dir.path().file_name().unwrap().to_str().unwrap();
    let out = first.path("out");
    fs::create_dir_all(&out).unwrap();

    // With the pictures, the folders in the file are its own.
    let exported = export::with_pictures(&first.library(), &out, "today", &Progress::default())
        .unwrap()
        .unwrap();
    assert!(!holds(&exported.path.join("library.db"), ours));

    // Tags only keeps where the folders are, to find them again, but not where
    // one was that has left the library.
    let library = &mut first.library();
    let folders = library.folders().unwrap();
    let photos = first.path("Photos");
    let removed = folders.iter().find(|folder| folder.path == photos).unwrap();
    library.edit(|edit| edit.remove_folder(removed.id)).unwrap();
    let exported = export::tags(library, &out, "today").unwrap();
    assert!(holds(&exported.path, ours));
    assert!(!holds(&exported.path, "Photos"));
}

#[test]
fn an_export_with_pictures_needs_only_its_file() {
    let first = Computer::new("with-from");
    let indexer = tagged(&first);
    let mut extra = Vec::new();
    let mut tells_case_apart = false;
    if cfg!(unix) {
        // Names that Windows would not take.
        for (path, shade, tag) in [
            ("Art/what?: yes.png", 6, "question"),
            ("Art/con.png", 7, "device"),
            ("Art/a*b/Case.png", 8, "upper"),
        ] {
            first.picture(path, shade);
            extra.push((path, tag));
        }
        // And two that it takes for one, where the disk holds both.
        tells_case_apart = !first.path("Art/a*b/case.png").exists();
        if tells_case_apart {
            first.picture("Art/a*b/case.png", 10);
            extra.push(("Art/a*b/case.png", "lower"));
        }
        settle(&indexer);
        for (path, tag) in &extra {
            first.tag(path, tag);
        }
    }
    drop(indexer);
    // Point `BOORU_TEST_DRIVE` at an empty folder on a drive to try one there.
    let real = std::env::var_os("BOORU_TEST_DRIVE").map(PathBuf::from);
    let drive = real.clone().unwrap_or_else(|| first.path("drive"));
    fs::create_dir_all(&drive).unwrap();
    let progress = Progress::default();
    let exported = export::with_pictures(&first.library(), &drive, "today", &progress)
        .unwrap()
        .unwrap();
    let count = 5 + extra.len();
    assert_eq!((exported.copied, exported.unread), (count, 0));
    assert_eq!(progress.done.load(Ordering::Relaxed), count);
    assert_eq!(exported.path, drive.join("booru-library today"));
    // A second one is put beside it, not over it.
    let again = export::with_pictures(&first.library(), &drive, "today", &Progress::default())
        .unwrap()
        .unwrap();
    assert_eq!(again.path, drive.join("booru-library today (2)"));

    // Carried somewhere else.
    let second = Computer::new("with-to");
    let kept = match &real {
        Some(drive) => drive.join("carried"),
        None => second.path("kept/export"),
    };
    fs::create_dir_all(kept.parent().unwrap()).unwrap();
    fs::rename(&exported.path, &kept).unwrap();
    // Renamed and removed on the way.
    fs::rename(
        kept.join("pictures/Art/one.png"),
        kept.join("pictures/Art/uno.png"),
    )
    .unwrap();
    fs::remove_file(kept.join("pictures/Art/sub/two.png")).unwrap();

    let indexer = second.index(&[]);
    let incoming = import::read(&second.database(), &kept.join("library.db")).unwrap();
    assert!(incoming.with_pictures);
    let imported = apply(&indexer, incoming);
    assert_eq!((imported.found, imported.not_found), (count - 2, 2));

    let art = kept.join("pictures").join("Art");
    let art = art.to_str().unwrap();
    assert_eq!(second.tags(&format!("{art}/uno.png")), ["cat"]);
    assert_eq!(second.tags(&format!("{art}/sub/three.png")), ["bird"]);
    let photos = kept.join("pictures").join("Photos").join("five.png");
    assert_eq!(second.tags(photos.to_str().unwrap()), ["horse"]);
    if cfg!(unix) {
        assert_eq!(second.tags(&format!("{art}/what__ yes.png")), ["question"]);
        assert_eq!(second.tags(&format!("{art}/_con.png")), ["device"]);
        assert_eq!(second.tags(&format!("{art}/a_b/Case.png")), ["upper"]);
        if tells_case_apart {
            assert_eq!(second.tags(&format!("{art}/a_b/case (2).png")), ["lower"]);
        }
        // The originals are as they were.
        assert!(first.path("Art/what?: yes.png").is_file());
    }
    assert_eq!(unverified(&second.library()), 0);
    let mut after = second.everything();
    after.retain(|_, tags| !tags.is_empty());
    assert_eq!(after, first.everything());

    // Again changes nothing.
    let before = (second.everything(), second.library().files().unwrap());
    let incoming = import::read(&second.database(), &kept.join("library.db")).unwrap();
    let imported = apply(&indexer, incoming);
    let merged = imported.merged;
    assert_eq!((merged.new_pictures, merged.new_tags), (0, 0));
    assert_eq!(second.everything(), before.0);
    assert_eq!(second.library().files().unwrap(), before.1);
    assert_eq!(second.library().folders().unwrap().len(), 2);
    if let Some(drive) = real {
        fs::remove_dir_all(drive.join("carried")).unwrap();
        fs::remove_dir_all(again.path).unwrap();
    }
}

#[test]
fn a_folder_that_is_not_tagged_by_itself_stays_that_way() {
    let first = Computer::new("switch-from");
    let indexer = tagged(&first);
    let switched_off = |library: &Library| {
        let folders = library.folders().unwrap();
        let tagged = library.tagged_folders().unwrap();
        folders
            .into_iter()
            .filter(|folder| !tagged.contains(&folder.id))
            .map(|folder| folder.path.file_name().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let mut library = first.library();
    let art = library.folders().unwrap()[0].clone();
    library
        .edit(|edit| edit.set_tag_new(art.id, false))
        .unwrap();
    let off = switched_off(&library);
    assert_eq!(off.len(), 1);
    drop(indexer);
    let drive = first.path("drive");
    fs::create_dir_all(&drive).unwrap();
    let exported = export::with_pictures(&library, &drive, "today", &Progress::default())
        .unwrap()
        .unwrap();

    let second = Computer::new("switch-to");
    let indexer = second.index(&[]);
    let file = exported.path.join("library.db");
    let incoming = import::read(&second.database(), &file).unwrap();
    apply(&indexer, incoming);
    assert_eq!(switched_off(&second.library()), off);
}

#[test]
fn merging_keeps_what_this_computer_says() {
    let first = Computer::new("merge-from");
    let second = Computer::new("merge-to");
    for computer in [&first, &second] {
        computer.picture("p/both.png", 1);
        computer.picture("p/other.png", 2);
    }
    let theirs = first.index(&["p"]);
    let ours = second.index(&["p"]);
    drop(theirs);
    let (both, other) = ("p/both.png", "p/other.png");

    first.tag(both, "from_them");
    first.tag(both, "taken_off_here");
    first.tag(both, "neko");
    first.tag(other, "blue_sky");
    let (a, b) = (first.at(both).unwrap(), first.at(other).unwrap());
    first
        .library()
        .edit(|edit| {
            edit.set_rating(a, Some(Rating::Explicit), &Source::Hand)?;
            edit.set_stars(a, 2)?;
            edit.set_favorite(a, true)?;
            edit.set_rating(b, Some(Rating::Sensitive), &Source::Hand)?;
            edit.set_stars(b, 4)?;
            let sky = edit.tag_for("sky", Category::Meta)?;
            let blue = edit.tag_for("blue_sky", Category::General)?;
            edit.add_implication(blue, sky)?;
            edit.add_alias("azure", blue)?;
            // Already a tag on the other computer.
            edit.add_alias("kitten", sky)?;
            // A loop with what is there.
            let one = edit.tag_for("one", Category::General)?;
            let two = edit.tag_for("two", Category::General)?;
            edit.add_implication(one, two)?;
            Ok(())
        })
        .unwrap();

    second.tag(both, "from_here");
    second.tag(both, "taken_off_here");
    let a = second.at(both).unwrap();
    second
        .library()
        .edit(|edit| {
            let off = edit.tag_for("taken_off_here", Category::General)?;
            edit.remove_tag(a, off)?;
            let cat = edit.tag_for("cat", Category::General)?;
            edit.add_alias("neko", cat)?;
            edit.tag_for("kitten", Category::General)?;
            edit.set_rating(a, Some(Rating::General), &Source::Hand)?;
            edit.set_stars(a, 5)?;
            let one = edit.tag_for("one", Category::General)?;
            let two = edit.tag_for("two", Category::General)?;
            edit.add_implication(two, one)?;
            Ok(())
        })
        .unwrap();

    let out = first.path("out");
    fs::create_dir_all(&out).unwrap();
    let exported = export::tags(&first.library(), &out, "today").unwrap();
    let mut incoming = import::read(&second.database(), &exported.path).unwrap();
    // It is in another place here, which has to be pointed at.
    incoming.folders[0].here = Some(second.path("p"));
    let files = second.library().files().unwrap();
    apply(&ours, incoming);

    // The files were here already, and are recorded as they were.
    assert_eq!(second.library().files().unwrap(), files);
    assert_eq!(second.tags(both), ["cat", "from_here", "from_them"]);
    assert_eq!(second.tags(other), ["blue_sky"]);
    let library = second.library();
    let picture = |path| library.picture(second.at(path).unwrap()).unwrap().unwrap();
    let merged = picture(both);
    assert_eq!(merged.rating, Some(Rating::General));
    assert_eq!((merged.stars, merged.favorite), (5, true));
    let merged = picture(other);
    assert_eq!(merged.rating, Some(Rating::Sensitive));
    assert_eq!(merged.stars, 4);
    let id = |name| library.tag_named(name).unwrap().unwrap().id;
    assert_eq!(id("azure"), id("blue_sky"));
    assert_eq!(id("neko"), id("cat"));
    assert_ne!(id("kitten"), id("sky"));
    assert_eq!(
        library.tag_named("sky").unwrap().unwrap().category,
        Category::Meta
    );
    let implied: Vec<_> = library.implications().unwrap();
    assert_eq!(implied.len(), 2);
    assert!(
        implied
            .iter()
            .any(|i| (i.tag, i.implies) == (id("blue_sky"), id("sky")))
    );
    assert!(
        implied
            .iter()
            .any(|i| (i.tag, i.implies) == (id("two"), id("one")))
    );
    // What it was before is kept.
    let before = Library::open(&library.backup_folder().join("before-import.db")).unwrap();
    assert_eq!(before.tags_of(a).unwrap().len(), 1);
}

#[test]
fn what_is_not_a_library_or_is_too_new_is_refused() {
    let computer = Computer::new("refused");
    drop(computer.index(&[]));
    let file = computer.path("other.db");
    let read = || import::read(&computer.database(), &file).map(|_| ());

    for contents in [&b""[..], b"not a database, but long enough to look at"] {
        fs::write(&file, contents).unwrap();
        assert!(matches!(read(), Err(Error::NotALibrary)), "{contents:?}");
        assert_eq!(fs::read(&file).unwrap(), contents);
    }
    fs::remove_file(&file).unwrap();
    let db = Connection::open(&file).unwrap();
    db.execute_batch("CREATE TABLE theirs (a)").unwrap();
    drop(db);
    assert!(matches!(read(), Err(Error::NotALibrary)));

    fs::remove_file(&file).unwrap();
    computer.library().snapshot(&file).unwrap();
    Connection::open(&file)
        .unwrap()
        .pragma_update(None, "user_version", 999)
        .unwrap();
    let error = read().unwrap_err();
    assert!(matches!(error, Error::Newer { found: 999, .. }));
    assert!(error.to_string().contains("newer version"), "{error}");
}

#[test]
fn an_export_with_pictures_whose_pictures_are_gone_says_so() {
    let first = Computer::new("gone");
    drop(tagged(&first));
    let drive = first.path("drive");
    fs::create_dir_all(&drive).unwrap();
    let exported = export::with_pictures(&first.library(), &drive, "today", &Progress::default())
        .unwrap()
        .unwrap();
    let alone = first.path("alone.db");
    fs::copy(exported.path.join("library.db"), &alone).unwrap();
    let second = Computer::new("gone-to");
    drop(second.index(&[]));
    let error = import::read(&second.database(), &alone).map(|_| ());
    assert!(matches!(error, Err(Error::Refused(_))));
}

#[test]
fn an_export_that_stops_or_would_copy_itself_leaves_nothing() {
    let computer = Computer::new("stopped");
    drop(tagged(&computer));
    let drive = computer.path("drive");
    fs::create_dir_all(&drive).unwrap();
    let progress = Progress::default();
    progress.cancel.store(true, Ordering::Relaxed);
    let stopped = export::with_pictures(&computer.library(), &drive, "today", &progress);
    assert!(stopped.unwrap().is_none());
    let inside = computer.path("Art/sub");
    let refused =
        export::with_pictures(&computer.library(), &inside, "today", &Progress::default());
    assert!(matches!(refused, Err(Error::Refused(_))));
    assert_eq!(fs::read_dir(&drive).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&inside).unwrap().count(), 2);

    // A folder that is not there is left out, and said.
    fs::remove_dir_all(computer.path("Photos")).unwrap();
    let exported =
        export::with_pictures(&computer.library(), &drive, "today", &Progress::default())
            .unwrap()
            .unwrap();
    assert_eq!(exported.not_found, [computer.path("Photos")]);
    let copy = Library::open(&exported.path.join("library.db")).unwrap();
    assert_eq!(copy.folders().unwrap().len(), 1);
    // Its picture and tags are still in the export.
    let five = copy.tag_named("horse").unwrap();
    assert!(five.is_some());
    assert_eq!(copy.pictures().unwrap().len(), 5);
}

#[test]
fn searching_finds_what_was_imported() {
    let first = Computer::new("search-from");
    drop(tagged(&first));
    let out = first.path("out");
    fs::create_dir_all(&out).unwrap();
    let exported = export::tags(&first.library(), &out, "today").unwrap();

    // The second computer has one of the pictures, with nothing said of it.
    let second = Computer::new("search-to");
    second.picture("Art/one.png", 1);
    let searcher = Searcher::start(second.database(), || ());
    let indexer = Indexer::start(
        second.database(),
        vec![second.path("Art")],
        searcher.changes(),
        || (),
    );
    settle(&indexer);
    searcher.listing(indexer.status().listing.unwrap());
    // A new search each time: one already shown is kept as it was.
    let search = |number, count| {
        searcher.search(Some(Query {
            number,
            text: "cat".to_owned(),
            seed: 1,
        }));
        let started = Instant::now();
        loop {
            let found = searcher.take_found().filter(|found| found.number == number);
            if let Some(found) = found {
                // A tag the library does not know is a mistake in the search.
                let files = found.results.map_or(0, |results| results.files.len());
                assert_eq!(files, count);
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(60), "stuck");
            thread::sleep(Duration::from_millis(2));
        }
    };
    search(1, 0);
    let incoming = import::read(&second.database(), &exported.path).unwrap();
    apply(&indexer, incoming);
    search(2, 1);
}
