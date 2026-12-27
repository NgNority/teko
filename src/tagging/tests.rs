//! Tagging a set of pictures in a real library, and taking it back.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::library::{
    Category, ContentHash, Kind, Library, NewPicture, PictureId, Rating, Records, RelativePath,
    Source,
};
use crate::testing::TempDir;

use super::change::{Change, History, next_untagged, pictures_in, summarize};
use super::typed::parse;
use super::worker::{Files, Request, Worker};

/// A library with one folder of `count` pictures, and their files.
fn library(dir: &TempDir, count: usize) -> (Library, Vec<PictureId>, Vec<PathBuf>) {
    let folder = dir.path().join("pictures");
    let mut library = Library::open(&dir.path().join("library.db")).unwrap();
    let mut files = Vec::with_capacity(count);
    let ids = library
        .edit(|edit| {
            let id = edit.add_folder(&folder)?;
            let mut pictures = Vec::with_capacity(count);
            for number in 0..count {
                let name = format!("{number:04}.png");
                let picture = edit.add_picture(&NewPicture {
                    hash: ContentHash::of(name.as_bytes()),
                    size: 1,
                    width: 1,
                    height: 1,
                    kind: Kind::Png,
                    duration: None,
                    added: None,
                })?;
                let path = RelativePath::new(name.as_ref()).unwrap();
                edit.record_file(id, &path, picture, 0)?;
                files.push(folder.join(name));
                pictures.push(picture);
            }
            Ok(pictures)
        })
        .unwrap();
    (library, ids, files)
}

fn add(typed: &str) -> Change {
    Change::Add(parse(typed).0)
}

fn names(library: &Library, picture: PictureId) -> Vec<String> {
    let tags = library.tags_of(picture).unwrap();
    tags.into_iter().map(|on| on.tag.name).collect()
}

#[test]
fn tagging_a_hundred_pictures_is_one_action_that_one_undo_takes_back() {
    let dir = TempDir::new("tag-hundred");
    let (mut library, pictures, _) = library(&dir, 100);
    let mut history = History::default();
    let written = history
        .apply(&mut library, &add("long_hair artist:someone"), &pictures)
        .unwrap();
    assert_eq!(written.pictures, pictures);
    assert_eq!(
        history.undoes(),
        Some("Added long_hair, someone to 100 pictures")
    );
    for &picture in &pictures {
        assert_eq!(names(&library, picture), ["long_hair", "someone"]);
    }

    // And they are still there after a restart.
    drop(library);
    let mut library = Library::open(&dir.path().join("library.db")).unwrap();
    assert_eq!(names(&library, pictures[99]), ["long_hair", "someone"]);

    let undone = history.undo(&mut library).unwrap();
    assert_eq!(undone.pictures.len(), 100);
    assert_eq!(history.undoes(), None);
    for &picture in &pictures {
        assert!(names(&library, picture).is_empty());
    }
    history.redo(&mut library).unwrap();
    assert_eq!(names(&library, pictures[0]), ["long_hair", "someone"]);
}

#[test]
fn undo_puts_back_exactly_what_was_there() {
    let dir = TempDir::new("tag-undo");
    let (mut library, pictures, _) = library(&dir, 2);
    let tagger = Source::Tagger("some".to_owned());
    let tag = library
        .edit(|edit| {
            let tag = edit.tag_for("hat", Category::General)?;
            edit.add_tag(pictures[0], tag, &tagger, 0.5)?;
            edit.set_rating(pictures[0], Some(Rating::Explicit), &tagger)?;
            Ok(tag)
        })
        .unwrap();
    let before = library.tagging(pictures[0], tag).unwrap();
    let mut history = History::default();

    history
        .apply(&mut library, &Change::Remove(tag), &pictures)
        .unwrap();
    assert!(names(&library, pictures[0]).is_empty());
    // Only one picture had it.
    assert_eq!(history.undoes(), Some("Removed hat from 1 picture"));
    history
        .apply(&mut library, &Change::Rating(Rating::General), &pictures)
        .unwrap();
    history.undo(&mut library).unwrap();
    history.undo(&mut library).unwrap();

    assert_eq!(library.tagging(pictures[0], tag).unwrap(), before);
    assert_eq!(library.tagging(pictures[1], tag).unwrap(), None);
    let first = library.picture(pictures[0]).unwrap().unwrap();
    assert_eq!(
        (first.rating, first.rating_by),
        (Some(Rating::Explicit), Some(tagger))
    );
    let second = library.picture(pictures[1]).unwrap().unwrap();
    assert_eq!((second.rating, second.rating_by), (None, None));
}

