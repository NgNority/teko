//! Tagging a set of pictures in a real library, and taking it back.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::library::{
    Category, ContentHash, Kind, Library, NewPicture, PictureId, Rating, Records, RelativePath,
    Source, TagId, TagScore, TaggerResult,
};
use crate::search::{Context, Index};
use crate::testing::TempDir;

use super::change::{Change, History, next_untagged, pictures_in, summarize};
use super::rules::{Look, TagChange, details};
use super::typed::parse;
use super::worker::{Files, Request, Worker};

/// A library with one folder of `count` pictures, and their files.
pub(crate) fn library(dir: &TempDir, count: usize) -> (Library, Vec<PictureId>, Vec<PathBuf>) {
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
    assert!(written.tags);
    assert_eq!(category(&library), Category::Character);
    assert!(history.undo(&mut library).unwrap().tags);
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

fn id(library: &Library, name: &str) -> TagId {
    library.tag_named(name).unwrap().unwrap().id
}

/// Everything the library holds about tags, to compare before and after.
fn everything(library: &Library) -> String {
    let taggings: Vec<_> = library
        .tags()
        .unwrap()
        .iter()
        .map(|tag| (tag.id, library.taggings_with(tag.id).unwrap()))
        .collect();
    let listed = library.deleted_tags().unwrap();
    let records: Vec<_> = listed
        .iter()
        .flat_map(|tag| library.deleted_records_named(&tag.name).unwrap())
        .map(|id| (id, library.deleted_record(id).unwrap()))
        .collect();
    let merged = library.merged_names().unwrap();
    let merges: Vec<_> = merged
        .iter()
        .flat_map(|name| library.merge_records_named(&name.name).unwrap())
        .map(|id| (id, library.merge_record(id).unwrap()))
        .collect();
    format!(
        "{merged:?} {merges:?} {:?} {:?} {:?} {taggings:?} {listed:?} {records:?}",
        library.tags().unwrap(),
        library.aliases().unwrap(),
        library.implications().unwrap(),
    )
}

/// How many pictures a search finds, or `None` if it knows no such tag.
fn found(library: &Library, text: &str) -> Option<usize> {
    let index = Index::build(library).unwrap();
    let found = index.search(text, &Context::now(0));
    found.ok().map(|pictures| pictures.len())
}

/// Makes the change, checks that it can be taken back and done again exactly,
/// and returns what was said about it.
fn reversibly(library: &mut Library, history: &mut History, change: TagChange) -> String {
    let before = everything(library);
    let (written, _) = history.manage(library, &change).unwrap();
    assert!(written.managed);
    let after = everything(library);
    history.undo(library).unwrap();
    assert_eq!(everything(library), before, "undoing {change:?}");
    history.redo(library).unwrap();
    assert_eq!(everything(library), after, "redoing {change:?}");
    written.message
}

#[test]
fn a_rename_keeps_the_old_name_as_an_alias_if_asked() {
    let dir = TempDir::new("manage-rename");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    history
        .apply(&mut library, &add("kity dog"), &pictures)
        .unwrap();
    let tag = id(&library, "kity");
    let rename = |to: &str, keep_alias| TagChange::Rename {
        tag,
        to: to.to_owned(),
        keep_alias,
    };

    let said = reversibly(&mut library, &mut history, rename("Kitty", true));
    assert_eq!(said, "Renamed kity to kitty");
    assert_eq!(found(&library, "kitty"), Some(2));
    assert_eq!(found(&library, "kity"), Some(2));
    assert_eq!(library.tag_named("kity").unwrap().unwrap().name, "kitty");

    // Back to a name that is its own alias.
    reversibly(&mut library, &mut history, rename("kity", false));
    assert_eq!(found(&library, "kity"), Some(2));
    assert_eq!(found(&library, "kitty"), None);

    for (to, why) in [("dog", "already a tag"), ("-x", "cannot be a tag name")] {
        let refused = history.manage(&mut library, &rename(to, true));
        assert!(refused.unwrap_err().to_string().contains(why), "{to}");
    }
}

#[test]
fn a_deleted_tag_comes_back_with_all_it_had() {
    let dir = TempDir::new("manage-delete");
    let (mut library, pictures, _) = library(&dir, 3);
    let mut history = History::default();
    history.apply(&mut library, &add("cat"), &pictures).unwrap();
    let cat = id(&library, "cat");
    history
        .apply(&mut library, &Change::Remove(cat), &pictures[2..])
        .unwrap();
    for change in [
        TagChange::AddAlias {
            tag: cat,
            name: "neko".to_owned(),
        },
        TagChange::Imply {
            tag: cat,
            implies: "animal".to_owned(),
        },
    ] {
        reversibly(&mut library, &mut history, change);
    }
    assert_eq!(found(&library, "neko animal"), Some(2));

    let said = reversibly(&mut library, &mut history, TagChange::Delete(cat));
    assert_eq!(said, "Deleted cat from 2 pictures");
    assert_eq!(found(&library, "cat"), None);
    assert_eq!(found(&library, "neko"), None);
    assert_eq!(found(&library, "animal"), Some(0));

    // Its number is not given to another.
    history.apply(&mut library, &add("new"), &pictures).unwrap();
    assert_ne!(id(&library, "new"), cat);
    history.undo(&mut library).unwrap();
    history.undo(&mut library).unwrap();
    assert_eq!(id(&library, "cat"), cat);
    assert_eq!(found(&library, "neko animal"), Some(2));
}

#[test]
fn merging_moves_everything_over_and_leaves_an_alias() {
    let dir = TempDir::new("manage-merge");
    let (mut library, pictures, _) = library(&dir, 5);
    let mut history = History::default();
    history
        .apply(&mut library, &add("kitty"), &pictures[..4])
        .unwrap();
    history
        .apply(&mut library, &add("cat"), &pictures[3..])
        .unwrap();
    let (kitty, cat) = (id(&library, "kitty"), id(&library, "cat"));
    // Taken off by hand under one name, and on by a tagger under the other.
    let tagger = Source::Tagger("some".to_owned());
    library
        .edit(|edit| {
            edit.remove_tag(pictures[0], kitty)?;
            edit.add_tag(pictures[0], cat, &tagger, 0.9)
        })
        .unwrap();
    for (tag, implies) in [(kitty, "pet"), (cat, "animal")] {
        let implies = implies.to_owned();
        let change = TagChange::Imply { tag, implies };
        reversibly(&mut library, &mut history, change);
    }
    let alias = TagChange::AddAlias {
        tag: kitty,
        name: "kitten".to_owned(),
    };
    reversibly(&mut library, &mut history, alias);
    assert_eq!(found(&library, "cat"), Some(3));

    let merge = TagChange::Merge {
        tag: kitty,
        into: "Cat".to_owned(),
    };
    let said = reversibly(&mut library, &mut history, merge);
    assert_eq!(said, "Merged kitty into cat (3 pictures)");
    assert_eq!(library.tag(kitty).unwrap(), None);
    for name in ["cat", "kitty", "kitten", "pet", "animal"] {
        assert_eq!(found(&library, name), Some(4), "{name}");
    }
    // The hand's removal stands.
    assert!(names(&library, pictures[0]).is_empty());
    assert_eq!(names(&library, pictures[3]), ["cat"]);
    let shown = details(&library, &Look::Named("kitty".to_owned()))
        .unwrap()
        .unwrap();
    assert_eq!((shown.tag.id, shown.given), (cat, 4));
    assert_eq!(shown.aliases, ["kitten", "kitty"]);
    assert_eq!(shown.implies.len(), 2);

    // Typing the old name gives the tag that is left.
    history
        .apply(&mut library, &add("kitty"), &pictures[..1])
        .unwrap();
    assert_eq!(names(&library, pictures[0]), ["cat"]);
}

#[test]
fn removing_an_implication_undoes_its_effect_and_loops_are_refused() {
    let dir = TempDir::new("manage-imply");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    history
        .apply(&mut library, &add("char:rin"), &pictures)
        .unwrap();
    let rin = id(&library, "rin");
    let imply = |tag, implies: &str| TagChange::Imply {
        tag,
        implies: implies.to_owned(),
    };
    reversibly(&mut library, &mut history, imply(rin, "series:fate"));
    let fate = id(&library, "fate");
    assert_eq!(
        library.tag(fate).unwrap().unwrap().category,
        Category::Series
    );
    reversibly(&mut library, &mut history, imply(fate, "franchise"));
    assert_eq!(found(&library, "fate franchise copytags:1"), Some(2));
    // Only the given tag is recorded.
    assert_eq!(names(&library, pictures[0]), ["rin"]);

    let franchise = id(&library, "franchise");
    for (tag, implies) in [(franchise, "rin"), (rin, "rin")] {
        let refused = history.manage(&mut library, &imply(tag, implies));
        assert!(refused.is_err(), "{implies}");
    }

    let unimply = TagChange::Unimply {
        tag: rin,
        implies: fate,
    };
    reversibly(&mut library, &mut history, unimply);
    assert_eq!(found(&library, "fate"), Some(0));
    assert_eq!(found(&library, "franchise"), Some(0));
}

#[test]
fn a_merge_leaves_out_an_implication_that_would_loop() {
    let dir = TempDir::new("manage-loop");
    let (mut library, pictures, _) = library(&dir, 1);
    let mut history = History::default();
    history
        .apply(&mut library, &add("a b c"), &pictures)
        .unwrap();
    let [a, b, c] = ["a", "b", "c"].map(|name| id(&library, name));
    library
        .edit(|edit| {
            edit.add_implication(a, c)?;
            edit.add_implication(c, b)
        })
        .unwrap();
    // `a` implies `c` implies `b`, and the two ends become one.
    let merge = TagChange::Merge {
        tag: a,
        into: "b".to_owned(),
    };
    let said = reversibly(&mut library, &mut history, merge);
    assert!(said.contains("loop"), "{said}");
    assert_eq!(library.implications().unwrap().len(), 1);
}

#[test]
fn a_tag_left_by_an_undo_does_not_stand_in_the_way_of_an_older_one() {
    let dir = TempDir::new("manage-squatter");
    let (mut library, pictures, _) = library(&dir, 1);
    let mut history = History::default();
    history.apply(&mut library, &add("cat"), &pictures).unwrap();
    let first = id(&library, "cat");
    history
        .manage(&mut library, &TagChange::Delete(first))
        .unwrap();
    history.apply(&mut library, &add("cat"), &pictures).unwrap();
    let second = id(&library, "cat");
    history.undo(&mut library).unwrap();
    // The undone `cat` is still there, unused, and gives way.
    history.undo(&mut library).unwrap();
    assert_eq!(id(&library, "cat"), first);
    history.redo(&mut library).unwrap();
    history.redo(&mut library).unwrap();
    assert_eq!(id(&library, "cat"), second);
    assert_eq!(names(&library, pictures[0]), ["cat"]);
}

#[test]
fn an_undo_that_can_never_work_does_not_block_those_before_it() {
    let dir = TempDir::new("manage-blocked");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    history.apply(&mut library, &add("dog"), &pictures).unwrap();
    history.apply(&mut library, &add("cat"), &pictures).unwrap();
    let cat = id(&library, "cat");
    history
        .manage(&mut library, &TagChange::Delete(cat))
        .unwrap();
    // As an import would, outside the history.
    library
        .edit(|edit| {
            let tag = edit.tag_for("cat", Category::General)?;
            edit.add_tag(pictures[0], tag, &Source::Import, 1.0)
        })
        .unwrap();

    let refused = history.undo(&mut library).unwrap_err();
    assert!(refused.to_string().contains("already a tag"), "{refused}");
    assert_eq!(names(&library, pictures[1]), ["dog"]);
    history.undo(&mut library).unwrap();
    history.undo(&mut library).unwrap();
    assert_eq!(names(&library, pictures[0]), ["cat"]);
    assert!(names(&library, pictures[1]).is_empty());
}

/// What a tagger does with `pictures` when it is sure of each of `words`.
fn auto_tag(library: &mut Library, pictures: &[PictureId], words: &[&str]) {
    tagged_by(
        library,
        "wd",
        pictures,
        &words.iter().map(|&word| (word, 0.9)).collect::<Vec<_>>(),
        &[],
    );
}

/// What the tagger called `tagger` does with `pictures` when it gives each of
/// `words` its score.
pub(crate) fn tagged_by(
    library: &mut Library,
    tagger: &str,
    pictures: &[PictureId],
    words: &[(&str, f32)],
    ratings: &[(Rating, f32)],
) {
    let tags: Vec<TagScore> = words
        .iter()
        .map(|&(name, score)| TagScore {
            name: name.to_owned(),
            category: Category::General,
            score,
        })
        .collect();
    let results: Vec<TaggerResult> = pictures
        .iter()
        .map(|&picture| TaggerResult {
            picture,
            tags: tags.clone(),
            ratings: ratings.to_vec(),
        })
        .collect();
    library
        .edit(|edit| edit.record_results(tagger, "1", &results, |_, _| 0.5))
        .unwrap();
}

#[test]
fn a_tagger_does_not_bring_back_a_deleted_tag() {
    let dir = TempDir::new("deleted-tagger");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    auto_tag(&mut library, &pictures, &["cat", "hat"]);
    let cat = id(&library, "cat");
    let alias = TagChange::AddAlias {
        tag: cat,
        name: "neko".to_owned(),
    };
    history.manage(&mut library, &alias).unwrap();
    reversibly(&mut library, &mut history, TagChange::Delete(cat));

    // Under either name, however the tagger writes it, also after a restart.
    drop(library);
    let mut library = Library::open(&dir.path().join("library.db")).unwrap();
    auto_tag(&mut library, &pictures, &["Cat", "neko", "hat"]);
    library.apply_threshold("wd", |_, _| 0.2, |_| true).unwrap();
    assert_eq!(names(&library, pictures[0]), ["hat"]);
    assert_eq!(library.tag_named("cat").unwrap(), None);
    assert_eq!(library.tag_named("neko").unwrap(), None);
}

#[test]
fn undoing_a_delete_lets_taggers_give_the_tag_again() {
    let dir = TempDir::new("deleted-undo");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    auto_tag(&mut library, &pictures[..1], &["cat"]);
    let cat = id(&library, "cat");
    history
        .manage(&mut library, &TagChange::Delete(cat))
        .unwrap();
    history.undo(&mut library).unwrap();
    assert!(!library.is_deleted_name("cat").unwrap());
    auto_tag(&mut library, &pictures[1..], &["cat"]);
    assert_eq!(names(&library, pictures[1]), ["cat"]);
}

#[test]
fn a_deleted_name_brought_back_by_hand_works_as_before() {
    let dir = TempDir::new("deleted-by-hand");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    history
        .apply(&mut library, &add("cat dog"), &pictures[..1])
        .unwrap();
    let delete = TagChange::Delete(id(&library, "cat"));
    history.manage(&mut library, &delete).unwrap();

    history
        .apply(&mut library, &add("cat"), &pictures[..1])
        .unwrap();
    assert!(!library.is_deleted_name("cat").unwrap());
    auto_tag(&mut library, &pictures[1..], &["cat"]);
    assert_eq!(names(&library, pictures[1]), ["cat"]);

    // Taking the adding back takes this back with it.
    let (mut library, pictures, _) = self::library(&TempDir::new("deleted-by-hand-undo"), 2);
    let mut history = History::default();
    history
        .apply(&mut library, &add("cat"), &pictures[..1])
        .unwrap();
    let delete = TagChange::Delete(id(&library, "cat"));
    history.manage(&mut library, &delete).unwrap();
    history
        .apply(&mut library, &add("cat"), &pictures[..1])
        .unwrap();
    history.undo(&mut library).unwrap();
    auto_tag(&mut library, &pictures[1..], &["cat"]);
    assert!(names(&library, pictures[1]).is_empty());
    history.redo(&mut library).unwrap();
    assert!(!library.is_deleted_name("cat").unwrap());
}

#[test]
fn a_deleted_name_given_to_another_tag_is_no_longer_left_out() {
    let dir = TempDir::new("deleted-reused");
    let (mut library, pictures, _) = library(&dir, 1);
    let mut history = History::default();
    history
        .apply(&mut library, &add("a b c d dog"), &pictures)
        .unwrap();
    for name in ["a", "b", "c", "d"] {
        let delete = TagChange::Delete(id(&library, name));
        history.manage(&mut library, &delete).unwrap();
    }
    let dog = id(&library, "dog");
    for (name, change) in [
        (
            "a",
            TagChange::AddAlias {
                tag: dog,
                name: "a".to_owned(),
            },
        ),
        (
            "b",
            TagChange::Imply {
                tag: dog,
                implies: "b".to_owned(),
            },
        ),
        (
            "c",
            TagChange::Rename {
                tag: dog,
                to: "c".to_owned(),
                keep_alias: false,
            },
        ),
    ] {
        reversibly(&mut library, &mut history, change.clone());
        assert!(!library.is_deleted_name(name).unwrap(), "{change:?}");
        history.undo(&mut library).unwrap();
        assert!(library.is_deleted_name(name).unwrap(), "undoing {change:?}");
        history.redo(&mut library).unwrap();
    }
    // As a tag file does.
    library
        .edit(|edit| edit.tag_for("d", Category::General))
        .unwrap();
    assert!(!library.is_deleted_name("d").unwrap());
}

fn restore(name: &str) -> TagChange {
    TagChange::Restore(name.to_owned())
}

/// The names listed as deleted, each with how many pictures would get it back.
fn deleted(library: &Library) -> Vec<(String, usize)> {
    let tags = library.deleted_tags().unwrap();
    tags.into_iter()
        .map(|tag| (tag.name, tag.pictures))
        .collect()
}

#[test]
fn a_deleted_tag_comes_back_as_it_was_after_a_restart() {
    let dir = TempDir::new("restore-whole");
    let (mut library, pictures, _) = library(&dir, 4);
    let mut history = History::default();
    history
        .apply(&mut library, &add("char:rin"), &pictures[..2])
        .unwrap();
    auto_tag(&mut library, &pictures[2..3], &["rin"]);
    // Taken off by hand, so it is to stay off.
    history
        .apply(&mut library, &add("rin"), &pictures[3..])
        .unwrap();
    let rin = id(&library, "rin");
    history
        .apply(&mut library, &Change::Remove(rin), &pictures[3..])
        .unwrap();
    let alias = TagChange::AddAlias {
        tag: rin,
        name: "tohsaka".to_owned(),
    };
    history.manage(&mut library, &alias).unwrap();
    for (tag, implies) in [("rin", "series:fate"), ("fate", "anime")] {
        let imply = TagChange::Imply {
            tag: id(&library, tag),
            implies: implies.to_owned(),
        };
        history.manage(&mut library, &imply).unwrap();
    }
    let before = everything(&library);
    reversibly(&mut library, &mut history, TagChange::Delete(rin));
    assert_eq!(deleted(&library), [("rin".to_owned(), 3)]);
    let listed = &library.deleted_tags().unwrap()[0];
    assert_eq!(listed.category, Some(Category::Character));
    assert_eq!(listed.aliases, ["tohsaka"]);
    assert!(!listed.in_use);

    // Another run of the app, with nothing to undo.
    drop(library);
    let mut library = Library::open(&dir.path().join("library.db")).unwrap();
    let mut history = History::default();
    let said = reversibly(&mut library, &mut history, restore("rin"));
    assert_eq!(said, "Restored rin to 3 pictures");
    assert_eq!(everything(&library), before);
    assert_eq!(found(&library, "fate"), Some(3));
    assert!(!library.is_deleted_name("tohsaka").unwrap());
}

#[test]
fn a_tag_and_the_one_it_implies_both_come_back_in_either_order() {
    for order in [["rin", "fate"], ["fate", "rin"]] {
        let dir = TempDir::new("restore-pair");
        let (mut library, pictures, _) = library(&dir, 1);
        let mut history = History::default();
        history.apply(&mut library, &add("rin"), &pictures).unwrap();
        let imply = TagChange::Imply {
            tag: id(&library, "rin"),
            implies: "series:fate".to_owned(),
        };
        history.manage(&mut library, &imply).unwrap();
        for name in ["rin", "fate"] {
            let delete = TagChange::Delete(id(&library, name));
            history.manage(&mut library, &delete).unwrap();
        }
        for name in order {
            reversibly(&mut library, &mut history, restore(name));
        }
        let rules = library.implications_of(id(&library, "rin")).unwrap();
        assert_eq!(rules.len(), 1, "{order:?}");
        assert_eq!(rules[0].implies, id(&library, "fate"), "{order:?}");
        assert!(deleted(&library).is_empty());
    }
}

#[test]
fn restoring_a_name_in_use_again_adds_to_the_tag_that_has_it() {
    let dir = TempDir::new("restore-in-use");
    let (mut library, pictures, _) = library(&dir, 3);
    let mut history = History::default();
    // Deleted twice, with other pictures each time: one line for both.
    for picture in &pictures[..2] {
        history
            .apply(&mut library, &add("cat"), std::slice::from_ref(picture))
            .unwrap();
        let delete = TagChange::Delete(id(&library, "cat"));
        history.manage(&mut library, &delete).unwrap();
    }
    assert_eq!(deleted(&library), [("cat".to_owned(), 2)]);
    history
        .apply(&mut library, &add("artist:cat"), &pictures[2..])
        .unwrap();
    assert!(library.deleted_tags().unwrap()[0].in_use);
    let cat = id(&library, "cat");

    let said = reversibly(&mut library, &mut history, restore("cat"));
    assert_eq!(said, "Restored cat to 2 pictures");
    assert_eq!(id(&library, "cat"), cat);
    assert_eq!(
        library.tag(cat).unwrap().unwrap().category,
        Category::Artist
    );
    for &picture in &pictures {
        assert_eq!(names(&library, picture), ["cat"]);
    }
    assert!(deleted(&library).is_empty());
}

#[test]
fn what_another_tag_has_taken_stays_with_it() {
    let dir = TempDir::new("restore-taken");
    let (mut library, pictures, _) = library(&dir, 1);
    let mut history = History::default();
    history
        .apply(&mut library, &add("cat dog"), &pictures)
        .unwrap();
    let alias = |tag, name: &str| TagChange::AddAlias {
        tag,
        name: name.to_owned(),
    };
    let cat = id(&library, "cat");
    let dog = id(&library, "dog");
    history.manage(&mut library, &alias(cat, "neko")).unwrap();
    history
        .manage(&mut library, &TagChange::Delete(cat))
        .unwrap();
    history.manage(&mut library, &alias(dog, "neko")).unwrap();

    let said = reversibly(&mut library, &mut history, restore("cat"));
    assert_eq!(
        said,
        "Restored cat to 1 picture. In use elsewhere, so left there: neko"
    );
    assert_eq!(id(&library, "neko"), dog);

    // And not at all while its name is another tag's alias.
    let cat = id(&library, "cat");
    history
        .manage(&mut library, &TagChange::Delete(cat))
        .unwrap();
    history.manage(&mut library, &alias(dog, "cat")).unwrap();
    let refused = history.manage(&mut library, &restore("cat"));
    assert_eq!(
        refused.unwrap_err().to_string(),
        "cat is now an alias of dog. Remove that alias to restore it."
    );
    assert_eq!(deleted(&library), [("cat".to_owned(), 1)]);
}

#[test]
fn a_name_kept_alone_can_be_allowed_again() {
    let dir = TempDir::new("restore-name");
    let (mut library, pictures, _) = library(&dir, 1);
    let mut history = History::default();
    // As a tag deleted by an older version of the app.
    library.edit(|edit| edit.set_deleted("cat", true)).unwrap();
    let listed = &library.deleted_tags().unwrap()[0];
    assert_eq!((listed.name.as_str(), listed.category), ("cat", None));

    let said = reversibly(&mut library, &mut history, restore("cat"));
    assert_eq!(said, "Taggers can give cat again");
    assert!(deleted(&library).is_empty());
    auto_tag(&mut library, &pictures, &["cat"]);
    assert_eq!(names(&library, pictures[0]), ["cat"]);
}

#[test]
fn removing_automatic_tags_also_takes_them_from_what_is_kept_of_deleted_tags() {
    let dir = TempDir::new("restore-removed");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    auto_tag(&mut library, &pictures, &["cat"]);
    let delete = TagChange::Delete(id(&library, "cat"));
    history.manage(&mut library, &delete).unwrap();
    library
        .edit(|edit| edit.remove_automatic(Some(&pictures[..1]), true))
        .unwrap();
    assert_eq!(deleted(&library), [("cat".to_owned(), 1)]);
    history.manage(&mut library, &restore("cat")).unwrap();
    assert!(names(&library, pictures[0]).is_empty());
    assert_eq!(names(&library, pictures[1]), ["cat"]);
}

#[test]
fn an_edited_file_gets_a_restored_tag_too() {
    let dir = TempDir::new("restore-edited");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    history
        .apply(&mut library, &add("cat"), &pictures[..1])
        .unwrap();
    let delete = TagChange::Delete(id(&library, "cat"));
    history.manage(&mut library, &delete).unwrap();
    library
        .edit(|edit| edit.carry_over(pictures[0], pictures[1]))
        .unwrap();
    history.manage(&mut library, &restore("cat")).unwrap();
    assert_eq!(names(&library, pictures[1]), ["cat"]);
}

#[test]
#[ignore = "takes a while; run with --release"]
fn restore_speed() {
    let dir = TempDir::new("restore-speed");
    let (mut library, pictures, _) = library(&dir, 100_000);
    let mut history = History::default();
    history
        .apply(&mut library, &add("common"), &pictures)
        .unwrap();
    let common = id(&library, "common");
    let timed = |what: &str, work: &mut dyn FnMut()| {
        let start = Instant::now();
        work();
        println!("{what}: {:.0?}", start.elapsed());
    };
    timed("delete from 100,000", &mut || {
        history
            .manage(&mut library, &TagChange::Delete(common))
            .unwrap();
    });
    timed("list", &mut || {
        assert_eq!(library.deleted_tags().unwrap()[0].pictures, 100_000);
    });
    timed("restore", &mut || {
        history.manage(&mut library, &restore("common")).unwrap();
    });
    timed("undo", &mut || {
        history.undo(&mut library).unwrap();
    });
}

#[test]
#[ignore = "takes a while; run with --release"]
fn merge_speed() {
    let dir = TempDir::new("manage-speed");
    let (mut library, pictures, _) = library(&dir, 100_000);
    let mut history = History::default();
    history.apply(&mut library, &add("a b"), &pictures).unwrap();
    let a = id(&library, "a");
    let timed = |label: &str, work: &mut dyn FnMut()| {
        let start = Instant::now();
        work();
        println!("{label}: {:?}", start.elapsed());
    };
    let merge = TagChange::Merge {
        tag: a,
        into: "b".to_owned(),
    };
    timed("merge of 100,000", &mut || {
        history.manage(&mut library, &merge).unwrap();
    });
    timed("list the merged", &mut || {
        assert_eq!(library.merged_names().unwrap().len(), 1);
    });
    timed("remove the merge", &mut || {
        history.manage(&mut library, &unmerge("a")).unwrap();
    });
    timed("undo that", &mut || {
        history.undo(&mut library).unwrap();
    });
    timed("undo", &mut || {
        history.undo(&mut library).unwrap();
    });
    timed("about one tag", &mut || {
        details(&library, &Look::Numbered(a)).unwrap();
    });
    timed("delete of 100,000", &mut || {
        history.manage(&mut library, &TagChange::Delete(a)).unwrap();
    });
    let index = &mut Index::build(&library).unwrap();
    timed("search catching up", &mut || {
        index.refresh_tags(&library).unwrap();
        index.refresh(&library, &pictures).unwrap();
    });
}

#[test]
fn the_thread_changes_tags_and_says_what_there_is_to_know() {
    let dir = TempDir::new("manage-worker");
    let (library, _, files) = library(&dir, 1);
    drop(library);
    let worker = Worker::start(dir.path().join("library.db"), &egui::Context::default());
    let chosen = Files {
        all: Arc::from(files),
        chosen: vec![0],
    };
    worker.ask(Request::Apply(add("hat"), chosen));
    worker.ask(Request::Look(1, Look::Named("hat".to_owned())));
    let hat = wait(&worker, |news| {
        let (number, details) = news.tag.take()?;
        (number == 1).then_some(details?)
    });
    assert_eq!(hat.given, 1);

    worker.ask(Request::Manage(TagChange::Delete(hat.tag.id)));
    wait(&worker, |news| match news.tag.take() {
        Some((1, None)) => Some(()),
        _ => None,
    });
    assert!(worker.news().written.managed);
    // It is looked at again after an undo.
    worker.ask(Request::Undo);
    wait(&worker, |news| news.tag.take()?.1);
}

#[test]
fn a_tag_kept_stays_when_another_tagger_looks_again() {
    let dir = TempDir::new("tag-keep");
    let (mut library, pictures, _) = library(&dir, 1000);
    let mut history = History::default();
    tagged_by(
        &mut library,
        "wd",
        &pictures,
        &[("cat", 0.88), ("dog", 0.7)],
        &[],
    );
    let cat = id(&library, "cat");
    let by_tagger = library.tagging(pictures[0], cat).unwrap().unwrap();

    let written = history
        .apply(&mut library, &Change::Keep(cat), &pictures)
        .unwrap();
    assert_eq!(written.message, "Kept cat on 1000 pictures");
    assert_eq!(written.pictures.len(), 1000);
    let kept = library.tagging(pictures[999], cat).unwrap().unwrap();
    assert_eq!((kept.source, kept.confidence), (Source::Hand, 1.0));

    // Another tagger, which sees neither.
    tagged_by(&mut library, "pixai", &pictures, &[("fox", 0.9)], &[]);
    assert_eq!(names(&library, pictures[500]), ["cat", "fox"]);
    // Nor does taking the automatic tags off take it.
    library
        .edit(|edit| edit.remove_automatic(Some(&pictures), true))
        .unwrap();
    assert_eq!(names(&library, pictures[500]), ["cat"]);

    // One undo, and it is the tagger's again.
    history.undo(&mut library).unwrap();
    assert_eq!(
        library.tagging(pictures[999], cat).unwrap().unwrap(),
        by_tagger
    );
    // Only what a tagger gave can be kept.
    history
        .apply(&mut library, &add("hat"), &pictures[..1])
        .unwrap();
    let hat = id(&library, "hat");
    let nothing = history
        .apply(&mut library, &Change::Keep(hat), &pictures)
        .unwrap();
    assert_eq!(nothing.message, "Nothing to change");
}

#[test]
fn asking_again_for_a_taggers_rating_keeps_it() {
    let dir = TempDir::new("tag-keep-rating");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    let rating = [(Rating::Sensitive, 0.9)];
    tagged_by(&mut library, "wd", &pictures, &[], &rating);
    let by = |library: &Library, number: usize| {
        let picture = library.picture(pictures[number]).unwrap().unwrap();
        (picture.rating, picture.rating_by)
    };
    let change = Change::Rating(Rating::Sensitive);

    let kept = history
        .apply(&mut library, &change, &pictures[..1])
        .unwrap();
    assert_eq!(kept.message, "Kept the sensitive rating on 1 picture");
    assert_eq!(
        by(&library, 0),
        (Some(Rating::Sensitive), Some(Source::Hand))
    );
    history.undo(&mut library).unwrap();
    let tagger = Some(Source::Tagger("wd".to_owned()));
    assert_eq!(by(&library, 0), (Some(Rating::Sensitive), tagger));

    // One by hand and one by a tagger: both are kept, and then it comes off.
    history.redo(&mut library).unwrap();
    history.apply(&mut library, &change, &pictures).unwrap();
    assert_eq!(
        by(&library, 1),
        (Some(Rating::Sensitive), Some(Source::Hand))
    );
    history.apply(&mut library, &change, &pictures).unwrap();
    assert_eq!(by(&library, 0), (None, Some(Source::Hand)));

    // Another rating than the tagger's is just set.
    tagged_by(&mut library, "wd", &pictures, &[], &rating);
    assert_eq!(by(&library, 0).0, None, "a hand took it off");
}

#[test]
fn a_percentage_is_for_one_picture_and_a_taggers_tags() {
    let dir = TempDir::new("tag-sure");
    let (mut library, pictures, files) = library(&dir, 2);
    let rating = [(Rating::General, 0.9)];
    tagged_by(&mut library, "wd", &pictures, &[("cat", 0.88)], &rating);
    History::default()
        .apply(&mut library, &add("hat"), &pictures)
        .unwrap();
    let one = summarize(&library, files[..1].iter()).unwrap();
    assert_eq!(one.sure.len(), 1, "none for the one added by hand");
    assert_eq!(one.sure[&id(&library, "cat")], 88);
    assert!(one.rating_given);
    let both = summarize(&library, files.iter()).unwrap();
    assert!(both.sure.is_empty() && !both.rating_given);
}

#[test]
fn the_thread_removes_automatic_tags_and_finds_what_to_tag_for_a_thousand() {
    let dir = TempDir::new("tag-untag");
    let (mut made, pictures, mut files) = library(&dir, 1000);
    let rating = [(Rating::General, 0.9)];
    tagged_by(&mut made, "wd", &pictures, &[("cat", 0.9)], &rating);
    History::default()
        .apply(&mut made, &add("hat"), &pictures)
        .unwrap();
    files.push(dir.path().join("pictures/not-yet.png"));
    let worker = Worker::start(dir.path().join("library.db"), &egui::Context::default());
    let chosen = Files {
        chosen: (0..files.len()).collect(),
        all: Arc::from(files),
    };

    worker.ask(Request::ToTag(chosen.clone()));
    let found = wait(&worker, |news| {
        (!news.to_tag.is_empty()).then(|| std::mem::take(&mut news.to_tag))
    });
    assert_eq!(found, pictures);
    assert!(worker.news().written.message.starts_with("1 file is not"));

    worker.ask(Request::RemoveAutomatic(chosen));
    let written = wait(&worker, |news| {
        (!news.written.pictures.is_empty()).then(|| std::mem::take(&mut news.written))
    });
    assert_eq!(written.pictures, pictures);
    assert!(written.queue);
    assert!(
        written
            .message
            .starts_with("Removed automatic tags from 1,000 pictures"),
        "{}",
        written.message
    );
    for &picture in [&pictures[0], &pictures[999]] {
        assert_eq!(names(&made, picture), ["hat"]);
        assert_eq!(made.picture(picture).unwrap().unwrap().rating, None);
        assert!(made.automatic(picture).unwrap().unwrap().removed);
    }
    // Only those that had any are counted.
    let ids = &pictures[..3];
    assert_eq!(super::change::with_automatic(&made, ids).unwrap(), 0);
    tagged_by(&mut made, "wd", &pictures[3..5], &[("cat", 0.9)], &[]);
    made.edit(|edit| edit.ask_to_tag(&pictures[..2])).unwrap();
    tagged_by(&mut made, "wd", &pictures[..2], &[("cat", 0.9)], &[]);
    assert_eq!(super::change::with_automatic(&made, ids).unwrap(), 2);
}

fn merge_into(tag: TagId, into: &str) -> TagChange {
    TagChange::Merge {
        tag,
        into: into.to_owned(),
    }
}

fn unmerge(name: &str) -> TagChange {
    TagChange::RemoveMerge(name.to_owned())
}

/// The merged names, each with the tag it leads to and how many pictures it was
/// on, if that was recorded.
fn merged(library: &Library) -> Vec<(String, String, Option<usize>)> {
    let names = library.merged_names().unwrap();
    names
        .into_iter()
        .map(|name| (name.name, name.into.name, name.was_on))
        .collect()
}

fn line(name: &str, into: &str, was_on: Option<usize>) -> (String, String, Option<usize>) {
    (name.to_owned(), into.to_owned(), was_on)
}

/// Which of `pictures` have the tag called `name` itself, by their places.
fn having(library: &Library, pictures: &[PictureId], name: &str) -> Vec<usize> {
    let has = |&at: &usize| names(library, pictures[at]).iter().any(|on| on == name);
    (0..pictures.len()).filter(has).collect()
}

#[test]
fn removing_a_merge_after_a_restart_brings_the_tag_back_as_it_was() {
    let dir = TempDir::new("unmerge-whole");
    let (mut library, pictures, _) = library(&dir, 6);
    let mut history = History::default();
    history
        .apply(&mut library, &add("char:saber"), &pictures[..4])
        .unwrap();
    history
        .apply(&mut library, &add("char:saber_(fate)"), &pictures[3..5])
        .unwrap();
    let (saber, fate) = (id(&library, "saber"), id(&library, "saber_(fate)"));
    // Taken off one of them by hand.
    history
        .apply(&mut library, &Change::Remove(saber), &pictures[2..3])
        .unwrap();
    let alias = TagChange::AddAlias {
        tag: saber,
        name: "arturia".to_owned(),
    };
    history.manage(&mut library, &alias).unwrap();
    library
        .edit(|edit| edit.tag_for("sword", Category::General))
        .unwrap();
    // One that both have, one that only the old one has, and one to it.
    let sword = id(&library, "sword");
    for (tag, implies) in [
        (saber, "series:fate"),
        (saber, "sword"),
        (fate, "sword"),
        (sword, "weapon"),
    ] {
        let implies = implies.to_owned();
        let imply = TagChange::Imply { tag, implies };
        history.manage(&mut library, &imply).unwrap();
    }
    let before = everything(&library);

    let said = reversibly(
        &mut library,
        &mut history,
        merge_into(saber, "saber_(fate)"),
    );
    assert_eq!(said, "Merged saber into saber_(fate) (3 pictures)");
    assert_eq!(merged(&library), [line("saber", "saber_(fate)", Some(3))]);

    // Another run of the app, with nothing to undo.
    drop(library);
    let mut library = Library::open(&dir.path().join("library.db")).unwrap();
    let mut history = History::default();
    let preview = super::merged::preview(&library, "saber").unwrap();
    assert!(preview.recorded);
    assert_eq!((preview.had, preview.pictures), (3, 3));
    let said = reversibly(&mut library, &mut history, unmerge("saber"));
    assert_eq!(
        said,
        "Removed the merge of saber into saber_(fate) (3 pictures)"
    );
    assert_eq!(everything(&library), before);
    assert_eq!(found(&library, "weapon"), Some(4));
}

#[test]
fn what_was_done_by_hand_after_a_merge_stays() {
    let dir = TempDir::new("unmerge-after");
    let (mut library, pictures, _) = library(&dir, 5);
    let mut history = History::default();
    history
        .apply(&mut library, &add("saber"), &pictures[..3])
        .unwrap();
    history
        .apply(&mut library, &add("fate"), &pictures[2..3])
        .unwrap();
    let saber = id(&library, "saber");
    history
        .manage(&mut library, &merge_into(saber, "fate"))
        .unwrap();
    let fate = id(&library, "fate");
    // Taken off one, and given to one that neither was on.
    history
        .apply(&mut library, &Change::Remove(fate), &pictures[..1])
        .unwrap();
    history
        .apply(&mut library, &add("saber"), &pictures[3..4])
        .unwrap();

    reversibly(&mut library, &mut history, unmerge("saber"));
    // It comes back on the pictures that had it.
    assert_eq!(having(&library, &pictures, "saber"), [0, 1, 2]);
    // Off the one it was taken off, still on the one it was given to, and still
    // on the one that had it before.
    assert_eq!(having(&library, &pictures, "fate"), [2, 3]);
    assert!(merged(&library).is_empty());
}

#[test]
fn what_a_tagger_gave_under_the_old_name_goes_back_to_it() {
    let dir = TempDir::new("unmerge-tagger");
    let (mut library, pictures, _) = library(&dir, 4);
    let mut history = History::default();
    let tag = |library: &mut Library, picture: PictureId, words: &[(&str, f32)]| {
        tagged_by(library, "wd", &[picture], words, &[]);
    };
    tag(&mut library, pictures[0], &[("saber", 0.9)]);
    tag(&mut library, pictures[1], &[("saber", 0.8), ("fate", 0.7)]);
    let saber = id(&library, "saber");
    history
        .manage(&mut library, &merge_into(saber, "fate"))
        .unwrap();
    // Tagged after the merge: one with the old name alone, and one where only
    // the kept one passes.
    tag(&mut library, pictures[2], &[("saber", 0.9)]);
    tag(&mut library, pictures[3], &[("saber", 0.3), ("fate", 0.9)]);
    assert_eq!(having(&library, &pictures, "fate"), [0, 1, 2, 3]);

    let preview = super::merged::preview(&library, "saber").unwrap();
    assert_eq!((preview.had, preview.pictures), (2, 3));
    reversibly(&mut library, &mut history, unmerge("saber"));
    assert_eq!(having(&library, &pictures, "saber"), [0, 1, 2]);
    assert_eq!(having(&library, &pictures, "fate"), [1, 3]);
    let sure = |picture, name: &str| {
        let tags = library.tags_of(picture).unwrap();
        let on = tags.into_iter().find(|on| on.tag.name == name).unwrap();
        (on.confidence * 100.0).round()
    };
    assert_eq!(sure(pictures[1], "saber"), 80.0);
    assert_eq!(sure(pictures[1], "fate"), 70.0);
}

#[test]
fn a_tag_merged_twice_over_can_be_taken_out_of_both() {
    let dir = TempDir::new("unmerge-nested");
    let (mut library, pictures, _) = library(&dir, 4);
    let mut history = History::default();
    for (name, on) in [("a", 0..1), ("b", 1..2), ("c", 2..3)] {
        history
            .apply(&mut library, &add(name), &pictures[on])
            .unwrap();
    }
    let alone = everything(&library);
    let a = id(&library, "a");
    history.manage(&mut library, &merge_into(a, "b")).unwrap();
    let b = id(&library, "b");
    history.manage(&mut library, &merge_into(b, "c")).unwrap();
    assert_eq!(
        merged(&library),
        [line("a", "c", Some(1)), line("b", "c", Some(2))]
    );

    // The first one out of the second.
    reversibly(&mut library, &mut history, unmerge("a"));
    assert_eq!(having(&library, &pictures, "a"), [0]);
    assert_eq!(having(&library, &pictures, "c"), [1, 2]);
    // Which was only ever on one itself.
    assert_eq!(merged(&library), [line("b", "c", Some(1))]);
    // And then the second, which no longer takes the first with it.
    reversibly(&mut library, &mut history, unmerge("b"));
    assert_eq!(everything(&library), alone);

    // The other way round: the later merge off first.
    history.manage(&mut library, &merge_into(a, "b")).unwrap();
    history.manage(&mut library, &merge_into(b, "c")).unwrap();
    reversibly(&mut library, &mut history, unmerge("b"));
    assert_eq!(merged(&library), [line("a", "b", Some(1))]);
    assert_eq!(having(&library, &pictures, "b"), [0, 1]);
    reversibly(&mut library, &mut history, unmerge("a"));
    assert_eq!(everything(&library), alone);
}

#[test]
fn several_tags_merge_as_one_action() {
    let dir = TempDir::new("merge-several");
    let (mut library, pictures, _) = library(&dir, 3);
    let mut history = History::default();
    for (name, on) in [("sabre", 0..2), ("seiba", 1..3), ("saber", 0..1)] {
        history
            .apply(&mut library, &add(name), &pictures[on])
            .unwrap();
    }
    let merge = |tags: &[&str], into: &str| TagChange::MergeAll {
        tags: tags.iter().map(|&tag| tag.to_owned()).collect(),
        into: into.to_owned(),
    };
    for wrong in [
        merge(&["sabre"], "nothing"),
        merge(&["nothing"], "saber"),
        merge(&["sabre", "saber"], "saber"),
    ] {
        let before = everything(&library);
        assert!(history.manage(&mut library, &wrong).is_err(), "{wrong:?}");
        assert_eq!(everything(&library), before);
    }
    let said = reversibly(
        &mut library,
        &mut history,
        merge(&["sabre", "seiba"], "saber"),
    );
    assert_eq!(said, "Merged sabre, seiba into saber (3 pictures)");
    assert_eq!(
        merged(&library),
        [
            line("sabre", "saber", Some(2)),
            line("seiba", "saber", Some(2))
        ]
    );
    reversibly(&mut library, &mut history, unmerge("sabre"));
    assert_eq!(having(&library, &pictures, "sabre"), [0, 1]);
    assert_eq!(having(&library, &pictures, "saber"), [0, 1, 2]);
    reversibly(&mut library, &mut history, unmerge("seiba"));
    assert_eq!(having(&library, &pictures, "saber"), [0]);
    assert_eq!(having(&library, &pictures, "seiba"), [1, 2]);
}

/// An alias as a merge left it before there were records.
fn old_alias(library: &mut Library, name: &str, tag: TagId) {
    library
        .edit(|edit| {
            edit.add_alias(name, tag)?;
            edit.set_merged_before(name, true)
        })
        .unwrap();
}

#[test]
fn a_name_from_before_records_goes_back_where_a_tagger_found_it() {
    let dir = TempDir::new("unmerge-before");
    let (mut library, pictures, _) = library(&dir, 5);
    let mut history = History::default();
    let rabbit = library
        .edit(|edit| edit.tag_for("rabbit_ears", Category::General))
        .unwrap();
    old_alias(&mut library, "bunny_ears", rabbit);
    let tag = |library: &mut Library, picture: PictureId, words: &[(&str, f32)]| {
        tagged_by(library, "wd", &[picture], words, &[]);
    };
    tag(&mut library, pictures[0], &[("bunny_ears", 0.9)]);
    tag(
        &mut library,
        pictures[1],
        &[("bunny_ears", 0.7), ("rabbit_ears", 0.8)],
    );
    tag(&mut library, pictures[2], &[("rabbit_ears", 0.9)]);
    // Found, but not surely enough.
    tag(&mut library, pictures[3], &[("bunny_ears", 0.3)]);
    history
        .apply(&mut library, &add("rabbit_ears"), &pictures[4..])
        .unwrap();
    assert_eq!(merged(&library), [line("bunny_ears", "rabbit_ears", None)]);

    let preview = super::merged::preview(&library, "bunny_ears").unwrap();
    assert!(!preview.recorded);
    assert_eq!(preview.pictures, 2);
    let said = reversibly(&mut library, &mut history, unmerge("bunny_ears"));
    assert_eq!(said, "Made bunny_ears its own tag again (2 pictures)");
    assert_eq!(having(&library, &pictures, "bunny_ears"), [0, 1]);
    assert_eq!(having(&library, &pictures, "rabbit_ears"), [1, 2, 4]);
    assert!(merged(&library).is_empty());
    assert!(
        history
            .manage(&mut library, &unmerge("bunny_ears"))
            .is_err()
    );
}

#[test]
fn without_a_noted_threshold_the_score_behind_the_tag_counts() {
    let dir = TempDir::new("unmerge-unnoted");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    let rabbit = library
        .edit(|edit| edit.tag_for("rabbit_ears", Category::General))
        .unwrap();
    old_alias(&mut library, "bunny_ears", rabbit);
    tagged_by(
        &mut library,
        "wd",
        &pictures[..1],
        &[("bunny_ears", 0.9)],
        &[],
    );
    tagged_by(
        &mut library,
        "wd",
        &pictures[1..],
        &[("bunny_ears", 0.6), ("rabbit_ears", 0.8)],
        &[],
    );
    // As in a library tagged before thresholds were noted.
    drop(library);
    rusqlite::Connection::open(dir.path().join("library.db"))
        .unwrap()
        .execute("UPDATE tagger_words SET needed = NULL", [])
        .unwrap();
    let mut library = Library::open(&dir.path().join("library.db")).unwrap();
    assert_eq!(
        super::merged::preview(&library, "bunny_ears")
            .unwrap()
            .pictures,
        1
    );
    // Loading the tagger notes them again.
    library
        .edit(|edit| edit.note_thresholds("wd", |_, _| 0.5))
        .unwrap();
    assert_eq!(
        super::merged::preview(&library, "bunny_ears")
            .unwrap()
            .pictures,
        2
    );
    reversibly(&mut library, &mut history, unmerge("bunny_ears"));
    assert_eq!(having(&library, &pictures, "bunny_ears"), [0, 1]);
}

#[test]
fn an_alias_made_some_other_way_is_not_listed_as_merged() {
    let dir = TempDir::new("merge-forgot");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    history
        .apply(&mut library, &add("kitty cat"), &pictures)
        .unwrap();
    let (kitty, cat) = (id(&library, "kitty"), id(&library, "cat"));
    let alias = |name: &str| TagChange::AddAlias {
        tag: cat,
        name: name.to_owned(),
    };
    reversibly(&mut library, &mut history, alias("kitten"));
    let rename = TagChange::Rename {
        tag: cat,
        to: "feline".to_owned(),
        keep_alias: true,
    };
    reversibly(&mut library, &mut history, rename);
    assert!(merged(&library).is_empty());

    reversibly(&mut library, &mut history, merge_into(kitty, "feline"));
    assert_eq!(merged(&library), [line("kitty", "feline", Some(2))]);
    // Removing it as an alias drops the record, and adding it again by hand
    // does not bring it back.
    let remove = TagChange::RemoveAlias {
        tag: cat,
        name: "kitty".to_owned(),
    };
    reversibly(&mut library, &mut history, remove);
    assert!(merged(&library).is_empty());
    reversibly(&mut library, &mut history, alias("kitty"));
    assert!(merged(&library).is_empty());
}

#[test]
fn a_merge_is_listed_again_when_its_deleted_tag_is_restored() {
    let dir = TempDir::new("merge-deleted");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    history
        .apply(&mut library, &add("kitty"), &pictures[..1])
        .unwrap();
    history
        .apply(&mut library, &add("cat"), &pictures[1..])
        .unwrap();
    let kitty = id(&library, "kitty");
    history
        .manage(&mut library, &merge_into(kitty, "cat"))
        .unwrap();
    let cat = id(&library, "cat");
    reversibly(&mut library, &mut history, TagChange::Delete(cat));
    assert!(merged(&library).is_empty());
    reversibly(&mut library, &mut history, restore("cat"));
    assert_eq!(merged(&library), [line("kitty", "cat", Some(1))]);
    reversibly(&mut library, &mut history, unmerge("kitty"));
    assert_eq!(having(&library, &pictures, "kitty"), [0]);
    assert_eq!(having(&library, &pictures, "cat"), [1]);
}

#[test]
fn removed_automatic_tags_do_not_come_back_with_a_merge() {
    let dir = TempDir::new("unmerge-automatic");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    auto_tag(&mut library, &pictures, &["saber"]);
    history
        .apply(&mut library, &add("fate"), &pictures[1..])
        .unwrap();
    let saber = id(&library, "saber");
    history
        .manage(&mut library, &merge_into(saber, "fate"))
        .unwrap();
    library
        .edit(|edit| edit.remove_automatic(Some(&pictures), true))
        .unwrap();
    reversibly(&mut library, &mut history, unmerge("saber"));
    assert!(having(&library, &pictures, "saber").is_empty());
    assert_eq!(having(&library, &pictures, "fate"), [1]);
}

#[test]
fn an_edited_file_is_reached_by_removing_a_merge() {
    let dir = TempDir::new("unmerge-edited");
    let (mut library, pictures, _) = library(&dir, 2);
    let mut history = History::default();
    history
        .apply(&mut library, &add("saber"), &pictures[..1])
        .unwrap();
    history
        .apply(&mut library, &add("fate"), &pictures[..0])
        .unwrap();
    library
        .edit(|edit| edit.tag_for("fate", Category::General))
        .unwrap();
    let saber = id(&library, "saber");
    history
        .manage(&mut library, &merge_into(saber, "fate"))
        .unwrap();
    library
        .edit(|edit| edit.carry_over(pictures[0], pictures[1]))
        .unwrap();
    reversibly(&mut library, &mut history, unmerge("saber"));
    assert_eq!(having(&library, &pictures, "saber"), [0, 1]);
}

#[test]
fn an_import_brings_the_merges_along() {
    let dir = TempDir::new("merge-import");
    let other = TempDir::new("merge-import-other");
    let (mut theirs, pictures, _) = library(&other, 2);
    let mut history = History::default();
    history
        .apply(&mut theirs, &add("saber"), &pictures[..1])
        .unwrap();
    history
        .apply(&mut theirs, &add("fate"), &pictures[1..])
        .unwrap();
    let fate = id(&theirs, "fate");
    old_alias(&mut theirs, "stay_night", fate);
    history
        .apply(&mut theirs, &add("sabre"), &pictures[..1])
        .unwrap();
    // One merge on top of another.
    let sabre = id(&theirs, "sabre");
    history
        .manage(&mut theirs, &merge_into(sabre, "saber"))
        .unwrap();
    let saber = id(&theirs, "saber");
    history
        .manage(&mut theirs, &merge_into(saber, "fate"))
        .unwrap();
    theirs.close_as_one_file().unwrap();

    let (mut ours, _, _) = library(&dir, 0);
    ours.merge(&other.path().join("library.db"), |_| Ok(()))
        .unwrap();
    assert_eq!(
        merged(&ours),
        [
            line("stay_night", "fate", None),
            line("sabre", "fate", Some(1)),
            line("saber", "fate", Some(1))
        ]
    );
    let mut history = History::default();
    reversibly(&mut ours, &mut history, unmerge("sabre"));
    let count = |library: &Library, name| library.tag_count(id(library, name)).unwrap();
    // The picture had both, so it keeps the kept one.
    assert_eq!((count(&ours, "sabre"), count(&ours, "fate")), (1, 2));
    reversibly(&mut ours, &mut history, unmerge("saber"));
    assert_eq!((count(&ours, "saber"), count(&ours, "fate")), (1, 1));
}

#[test]
fn what_two_merges_both_brought_stays_until_both_are_removed() {
    let dir = TempDir::new("unmerge-both");
    let (mut library, pictures, _) = library(&dir, 1);
    let mut history = History::default();
    history.apply(&mut library, &add("a x"), &pictures).unwrap();
    library
        .edit(|edit| {
            edit.tag_for("b", Category::General)?;
            edit.tag_for("c", Category::General)
        })
        .unwrap();
    let alone = everything(&library);
    // `a` into `b`, `x` into `c`, and then `b` into `c`.
    for (from, into) in [("a", "b"), ("x", "c"), ("b", "c")] {
        let merge = merge_into(id(&library, from), into);
        history.manage(&mut library, &merge).unwrap();
    }
    reversibly(&mut library, &mut history, unmerge("a"));
    // `x` had brought it too.
    assert_eq!(having(&library, &pictures, "c"), [0]);
    reversibly(&mut library, &mut history, unmerge("x"));
    assert!(having(&library, &pictures, "c").is_empty());
    reversibly(&mut library, &mut history, unmerge("b"));
    assert_eq!(everything(&library), alone);
}
