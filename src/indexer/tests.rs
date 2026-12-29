use crate::searcher::Changes;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use image::{Rgb, RgbImage};

use super::*;
use crate::library::{Category, Kind, Rating, Source};
use crate::testing::TempDir;

struct Test {
    dir: TempDir,
}

impl Test {
    fn new(label: &str) -> Self {
        Self {
            dir: TempDir::new(label),
        }
    }

    fn path(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    /// A file holding `contents`, which need not be a picture.
    fn write(&self, path: &str, contents: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn rename(&self, from: &str, to: &str) {
        let to = self.path(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::rename(self.path(from), to).unwrap();
    }

    /// Opens the library as at the start of the app, and waits until it has
    /// looked at everything.
    fn start(&self, add: &[&str]) -> Indexer {
        let add = add.iter().map(|folder| self.path(folder)).collect();
        let indexer = Indexer::start(self.path("data/library.db"), add, Changes::none(), || ());
        settle(&indexer);
        indexer
    }

    fn library(&self) -> Library {
        Library::open(&self.path("data/library.db")).unwrap()
    }

    /// The record of the file at `path`, in whichever folder holds it.
    fn record(&self, path: &str) -> Option<crate::library::FileRecord> {
        let library = self.library();
        let path = self.path(path);
        let folders = library.folders().unwrap();
        library.files().unwrap().into_iter().find(|file| {
            let folder = folders.iter().find(|folder| folder.id == file.folder);
            file.path.under(&folder.unwrap().path) == path
        })
    }

    fn tag(&self, path: &str, name: &str) {
        let picture = self.record(path).unwrap().picture;
        self.library()
            .edit(|edit| {
                let tag = edit.tag_for(name, Category::General)?;
                edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
                Ok(())
            })
            .unwrap();
    }

    fn tags(&self, path: &str) -> Vec<String> {
        let picture = self.record(path).unwrap().picture;
        let tags = self.library().tags_of(picture).unwrap();
        tags.into_iter().map(|tagged| tagged.tag.name).collect()
    }

    /// The listed files, relative to the test's folder.
    fn listed(&self, indexer: &Indexer) -> Vec<String> {
        let listing = indexer.status().listing.unwrap();
        assert_eq!(listing.files.len(), listing.marks.len());
        listing
            .files
            .iter()
            .map(|file| {
                let file = file.strip_prefix(self.dir.path()).unwrap();
                file.to_string_lossy().replace('\\', "/")
            })
            .collect()
    }
}

/// Waits until everything asked for has been done.
fn settle(indexer: &Indexer) -> Status {
    let start = Instant::now();
    loop {
        let status = indexer.status();
        assert_eq!(status.failed, None);
        if status.settled == indexer.sent.get() + 1 && status.activity == Activity::Idle {
            return status;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "timed out");
        thread::sleep(Duration::from_millis(2));
    }
}

fn counts(status: &Status) -> Vec<(usize, usize, bool)> {
    let folder = |folder: &FolderStatus| (folder.files, folder.missing, folder.found);
    status.folders.iter().map(folder).collect()
}

#[test]
fn a_folder_is_added_with_its_subfolders_and_not_read_twice() {
    let test = Test::new("indexer-add");
    let picture = RgbImage::from_pixel(8, 4, Rgb([1, 2, 3]));
    test.write("pictures/sub folder/deeper/.keep", "");
    picture.save(test.path("pictures/b.png")).unwrap();
    picture
        .save(test.path("pictures/sub folder/deeper/c.png"))
        .unwrap();
    test.write("pictures/A.jpg", "not really a picture");
    test.write("pictures/sub.gif", "nor this");
    test.write("pictures/notes.txt", "not an image at all");

    let indexer = test.start(&["pictures"]);
    let order = [
        "pictures/A.jpg",
        "pictures/b.png",
        "pictures/sub folder/deeper/c.png",
        "pictures/sub.gif",
    ];
    assert_eq!(test.listed(&indexer), order);
    let status = indexer.status();
    assert_eq!(status.read, 4);
    assert_eq!(counts(&status), [(4, 0, true)]);
    assert!(indexer.notices().is_empty());

    // Copies are one picture, and a broken file is recorded too.
    let library = test.library();
    let pictures = library.pictures().unwrap();
    assert_eq!(pictures.len(), 3);
    let copy = test.record("pictures/b.png").unwrap();
    assert_eq!(library.files_of(copy.picture).unwrap().len(), 2);
    let copy = library.picture(copy.picture).unwrap().unwrap();
    assert_eq!((copy.width, copy.height, copy.kind), (8, 4, Kind::Png));
    let broken = test.record("pictures/A.jpg").unwrap().picture;
    let broken = library.picture(broken).unwrap().unwrap();
    assert_eq!(
        (broken.width, broken.height, broken.kind),
        (0, 0, Kind::Jpeg)
    );
    indexer.close();

    // A second start reads nothing, and adding the folder again does nothing.
    let indexer = test.start(&["pictures"]);
    assert_eq!(test.listed(&indexer), order);
    assert_eq!(indexer.status().read, 0);
    assert_eq!(counts(&indexer.status()), [(4, 0, true)]);
    indexer.rescan();
    assert_eq!(settle(&indexer).read, 0);
    indexer.close();
}

#[test]
fn moved_and_removed_files_keep_their_tags() {
    let test = Test::new("indexer-moved");
    test.write("one/a.png", "first");
    test.write("one/b.png", "second one");
    test.write("two/c.png", "the third of them");
    let indexer = test.start(&["one", "two"]);
    test.tag("one/a.png", "cat");
    test.tag("one/b.png", "dog");

    // Into a subfolder, and into another folder.
    test.rename("one/a.png", "one/sub/renamed.png");
    test.rename("one/b.png", "two/b.png");
    indexer.rescan();
    let status = settle(&indexer);
    assert_eq!(test.tags("one/sub/renamed.png"), ["cat"]);
    assert_eq!(test.tags("two/b.png"), ["dog"]);
    assert_eq!(counts(&status), [(1, 0, true), (2, 0, true)]);
    assert!(test.record("one/a.png").is_none());
    assert_eq!(status.read, 5);

    // Gone while the app is closed, and then back.
    indexer.close();
    test.rename("two/b.png", "elsewhere.png");
    let indexer = test.start(&[]);
    assert_eq!(counts(&indexer.status()), [(1, 0, true), (1, 1, true)]);
    assert_eq!(test.listed(&indexer), ["one/sub/renamed.png", "two/c.png"]);
    assert!(test.record("two/b.png").unwrap().missing);
    assert_eq!(test.tags("two/b.png"), ["dog"]);

    test.rename("elsewhere.png", "two/b.png");
    indexer.rescan();
    let status = settle(&indexer);
    assert_eq!(counts(&status), [(1, 0, true), (2, 0, true)]);
    // It is as it was, so it is not read.
    assert_eq!(status.read, 0);
    assert_eq!(test.tags("two/b.png"), ["dog"]);
    indexer.close();
}

#[test]
fn an_edited_file_keeps_what_was_said_about_it() {
    let test = Test::new("indexer-edited");
    test.write("pictures/a.png", "first");
    let indexer = test.start(&["pictures"]);
    test.tag("pictures/a.png", "cat");
    test.tag("pictures/a.png", "hat");
    let before = test.record("pictures/a.png").unwrap().picture;
    test.library()
        .edit(|edit| {
            let hat = edit.tag_for("hat", Category::General)?;
            edit.remove_tag(before, hat)?;
            edit.set_rating(before, Some(Rating::General), &Source::Hand)?;
            edit.set_stars(before, 4)?;
            edit.set_favorite(before, true)
        })
        .unwrap();

    test.write("pictures/a.png", "first, and then edited");
    indexer.rescan();
    settle(&indexer);
    let after = test.record("pictures/a.png").unwrap().picture;
    assert_ne!(after, before);
    assert_eq!(test.tags("pictures/a.png"), ["cat"]);
    let library = test.library();
    let new = library.picture(after).unwrap().unwrap();
    let old = library.picture(before).unwrap().unwrap();
    assert_eq!(
        (new.rating, new.stars, new.favorite, new.added),
        (Some(Rating::General), 4, true, old.added)
    );
    // The tag taken off stays off, whatever a tagger says.
    let hat = library.tag_named("hat").unwrap().unwrap().id;
    assert!(library.tagging(after, hat).unwrap().unwrap().removed);
    indexer.close();
}

#[test]
fn tags_do_not_pass_to_a_file_that_took_anothers_name() {
    let test = Test::new("indexer-replaced");
    test.write("pictures/shot.png", "first");
    test.write("pictures/x.png", "picture x");
    test.write("pictures/y.png", "the picture called y");
    let indexer = test.start(&["pictures"]);
    test.tag("pictures/shot.png", "cat");
    test.tag("pictures/x.png", "ex");

    // Renamed, with another file now under the old name.
    test.rename("pictures/shot.png", "pictures/kept.png");
    test.write("pictures/shot.png", "something else entirely");
    // And two files that swapped names.
    test.rename("pictures/x.png", "pictures/between");
    test.rename("pictures/y.png", "pictures/x.png");
    test.rename("pictures/between", "pictures/y.png");
    indexer.rescan();
    settle(&indexer);
    assert_eq!(test.tags("pictures/kept.png"), ["cat"]);
    assert_eq!(test.tags("pictures/shot.png"), Vec::<String>::new());
    assert_eq!(test.tags("pictures/y.png"), ["ex"]);
    assert_eq!(test.tags("pictures/x.png"), Vec::<String>::new());
    indexer.close();
}

#[test]
fn a_file_moved_over_another_is_not_left_as_missing() {
    let test = Test::new("indexer-over");
    test.write("pictures/a.png", "first");
    test.write("pictures/b.png", "second one");
    let indexer = test.start(&["pictures"]);
    test.tag("pictures/a.png", "cat");

    test.rename("pictures/a.png", "pictures/b.png");
    indexer.rescan();
    let status = settle(&indexer);
    assert_eq!(counts(&status), [(1, 0, true)]);
    assert!(test.record("pictures/a.png").is_none());
    assert_eq!(test.tags("pictures/b.png"), ["cat"]);
    indexer.close();
}

#[test]
fn a_folder_that_moved_can_be_pointed_at() {
    let test = Test::new("indexer-relocated");
    test.write("old/a.png", "first");
    test.write("old/sub/b.png", "second one");
    test.write("other/c.png", "the third of them");
    let indexer = test.start(&["old", "other"]);
    test.tag("old/a.png", "cat");
    indexer.close();

    test.rename("old", "new");
    let indexer = test.start(&[]);
    // Not found, so nothing about its files is changed.
    let status = indexer.status();
    assert_eq!(counts(&status), [(0, 0, false), (1, 0, true)]);
    assert_eq!(test.listed(&indexer), ["other/c.png"]);
    let old = status.folders[0].id;
    assert!(
        !test
            .library()
            .files_in(old)
            .unwrap()
            .iter()
            .any(|file| file.missing)
    );

    indexer.relocate(old, test.path("other"));
    settle(&indexer);
    assert_eq!(indexer.notices().len(), 1);

    indexer.relocate(old, test.path("new"));
    let status = settle(&indexer);
    assert_eq!(counts(&status), [(2, 0, true), (1, 0, true)]);
    assert_eq!(
        test.listed(&indexer),
        ["new/a.png", "new/sub/b.png", "other/c.png"]
    );
    assert_eq!(status.read, 0);
    assert_eq!(test.tags("new/a.png"), ["cat"]);
    assert!(indexer.notices().is_empty());
    indexer.close();
}

#[test]
fn a_removed_folder_keeps_its_tags_and_its_files() {
    let test = Test::new("indexer-removed");
    test.write("pictures/a.png", "first");
    let indexer = test.start(&["pictures"]);
    test.tag("pictures/a.png", "cat");

    indexer.remove(indexer.status().folders[0].id);
    let status = settle(&indexer);
    assert!(status.folders.is_empty() && test.listed(&indexer).is_empty());
    assert_eq!(
        fs::read_to_string(test.path("pictures/a.png")).unwrap(),
        "first"
    );

    indexer.add(vec![test.path("pictures")]);
    settle(&indexer);
    assert_eq!(test.tags("pictures/a.png"), ["cat"]);
    indexer.close();
}

#[test]
fn folders_inside_one_another_do_not_list_a_file_twice() {
    let test = Test::new("indexer-nested");
    test.write("all/some/a.png", "first");
    test.write("all/b.png", "second one");
    test.write("all/.hidden/c.png", "the third of them");
    let indexer = test.start(&["all/some", "all/.hidden"]);
    test.tag("all/some/a.png", "cat");
    assert_eq!(indexer.status().read, 2);

    // Takes over the folder inside it, without reading its files again. The
    // hidden one stays, as walking `all` does not get to it.
    indexer.add(vec![test.path("all")]);
    let status = settle(&indexer);
    assert_eq!(status.read, 3);
    assert_eq!(counts(&status), [(1, 0, true), (2, 0, true)]);
    assert_eq!(
        test.listed(&indexer),
        ["all/.hidden/c.png", "all/b.png", "all/some/a.png"]
    );
    assert_eq!(test.tags("all/some/a.png"), ["cat"]);
    assert!(indexer.notices().is_empty());

    // Already in it, not a folder, and not there.
    indexer.add(vec![
        test.path("all/some"),
        test.path("all/b.png"),
        test.path("nowhere"),
    ]);
    let status = settle(&indexer);
    assert_eq!(status.folders.len(), 2);
    let notices = indexer.notices();
    assert_eq!(notices.len(), 3);
    assert!(notices[0].contains("already in the library"), "{notices:?}");
    assert!(notices[1].contains("is not a folder"), "{notices:?}");
    indexer.close();
}

#[test]
fn a_library_that_cannot_be_opened_says_why() {
    let test = Test::new("indexer-broken");
    test.write(
        "data/library.db",
        "this is not a database, but it is long enough to tell",
    );
    let indexer = Indexer::start(
        test.path("data/library.db"),
        Vec::new(),
        Changes::none(),
        || (),
    );
    let start = Instant::now();
    while indexer.status().failed.is_none() {
        assert!(start.elapsed() < Duration::from_secs(60), "timed out");
        thread::sleep(Duration::from_millis(2));
    }
    indexer.add(vec![Path::new("anything").to_owned()]);
    indexer.close();
}

/// Waits until `done`, without having asked for anything.
fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "timed out: {what}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

impl Test {
    /// A folder `pictures` with one file, added and watched.
    fn watching(label: &str) -> (Self, Indexer, FolderId) {
        let test = Self::new(label);
        test.write("pictures/a.png", "a");
        let indexer = test.start(&["pictures"]);
        let folder = indexer.status().folders[0].id;
        assert!(!indexer.status().folders[0].watched);
        indexer.watch(folder, true);
        assert!(indexer.status().folders[0].watched);
        until("the switch", || {
            test.library().watched_folders().unwrap() == [folder]
        });
        (test, indexer, folder)
    }

    /// Waits until these are listed and recorded.
    fn arrives(&self, indexer: &Indexer, files: &[&str]) {
        until(&format!("{files:?}"), || {
            self.listed(indexer) == files && files.iter().all(|file| self.record(file).is_some())
        });
    }
}

#[test]
fn a_watched_folder_takes_in_what_appears_and_notices_what_goes() {
    let (test, indexer, folder) = Test::watching("watch-new");

    test.write("pictures/b.png", "b");
    test.arrives(&indexer, &["pictures/a.png", "pictures/b.png"]);
    test.write("pictures/sub/deeper/c.png", "c");
    let all = [
        "pictures/a.png",
        "pictures/b.png",
        "pictures/sub/deeper/c.png",
    ];
    test.arrives(&indexer, &all);
    // Also into a folder that appeared while it was watched.
    test.write("pictures/sub/deeper/d.png", "d");
    test.arrives(
        &indexer,
        &[all[0], all[1], all[2], "pictures/sub/deeper/d.png"],
    );

    test.tag("pictures/b.png", "kept");
    test.rename("pictures/b.png", "pictures/sub/b.png");
    test.arrives(
        &indexer,
        &[
            "pictures/a.png",
            "pictures/sub/b.png",
            "pictures/sub/deeper/c.png",
            "pictures/sub/deeper/d.png",
        ],
    );
    assert_eq!(test.tags("pictures/sub/b.png"), ["kept"]);

    fs::remove_dir_all(test.path("pictures/sub")).unwrap();
    until("removal", || test.listed(&indexer) == ["pictures/a.png"]);
    assert_eq!(indexer.status().folders[0].missing, 3);

    // Off again, it takes a check.
    indexer.watch(folder, false);
    until("the switch", || {
        test.library().watched_folders().unwrap().is_empty()
    });
    test.write("pictures/e.png", "e");
    thread::sleep(Duration::from_secs(3));
    assert_eq!(test.listed(&indexer), ["pictures/a.png"]);
    indexer.rescan();
    settle(&indexer);
    assert_eq!(test.listed(&indexer), ["pictures/a.png", "pictures/e.png"]);
    indexer.close();
}

#[test]
fn a_file_still_being_written_is_not_taken_in_until_it_is_whole() {
    use std::io::Write;

    let (test, indexer, _) = Test::watching("watch-half");
    let mut file = fs::File::create(test.path("pictures/b.png")).unwrap();
    for _ in 0..12 {
        file.write_all(b"more").unwrap();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(test.listed(&indexer), ["pictures/a.png"]);
        assert!(test.record("pictures/b.png").is_none());
    }
    drop(file);
    test.arrives(&indexer, &["pictures/a.png", "pictures/b.png"]);
    assert_eq!(indexer.status().read, 2, "read once it was whole");
    indexer.close();
}

#[test]
fn watching_is_kept_between_starts_and_outlasts_the_folder() {
    let (test, indexer, _) = Test::watching("watch-again");
    indexer.close();

    let indexer = test.start(&[]);
    assert!(indexer.status().folders[0].watched);
    test.write("pictures/b.png", "b");
    test.arrives(&indexer, &["pictures/a.png", "pictures/b.png"]);

    test.rename("pictures", "elsewhere");
    until("gone", || !indexer.status().folders[0].found);
    assert!(test.listed(&indexer).is_empty());
    test.rename("elsewhere", "pictures");
    until("back", || indexer.status().folders[0].found);
    test.arrives(&indexer, &["pictures/a.png", "pictures/b.png"]);
    test.write("pictures/c.png", "c");
    test.arrives(
        &indexer,
        &["pictures/a.png", "pictures/b.png", "pictures/c.png"],
    );
    indexer.close();
}

#[test]
fn a_folder_that_takes_in_a_watched_one_is_watched() {
    let (test, indexer, _) = Test::watching("watch-absorb");
    indexer.close();
    let indexer = test.start(&["."]);
    assert_eq!(indexer.status().folders.len(), 1);
    assert!(indexer.status().folders[0].watched);
    indexer.close();
}

#[test]
fn files_are_found_again_in_a_new_listing() {
    let listing = |names: &str| Listing {
        files: names.chars().map(|name| name.to_string().into()).collect(),
        marks: Vec::new(),
    };
    for (before, after) in [
        ("", "ab"),
        ("ab", ""),
        ("abc", "abc"),
        ("abc", "xabc"),
        ("abc", "abxc"),
        ("abc", "abcx"),
        ("abcd", "acd"),
        ("abcd", "abc"),
        ("abcde", "xbdacey"),
        ("aaa", "aa"),
    ] {
        let (old, new) = (listing(before), listing(after));
        let places = new.places_of(&old);
        for place in 0..=before.len() {
            let file = before.chars().nth(place);
            let there = file.and_then(|file| after.find(file));
            // The same name twice does not happen, so either will do.
            if before != "aaa" {
                assert_eq!(places(place), there, "{before} {after} {place}");
            } else {
                assert!(places(place).is_none_or(|place| place < after.len()));
            }
        }
    }
}

/// Folders named `nas...` are on a network drive. While there is a file
/// `stalled` beside one, its server does not answer.
fn network_drives() -> Drives {
    Drives {
        remote: apart::named_as_remote,
        answer: |path| {
            let Some(nas) = path.ancestors().find(|part| {
                let name = part.file_name();
                name.is_some_and(|name| name.to_string_lossy().starts_with("nas"))
            }) else {
                return;
            };
            let stalled = nas.with_file_name("stalled");
            let start = Instant::now();
            while stalled.exists() && start.elapsed() < Duration::from_secs(120) {
                thread::sleep(Duration::from_millis(5));
            }
        },
    }
}

impl Test {
    fn start_with_network(&self, add: &[&str]) -> Indexer {
        let add = add.iter().map(|folder| self.path(folder)).collect();
        let file = self.path("data/library.db");
        let indexer = Indexer::start_on(network_drives(), file, add, Changes::none(), || ());
        settle(&indexer);
        indexer
    }

    fn stall(&self) {
        self.write("stalled", "");
    }

    fn answer_again(&self) {
        fs::remove_file(self.path("stalled")).unwrap();
    }

    fn folder(&self, indexer: &Indexer, path: &str) -> FolderStatus {
        let path = self.path(path);
        let folders = indexer.status().folders;
        let folder = folders.iter().find(|folder| folder.path == path);
        folder.unwrap().clone()
    }

    /// A watched folder `local` and a watched one `nas`, with a file each.
    fn with_a_network_folder(label: &str) -> (Self, Indexer) {
        let test = Self::new(label);
        test.write("local/a.png", "a");
        test.write("nas/n.png", "on the server");
        let indexer = test.start_with_network(&["local", "nas"]);
        for path in ["local", "nas"] {
            indexer.watch(test.folder(&indexer, path).id, true);
        }
        until("the switches", || {
            test.library().watched_folders().unwrap().len() == 2
        });
        (test, indexer)
    }
}

#[test]
fn a_folder_on_a_network_drive_is_looked_after_like_the_others() {
    let (test, indexer) = Test::with_a_network_folder("apart-watched");
    test.write("nas/sub/b.png", "new on the server");
    test.arrives(&indexer, &["local/a.png", "nas/n.png", "nas/sub/b.png"]);
    test.tag("nas/sub/b.png", "kept");

    test.rename("nas/sub/b.png", "nas/c.png");
    test.arrives(&indexer, &["local/a.png", "nas/c.png", "nas/n.png"]);
    assert_eq!(test.tags("nas/c.png"), ["kept"]);

    test.write("nas/n.png", "on the server, and edited");
    test.write("nas/d.png", "by the check");
    indexer.rescan();
    settle(&indexer);
    let all = ["local/a.png", "nas/c.png", "nas/d.png", "nas/n.png"];
    assert_eq!(test.listed(&indexer), all);
    assert_eq!(indexer.status().read, 6);

    indexer.remove(test.folder(&indexer, "nas").id);
    let status = settle(&indexer);
    assert_eq!(counts(&status), [(1, 0, true)]);
    assert_eq!(test.listed(&indexer), ["local/a.png"]);
    assert!(indexer.notices().is_empty());
    indexer.close();
}

#[test]
fn a_server_that_stops_answering_holds_up_only_its_own_folder() {
    let (test, indexer) = Test::with_a_network_folder("apart-stalled");
    let before = ["local/a.png", "nas/n.png"];
    test.arrives(&indexer, &before);

    // It stops while its new picture is being taken in.
    test.stall();
    test.write("nas/o.png", "not to be had yet");
    test.write("local/b.png", "b");
    test.arrives(&indexer, &["local/a.png", "local/b.png", "nas/n.png"]);
    // A check of every folder gets the others done, but is not over.
    let ticket = indexer.rescan();
    test.write("local/c.png", "c");
    let without = ["local/a.png", "local/b.png", "local/c.png", "nas/n.png"];
    test.arrives(&indexer, &without);
    assert!(!indexer.status().has_done(ticket));
    // So can folders be added and removed.
    test.write("more/m.png", "m");
    indexer.add(vec![test.path("more")]);
    until("added", || test.record("more/m.png").is_some());
    indexer.remove(test.folder(&indexer, "more").id);
    until("removed", || indexer.status().folders.len() == 2);

    test.answer_again();
    let status = settle(&indexer);
    assert!(status.has_done(ticket));
    assert_eq!(
        test.listed(&indexer),
        [
            "local/a.png",
            "local/b.png",
            "local/c.png",
            "nas/n.png",
            "nas/o.png"
        ]
    );
    assert!(indexer.notices().is_empty());
    indexer.close();
}

#[test]
fn a_server_that_does_not_answer_at_the_start_holds_up_only_its_own_folder() {
    let test = Test::new("apart-start");
    test.write("local/a.png", "a");
    test.write("nas/n.png", "on the server");
    test.start_with_network(&["local", "nas"]).close();

    test.write("local/b.png", "b");
    test.stall();
    let file = test.path("data/library.db");
    let indexer = Indexer::start_on(network_drives(), file, Vec::new(), Changes::none(), || ());
    until("the local folder", || test.record("local/b.png").is_some());
    // Taken out of the library while its server is still silent.
    until("both folders", || indexer.status().folders.len() == 2);
    indexer.remove(test.folder(&indexer, "nas").id);
    let status = settle(&indexer);
    assert_eq!(counts(&status), [(2, 0, true)]);
    assert_eq!(test.listed(&indexer), ["local/a.png", "local/b.png"]);

    // What its thread finds once the server answers is of no more use.
    test.answer_again();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(test.listed(&indexer), ["local/a.png", "local/b.png"]);
    assert_eq!(indexer.status().folders.len(), 1);
    assert_eq!(test.library().folders().unwrap().len(), 1);
    assert!(indexer.notices().is_empty());
    indexer.close();
}

#[test]
fn files_moved_to_and_from_a_network_drive_are_not_left_as_missing() {
    let test = Test::new("apart-moved");
    test.write("local/a.png", "first");
    test.write("local/b.png", "second one");
    test.write("nas/c.png", "the third of them");
    test.write("nas/d.png", "and a fourth");
    test.start_with_network(&["local", "nas"]).close();
    let indexer = test.start_with_network(&[]);
    test.tag("local/a.png", "cat");
    test.tag("nas/c.png", "dog");
    indexer.close();

    test.rename("local/a.png", "nas/a.png");
    test.rename("nas/c.png", "local/c.png");
    let indexer = test.start_with_network(&[]);
    let status = settle(&indexer);
    assert_eq!(counts(&status), [(2, 0, true), (2, 0, true)]);
    assert_eq!(test.tags("nas/a.png"), ["cat"]);
    assert_eq!(test.tags("local/c.png"), ["dog"]);
    indexer.close();
}