#[test]
fn rating_stars_and_favourite_are_toggled_for_all_of_them() {
    let dir = TempDir::new("tag-marks");
    let (mut library, pictures, files) = library(&dir, 3);
    let mut history = History::default();
    let mut does = |library: &mut Library, change: Change, to: &[PictureId]| {
        history.apply(library, &change, to).unwrap();
        summarize(library, files.iter()).unwrap()
    };

    does(&mut library, Change::Stars(4), &pictures[..1]);
    let mixed = does(&mut library, Change::Favorite, &pictures[..1]);
    assert_eq!((mixed.stars, mixed.favorites), (None, 1));

    // Where they differ, they are all given it.
    let all = does(&mut library, Change::Stars(4), &pictures);
    assert_eq!(all.stars, Some(4));
    let all = does(&mut library, Change::Favorite, &pictures);
    assert_eq!(all.favorites, 3);
    let all = does(&mut library, Change::Rating(Rating::Sensitive), &pictures);
    assert_eq!(all.rating, Some(Some(Rating::Sensitive)));

    // Where they all have it, it is taken off.
    let none = does(&mut library, Change::Stars(4), &pictures);
    assert_eq!(none.stars, Some(0));
    let none = does(&mut library, Change::Favorite, &pictures);
    assert_eq!(none.favorites, 0);
    let none = does(&mut library, Change::Rating(Rating::Sensitive), &pictures);
    assert_eq!(none.rating, Some(None));
}

#[test]
fn what_changes_nothing_is_not_an_action() {
    let dir = TempDir::new("tag-nothing");
    let (mut library, pictures, _) = library(&dir, 1);
    let mut history = History::default();
    history.apply(&mut library, &add("hat"), &pictures).unwrap();
    history.undo(&mut library).unwrap();
    let tag = library.tag_named("hat").unwrap().unwrap().id;
    let written = history
        .apply(&mut library, &Change::Remove(tag), &pictures)
        .unwrap();
    assert!(written.pictures.is_empty());
    // What was undone can still be redone.
    assert_eq!(history.redoes(), Some("Added hat to 1 picture"));
}

#[test]
fn a_category_is_given_to_a_new_or_unused_tag_only() {
    let dir = TempDir::new("tag-category");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    let category = |library: &Library| library.tag_named("rin").unwrap().unwrap().category;

    history
        .apply(&mut library, &add("rin"), &pictures[..1])
        .unwrap();
    history
        .apply(&mut library, &add("char:rin"), &pictures[1..])
        .unwrap();
    assert_eq!(category(&library), Category::General);
    history.undo(&mut library).unwrap();
    history.undo(&mut library).unwrap();

    // Typed wrong the first time, then put right.
    let written = history
        .apply(&mut library, &add("char:rin"), &pictures)
        .unwrap();
    assert!(written.categories);
    assert_eq!(category(&library), Category::Character);
    assert!(history.undo(&mut library).unwrap().categories);
    assert_eq!(category(&library), Category::General);
}

#[test]
fn files_are_found_in_their_folders_and_new_ones_are_counted() {
    let dir = TempDir::new("tag-places");
    let (library, pictures, mut files) = library(&dir, 2);
    files.push(files[0].clone());
    files.push(dir.path().join("pictures").join("new.png"));
    files.push(dir.path().join("elsewhere.png"));
    let (found, unknown) = pictures_in(&library, files.iter()).unwrap();
    assert_eq!((found, unknown), (pictures, 2));
}

#[test]
fn the_next_untagged_picture_goes_round() {
    let dir = TempDir::new("tag-next");
    let (mut library, pictures, files) = library(&dir, 4);
    let mut history = History::default();
    history
        .apply(&mut library, &add("done"), &pictures[1..3])
        .unwrap();
    let next = |library: &Library, from| next_untagged(library, &files, from).unwrap();
    assert_eq!(next(&library, 0), Some(3));
    assert_eq!(next(&library, 3), Some(0));
    history
        .apply(&mut library, &add("done"), &pictures[3..])
        .unwrap();
    // Only the one looked from is left.
    assert_eq!(next(&library, 0), None);
}

/// Waits for the thread to have something.
fn wait<T>(worker: &Worker, mut take: impl FnMut(&mut super::worker::News) -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(found) = take(&mut worker.news()) {
            return found;
        }
        assert!(Instant::now() < until, "the thread said nothing");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_thread_does_what_is_asked_and_says_what_is_there_now() {
    let dir = TempDir::new("tag-worker");
    let (library, pictures, files) = library(&dir, 3);
    drop(library);
    let worker = Worker::start(dir.path().join("library.db"), &egui::Context::default());
    let chosen = Files {
        all: Arc::from(files),
        chosen: vec![0, 2],
    };
    worker.ask(Request::Show(1, chosen.clone()));
    worker.ask(Request::Apply(add("hat"), chosen));
    let summary = wait(&worker, |news| {
        let (number, summary) = news.summary.as_ref()?;
        (*number == 1 && !summary.tags.is_empty()).then(|| Arc::clone(summary))
    });
    assert_eq!((summary.pictures, summary.tags[0].1), (2, 2));
    assert_eq!(worker.news().written.pictures, [pictures[0], pictures[2]]);

    worker.ask(Request::Undo);
    wait(&worker, |news| {
        let (_, summary) = news.summary.as_ref()?;
        summary.tags.is_empty().then_some(())
    });
    assert_eq!(
        worker.news().redoes.as_deref(),
        Some("Added hat to 2 pictures")
    );
}
