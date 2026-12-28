use std::path::Path;
use std::time::Duration;

use rusqlite::Connection;

use super::super::schema::MIGRATIONS;
use super::super::{ContentHash, Kind, NewPicture, Records, RelativePath, SavedSearch};
use super::*;
use crate::testing::TempDir;

fn open(dir: &TempDir) -> Library {
    Library::open(&dir.path().join("library.db")).unwrap()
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

fn relative(path: &str) -> RelativePath {
    RelativePath::new(Path::new(path)).unwrap()
}

/// Adds a picture with a file named after its contents.
fn add(library: &mut Library, contents: &str) -> PictureId {
    add_in(library, "pictures", contents)
}

fn add_in(library: &mut Library, folder: &str, contents: &str) -> PictureId {
    let root = std::env::temp_dir().join("booru-automatic").join(folder);
    library
        .edit(|edit| {
            let folder = edit.add_folder(&root)?;
            let picture = edit.add_picture(&still(contents))?;
            edit.record_file(folder, &relative(contents), picture, 1)?;
            Ok(picture)
        })
        .unwrap()
}

fn general(name: &str, score: f32) -> TagScore {
    TagScore {
        name: name.to_owned(),
        category: Category::General,
        score,
    }
}

fn found(picture: PictureId, tags: &[(&str, f32)]) -> TaggerResult {
    TaggerResult {
        picture,
        tags: tags
            .iter()
            .map(|&(name, score)| general(name, score))
            .collect(),
        ratings: Vec::new(),
    }
}

fn at(threshold: f32) -> impl Fn(&str, Category) -> f32 {
    move |_, _| threshold
}

/// Records at a threshold of 0.35.
fn record(library: &mut Library, tagger: &str, results: &[TaggerResult]) -> Recorded {
    library
        .edit(|edit| edit.record_results(tagger, "1.0", results, at(0.35)))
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

fn tag_by_hand(library: &mut Library, picture: PictureId, name: &str) -> TagId {
    library
        .edit(|edit| {
            let tag = edit.tag_for(name, Category::General)?;
            edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
            Ok(tag)
        })
        .unwrap()
}

fn take_off(library: &mut Library, picture: PictureId, name: &str) {
    library
        .edit(|edit| {
            let tag = edit.tag_named(name)?.unwrap();
            edit.remove_tag(picture, tag.id)
        })
        .unwrap();
}

fn unsure(library: &Library, picture: PictureId) -> u32 {
    library.automatic(picture).unwrap().unwrap().unsure
}

fn rating(library: &Library, picture: PictureId) -> (Option<Rating>, Option<Source>) {
    let picture = library.picture(picture).unwrap().unwrap();
    (picture.rating, picture.rating_by)
}

fn apply(library: &mut Library, tagger: &str, threshold: f32) -> Vec<PictureId> {
    let mut changed = Vec::new();
    let finished = library
        .apply_threshold(tagger, at(threshold), |so_far| {
            changed.extend_from_slice(so_far.changed);
            true
        })
        .unwrap();
    assert!(finished);
    changed
}

#[test]
fn scores_pack_small_and_come_back() {
    let scores: Vec<Kept> = [(1, 0), (2, 255), (130, 7), (70_000, 8), (1 << 40, 9)]
        .into_iter()
        .map(|(word, score)| Kept { word, score })
        .collect();
    assert_eq!(unpack(&pack(&scores)).unwrap(), scores);
    // A tagger's words are numbered close together.
    assert_eq!(pack(&scores[..2]).len(), 4);
    assert_eq!(unpack(&[]).unwrap(), []);
    assert!(unpack(&[0x80]).is_err());
    assert!(unpack(&[1]).is_err());
}

#[test]
fn scores_under_the_floor_are_not_kept() {
    let dir = TempDir::new("automatic-floor");
    let mut library = open(&dir);
    let one = add(&mut library, "one");
    record(
        &mut library,
        "model",
        &[found(one, &[("kept", SCORE_FLOOR), ("dropped", 0.09)])],
    );
    apply(&mut library, "model", 0.05);
    assert_eq!(names(&library, one), ["kept"]);
    let refused = library
        .edit(|edit| edit.record_results("model", "1.0", &[found(one, &[("a", 1.5)])], at(0.35)));
    assert!(refused.is_err());
    // All or nothing, so what was there stays.
    assert_eq!(names(&library, one), ["kept"]);
}

#[test]
fn a_picture_is_recorded_also_when_nothing_is_found() {
    let dir = TempDir::new("automatic-nothing");
    let mut library = open(&dir);
    let (one, two) = (add(&mut library, "one"), add(&mut library, "two"));
    assert_eq!(library.not_looked_at(None).unwrap(), [one, two]);
    assert_eq!(library.automatic(one).unwrap(), None);

    let before = now();
    let recorded = record(&mut library, "model", &[found(one, &[("sky", 0.2)])]);
    assert_eq!(recorded.pictures, [one]);
    assert_eq!(names(&library, one), [""; 0]);
    let automatic = library.automatic(one).unwrap().unwrap();
    let by = automatic.by.unwrap();
    assert_eq!((by.tagger.as_str(), by.version.as_str()), ("model", "1.0"));
    assert!(by.when >= before && by.when <= now());
    assert_eq!(library.not_looked_at(None).unwrap(), [two]);
    // A tag is not made for a score that does not pass.
    assert_eq!(library.tag_named("sky").unwrap(), None);
}

#[test]
fn a_tag_is_given_where_its_score_reaches_what_it_needs() {
    let dir = TempDir::new("automatic-needed");
    let mut library = open(&dir);
    let one = add(&mut library, "one");
    let results = [TaggerResult {
        picture: one,
        tags: vec![
            general("sky", 0.35),
            general("sea", 0.33),
            TagScore {
                name: "Hatsune Miku".to_owned(),
                category: Category::Character,
                score: 0.8,
            },
        ],
        ratings: Vec::new(),
    }];
    library
        .edit(|edit| {
            edit.record_results("model", "1.0", &results, |_, category| match category {
                Category::Character => 0.85,
                _ => 0.35,
            })
        })
        .unwrap();
    assert_eq!(names(&library, one), ["sky"]);
    let on = &library.tags_of(one).unwrap()[0];
    assert_eq!(on.source, Source::Tagger("model".to_owned()));
    assert!((on.confidence - 0.35).abs() < 0.003);

    apply(&mut library, "model", 0.3);
    assert_eq!(names(&library, one), ["hatsune_miku", "sea", "sky"]);
    let miku = library.tag_named("hatsune_miku").unwrap().unwrap();
    assert_eq!(miku.category, Category::Character);
}

#[test]
fn tagging_again_replaces_the_earlier_taggers_tags() {
    let dir = TempDir::new("automatic-again");
    let mut library = open(&dir);
    let one = add(&mut library, "one");
    record(
        &mut library,
        "first",
        &[found(one, &[("sky", 0.9), ("sea", 0.9)])],
    );
    tag_by_hand(&mut library, one, "mine");

    record(
        &mut library,
        "second",
        &[found(one, &[("sea", 0.6), ("tree", 0.9)])],
    );
    assert_eq!(names(&library, one), ["mine", "sea", "tree"]);
    let second = Source::Tagger("second".to_owned());
    let tags = library.tags_of(one).unwrap();
    assert!(tags[1..].iter().all(|on| on.source == second));
    let by = library.automatic(one).unwrap().unwrap().by.unwrap();
    assert_eq!(by.tagger, "second");
    // The first one's scores are gone with its tags.
    assert_eq!(apply(&mut library, "first", 0.1), []);
    assert_eq!(names(&library, one), ["mine", "sea", "tree"]);
}

#[test]
fn a_hand_and_an_import_outrank_a_tagger_and_a_removal_stays() {
    let dir = TempDir::new("automatic-ranks");
    let mut library = open(&dir);
    let one = add(&mut library, "one");
    record(&mut library, "model", &[found(one, &[("off", 0.9)])]);
    take_off(&mut library, one, "off");
    tag_by_hand(&mut library, one, "mine");
    library
        .edit(|edit| {
            let tag = edit.tag_for("theirs", Category::General)?;
            edit.add_tag(one, tag, &Source::Import, 1.0)
        })
        .unwrap();

    for tagger in ["model", "other"] {
        record(
            &mut library,
            tagger,
            &[found(one, &[("off", 1.0), ("mine", 0.5), ("theirs", 0.5)])],
        );
        apply(&mut library, tagger, 0.1);
        assert_eq!(names(&library, one), ["mine", "theirs"]);
        let tags = library.tags_of(one).unwrap();
        assert_eq!(tags[0].source, Source::Hand);
        assert_eq!(tags[1].source, Source::Import);
        assert_eq!((tags[0].confidence, tags[1].confidence), (1.0, 1.0));
    }
    // Nor does a threshold that nothing passes take them off.
    apply(&mut library, "other", 1.1);
    assert_eq!(names(&library, one), ["mine", "theirs"]);
}

#[test]
fn aliases_are_followed_and_a_name_that_cannot_be_a_tag_is_counted() {
    let dir = TempDir::new("automatic-names");
    let mut library = open(&dir);
    let (one, two) = (add(&mut library, "one"), add(&mut library, "two"));
    let cat = library
        .edit(|edit| {
            let cat = edit.tag_for("cat", Category::Meta)?;
            edit.add_alias("kitty", cat)?;
            Ok(cat)
        })
        .unwrap();
    let recorded = record(
        &mut library,
        "model",
        &[
            // Both are one tag here, and the surer one counts.
            found(one, &[("Kitty", 0.4), ("cat", 0.9), ("-_-", 0.9)]),
            // Too low to matter, so not counted.
            found(two, &[("a,b", 0.9), ("*", 0.05), ("Blue  Sky", 0.9)]),
        ],
    );
    assert_eq!(recorded.skipped, 2);
    let tags = library.tags_of(one).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].tag.id, cat);
    assert_eq!(tags[0].tag.category, Category::Meta);
    assert!((tags[0].confidence - 0.9).abs() < 0.003);
    assert_eq!(unsure(&library, one), 0);
    assert_eq!(names(&library, two), ["blue_sky"]);
}

#[test]
fn the_tags_that_only_just_passed_are_counted() {
    let dir = TempDir::new("automatic-unsure");
    let mut library = open(&dir);
    let one = add(&mut library, "one");
    record(
        &mut library,
        "model",
        &[found(
            one,
            &[
                ("a", 0.36),
                ("b", 0.44),
                ("c", 0.46),
                ("d", 0.99),
                ("e", 0.3),
            ],
        )],
    );
    assert_eq!(unsure(&library, one), 2);
    apply(&mut library, "model", 0.3);
    assert_eq!(names(&library, one).len(), 5);
    // 0.36 and 0.3 are less than 0.1 above 0.3.
    assert_eq!(unsure(&library, one), 2);

    // A hand that keeps or removes one takes it out of the count, and an undo
    // puts it back.
    let a = library.tag_named("a").unwrap().unwrap().id;
    let e = library.tag_named("e").unwrap().unwrap().id;
    let kept = library
        .edit(|edit| edit.add_tag(one, a, &Source::Hand, 1.0))
        .unwrap();
    assert_eq!(unsure(&library, one), 1);
    let removed = library.edit(|edit| edit.remove_tag(one, e)).unwrap();
    assert_eq!(unsure(&library, one), 0);
    library
        .edit(|edit| {
            edit.restore_tag(one, a, kept.as_ref())?;
            edit.restore_tag(one, e, removed.as_ref())
        })
        .unwrap();
    assert_eq!(unsure(&library, one), 2);
    // Also when the tag itself goes.
    library.edit(|edit| edit.restore_tag(one, e, None)).unwrap();
    assert_eq!(unsure(&library, one), 1);
}

#[test]
fn a_new_threshold_applies_to_what_that_tagger_looked_at() {
    let dir = TempDir::new("automatic-threshold");
    let mut library = open(&dir);
    let pictures: Vec<PictureId> = (0..200)
        .map(|number| add(&mut library, &format!("{number}")))
        .collect();
    let results: Vec<TaggerResult> = pictures[..150]
        .iter()
        .map(|&picture| found(picture, &[("sure", 0.9), ("maybe", 0.2)]))
        .collect();
    record(&mut library, "model", &results);
    record(
        &mut library,
        "other",
        &[found(pictures[150], &[("maybe", 0.2)])],
    );

    assert_eq!(apply(&mut library, "model", 0.15), pictures[..150]);
    assert_eq!(names(&library, pictures[149]), ["maybe", "sure"]);
    assert_eq!(names(&library, pictures[150]), [""; 0]);
    // Nothing changes the second time.
    assert_eq!(apply(&mut library, "model", 0.15), []);
    assert_eq!(apply(&mut library, "model", 0.5), pictures[..150]);
    assert_eq!(names(&library, pictures[0]), ["sure"]);
    assert_eq!(apply(&mut library, "no such tagger", 0.5), []);
}

#[test]
fn a_new_threshold_can_be_stopped_and_finished_later() {
    let dir = TempDir::new("automatic-stopped");
    let mut library = open(&dir);
    let pictures: Vec<PictureId> = (0..100)
        .map(|number| add(&mut library, &format!("{number}")))
        .collect();
    let results: Vec<TaggerResult> = pictures
        .iter()
        .map(|&picture| found(picture, &[("a", 0.2)]))
        .collect();
    record(&mut library, "model", &results);

    let (mut done, mut total) = (0, 0);
    let finished = library
        .apply_in_slices(Duration::ZERO, "model", at(0.15), |so_far| {
            (done, total) = (so_far.done, so_far.total);
            false
        })
        .unwrap();
    assert!(!finished);
    assert_eq!((done, total), (32, 100));
    assert_eq!(names(&library, pictures[31]), ["a"]);
    assert_eq!(names(&library, pictures[32]), [""; 0]);
    assert_eq!(apply(&mut library, "model", 0.15), pictures[32..]);
}

#[test]
fn others_can_write_while_a_new_threshold_is_applied() {
    let dir = TempDir::new("automatic-meanwhile");
    let mut library = open(&dir);
    let pictures: Vec<PictureId> = (0..100)
        .map(|number| add(&mut library, &format!("{number}")))
        .collect();
    let results: Vec<TaggerResult> = pictures
        .iter()
        .map(|&picture| found(picture, &[("a", 0.2)]))
        .collect();
    record(&mut library, "model", &results);

    let mut other = open(&dir);
    let last = *pictures.last().unwrap();
    let mut wrote = false;
    let finished = library
        .apply_in_slices(Duration::ZERO, "model", at(0.15), |_| {
            if !wrote {
                // By hand, and by a run that knows a name not seen before.
                tag_by_hand(&mut other, pictures[0], "mine");
                record(&mut other, "model", &[found(last, &[("late", 0.9)])]);
                wrote = true;
            }
            true
        })
        .unwrap();
    assert!(finished);
    assert_eq!(names(&library, pictures[0]), ["a", "mine"]);
    assert_eq!(names(&library, last), ["late"]);
}

#[test]
fn the_best_rating_is_set_where_nobody_has_set_one() {
    let dir = TempDir::new("automatic-rating");
    let mut library = open(&dir);
    let one = add(&mut library, "one");
    let rated = |ratings: &[(Rating, f32)]| TaggerResult {
        picture: one,
        tags: Vec::new(),
        ratings: ratings.to_vec(),
    };
    let model = Some(Source::Tagger("model".to_owned()));
    record(
        &mut library,
        "model",
        &[rated(&[
            (Rating::General, 0.2),
            (Rating::Sensitive, 0.6),
            (Rating::Questionable, 0.15),
            (Rating::Explicit, 0.05),
        ])],
    );
    assert_eq!(
        rating(&library, one),
        (Some(Rating::Sensitive), model.clone())
    );
    record(&mut library, "model", &[rated(&[(Rating::General, 0.9)])]);
    assert_eq!(
        rating(&library, one),
        (Some(Rating::General), model.clone())
    );
    // A tagger that gives no ratings leaves the one there is.
    record(&mut library, "words", &[rated(&[])]);
    assert_eq!(
        rating(&library, one),
        (Some(Rating::General), model.clone())
    );
    // One that gives ratings replaces it.
    record(
        &mut library,
        "other",
        &[rated(&[(Rating::Questionable, 0.7)])],
    );
    let other = Some(Source::Tagger("other".to_owned()));
    assert_eq!(rating(&library, one), (Some(Rating::Questionable), other));
    // Removing automatic tags takes off a rating kept from an earlier look.
    record(&mut library, "words", &[rated(&[])]);
    library
        .edit(|edit| edit.remove_automatic(Some(&[one]), false))
        .unwrap();
    assert_eq!(rating(&library, one), (None, None));

    for source in [Source::Import, Source::Hand] {
        library
            .edit(|edit| edit.set_rating(one, Some(Rating::Explicit), &source))
            .unwrap();
        record(&mut library, "model", &[rated(&[(Rating::General, 0.9)])]);
        record(&mut library, "words", &[rated(&[])]);
        assert_eq!(
            rating(&library, one),
            (Some(Rating::Explicit), Some(source))
        );
    }
    // One taken off by hand stays off.
    library
        .edit(|edit| edit.set_rating(one, None, &Source::Hand))
        .unwrap();
    record(&mut library, "model", &[rated(&[(Rating::General, 0.9)])]);
    assert_eq!(rating(&library, one), (None, Some(Source::Hand)));
}

#[test]
fn removing_automatic_tags_keeps_the_users_and_leaves_the_picture_alone() {
    let dir = TempDir::new("automatic-remove");
    let mut library = open(&dir);
    let (one, two) = (add(&mut library, "one"), add(&mut library, "two"));
    let results = [one, two].map(|picture| TaggerResult {
        ratings: vec![(Rating::General, 0.9)],
        ..found(picture, &[("auto", 0.9), ("off", 0.9)])
    });
    record(&mut library, "model", &results);
    take_off(&mut library, one, "off");
    tag_by_hand(&mut library, one, "mine");

    let changed = library
        .edit(|edit| edit.remove_automatic(Some(&[one]), true))
        .unwrap();
    assert_eq!(changed, [one]);
    assert_eq!(names(&library, one), ["mine"]);
    assert_eq!(rating(&library, one), (None, None));
    assert_eq!(names(&library, two), ["auto", "off"]);
    let automatic = library.automatic(one).unwrap().unwrap();
    assert!(automatic.removed && automatic.by.is_none());
    assert_eq!(library.not_looked_at(None).unwrap(), []);

    // Neither a run, a new threshold nor "tag everything again" touches it.
    assert_eq!(record(&mut library, "model", &results[..1]).left_alone, 1);
    apply(&mut library, "model", 0.1);
    assert_eq!(library.edit(|edit| edit.tag_again(None)).unwrap(), 1);
    assert_eq!(library.left_to_tag_again(None).unwrap(), [two]);
    assert_eq!(names(&library, one), ["mine"]);

    // Until the user asks. What was taken off by hand is still off.
    library.edit(|edit| edit.ask_to_tag(&[one])).unwrap();
    assert_eq!(library.left_to_tag_again(None).unwrap(), [one, two]);
    assert_eq!(record(&mut library, "model", &results[..1]).left_alone, 0);
    assert_eq!(names(&library, one), ["auto", "mine"]);
    assert_eq!(library.left_to_tag_again(None).unwrap(), [two]);

    // Everything, without a wish to leave them alone.
    let changed = library
        .edit(|edit| edit.remove_automatic(None, false))
        .unwrap();
    assert_eq!(changed, [one, two]);
    assert_eq!(names(&library, one), ["mine"]);
    assert_eq!(names(&library, two), [""; 0]);
    assert_eq!(library.not_looked_at(None).unwrap(), [one, two]);
}

#[test]
fn what_is_to_be_tagged_is_listed_by_folder() {
    let dir = TempDir::new("automatic-folders");
    let mut library = open(&dir);
    let first = add_in(&mut library, "first", "one");
    let second = add_in(&mut library, "second", "two");
    let gone = add_in(&mut library, "second", "three");
    let folders: Vec<FolderId> = library
        .folders()
        .unwrap()
        .into_iter()
        .map(|folder| folder.id)
        .collect();
    library
        .edit(|edit| edit.set_missing(folders[1], &relative("three"), true))
        .unwrap();

    assert_eq!(library.not_looked_at(None).unwrap(), [first, second]);
    let only = Some(&folders[1..]);
    assert_eq!(library.not_looked_at(only).unwrap(), [second]);
    assert_eq!(library.not_looked_at(Some(&[])).unwrap(), []);

    let results = [first, second, gone].map(|picture| found(picture, &[("a", 0.9)]));
    record(&mut library, "model", &results);
    assert_eq!(library.edit(|edit| edit.tag_again(only)).unwrap(), 1);
    assert_eq!(library.left_to_tag_again(None).unwrap(), [second]);
    assert_eq!(library.left_to_tag_again(Some(&folders[..1])).unwrap(), []);
    // The tags stay meanwhile.
    assert_eq!(names(&library, second), ["a"]);
    assert_eq!(library.edit(|edit| edit.tag_again(None)).unwrap(), 2);
    assert_eq!(library.left_to_tag_again(None).unwrap(), [first, second]);
}

#[test]
fn an_edited_file_keeps_its_tags_and_counts_as_not_looked_at() {
    let dir = TempDir::new("automatic-edited");
    let mut library = open(&dir);
    let before = add(&mut library, "before");
    let results = [TaggerResult {
        ratings: vec![(Rating::General, 0.9)],
        ..found(before, &[("auto", 0.4)])
    }];
    record(&mut library, "model", &results);
    let after = add(&mut library, "after");
    library.edit(|edit| edit.carry_over(before, after)).unwrap();
    assert_eq!(names(&library, after), ["auto"]);
    assert_eq!(library.automatic(after).unwrap(), None);
    assert!(library.not_looked_at(None).unwrap().contains(&after));
    // The next look replaces what was carried over.
    record(&mut library, "model", &[found(after, &[("new", 0.9)])]);
    assert_eq!(names(&library, after), ["new"]);
    // This look gave no rating, so the carried one stays.
    let model = Some(Source::Tagger("model".to_owned()));
    assert_eq!(rating(&library, after), (Some(Rating::General), model));

    // The wish to be left alone goes with the picture.
    library
        .edit(|edit| edit.remove_automatic(Some(&[before]), true))
        .unwrap();
    let again = add(&mut library, "again");
    library.edit(|edit| edit.carry_over(before, again)).unwrap();
    assert!(library.automatic(again).unwrap().unwrap().removed);
    assert!(!library.not_looked_at(None).unwrap().contains(&again));
}

#[test]
fn a_merge_brings_what_taggers_found_and_a_new_threshold_applies_to_it() {
    let dir = TempDir::new("automatic-merge-new");
    let mut other = Library::open(&dir.path().join("theirs.db")).unwrap();
    // So that the two libraries number words differently.
    let padding = add(&mut other, "padding");
    record(
        &mut other,
        "old",
        &[found(padding, &[("x", 0.9), ("y", 0.9)])],
    );
    let one = add(&mut other, "one");
    record(
        &mut other,
        "model",
        &[TaggerResult {
            ratings: vec![(Rating::Explicit, 0.9)],
            ..found(one, &[("sure", 0.9), ("just", 0.4), ("maybe", 0.2)])
        }],
    );
    let left = add(&mut other, "left alone");
    other
        .edit(|edit| edit.remove_automatic(Some(&[left]), true))
        .unwrap();
    other.close_as_one_file().unwrap();

    let mut library = open(&dir);
    let mine = add(&mut library, "mine");
    record(&mut library, "model", &[found(mine, &[("maybe", 0.2)])]);
    library
        .merge(&dir.path().join("theirs.db"), |_| Ok(()))
        .unwrap();

    let id = |library: &Library, contents: &str| {
        let hash = ContentHash::of(contents.as_bytes());
        library.picture_by_hash(hash).unwrap().unwrap().id
    };
    let one = id(&library, "one");
    assert_eq!(names(&library, one), ["just", "sure"]);
    assert_eq!(unsure(&library, one), 1);
    let model = Source::Tagger("model".to_owned());
    assert_eq!(rating(&library, one), (Some(Rating::Explicit), Some(model)));
    assert!(
        library
            .automatic(id(&library, "left alone"))
            .unwrap()
            .unwrap()
            .removed
    );

    apply(&mut library, "model", 0.15);
    assert_eq!(names(&library, one), ["just", "maybe", "sure"]);
    assert_eq!(names(&library, mine), ["maybe"]);
}

#[test]
fn a_merge_keeps_one_taggers_tags_and_the_users_say_wins() {
    let dir = TempDir::new("automatic-merge-both");
    let mut other = Library::open(&dir.path().join("theirs.db")).unwrap();
    let both = add(&mut other, "both");
    let left = add(&mut other, "left here");
    let edited = add(&mut other, "edited");
    let rated = add(&mut other, "rated");
    let results = [both, left, edited, rated].map(|picture| TaggerResult {
        ratings: vec![(Rating::Explicit, 0.9)],
        ..found(picture, &[("theirs", 0.9), ("wrong", 0.9)])
    });
    record(&mut other, "second", &results);
    take_off(&mut other, both, "wrong");
    tag_by_hand(&mut other, both, "by_their_hand");
    other
        .edit(|edit| edit.set_rating(rated, Some(Rating::Questionable), &Source::Hand))
        .unwrap();
    other.close_as_one_file().unwrap();

    let mut library = open(&dir);
    let both = add(&mut library, "both");
    let left = add(&mut library, "left here");
    let edited = add(&mut library, "edited");
    let rated = add(&mut library, "rated");
    let mine = |picture| TaggerResult {
        ratings: vec![(Rating::General, 0.9)],
        ..found(picture, &[("ours", 0.9), ("wrong", 0.9)])
    };
    record(
        &mut library,
        "first",
        &[mine(both), mine(left), mine(rated)],
    );
    library
        .edit(|edit| edit.remove_automatic(Some(&[left]), true))
        .unwrap();
    // Tags that no record stands for, as after a file was edited.
    let carried = add(&mut library, "before edit");
    record(&mut library, "first", &[mine(carried)]);
    library
        .edit(|edit| edit.carry_over(carried, edited))
        .unwrap();
    library
        .merge(&dir.path().join("theirs.db"), |_| Ok(()))
        .unwrap();

    let by = |library: &Library, picture| {
        let automatic = library.automatic(picture).unwrap().unwrap();
        automatic.by.map(|by| by.tagger)
    };
    let first = Some(Source::Tagger("first".to_owned()));
    let second = Some(Source::Tagger("second".to_owned()));
    // Looked at here: its tagger stays, and their hand still counts.
    assert_eq!(names(&library, both), ["by_their_hand", "ours"]);
    assert_eq!(by(&library, both).as_deref(), Some("first"));
    assert_eq!(
        rating(&library, both),
        (Some(Rating::General), first.clone())
    );
    // Left alone here: nothing automatic comes.
    assert_eq!(names(&library, left), [""; 0]);
    assert_eq!(rating(&library, left), (None, None));
    assert!(library.automatic(left).unwrap().unwrap().removed);
    // Carried here, looked at there.
    assert_eq!(names(&library, edited), ["theirs", "wrong"]);
    assert_eq!(by(&library, edited).as_deref(), Some("second"));
    assert_eq!(rating(&library, edited), (Some(Rating::Explicit), second));
    // A rating by hand outranks the one a tagger gave here.
    let hand = Some(Source::Hand);
    assert_eq!(rating(&library, rated), (Some(Rating::Questionable), hand));
}

#[test]
fn an_exported_copy_holds_it_all() {
    let dir = TempDir::new("automatic-copy");
    let mut library = open(&dir);
    let one = add(&mut library, "one");
    record(&mut library, "model", &[found(one, &[("maybe", 0.2)])]);
    let copy = dir.path().join("copy.db");
    library.snapshot(&copy).unwrap();
    let mut copy = Library::open_existing(&copy).unwrap();
    assert_eq!(
        copy.automatic(one).unwrap(),
        library.automatic(one).unwrap()
    );
    apply(&mut copy, "model", 0.15);
    assert_eq!(names(&copy, one), ["maybe"]);
}

#[test]
fn an_older_library_upgrades_without_losing_anything() {
    let dir = TempDir::new("automatic-upgrade");
    let file = dir.path().join("library.db");
    drop(Library::open_with(&file, &MIGRATIONS[..3]).unwrap());
    // Written as the older version wrote it.
    Connection::open(&file)
        .unwrap()
        .execute_batch(
            "INSERT INTO folders (id, path) VALUES (1, '/pictures');
             INSERT INTO pictures
                 (id, hash, size, width, height, kind, added, rating, rating_by, stars)
                 VALUES (1, zeroblob(32), 3, 1, 1, 'png', 5, 's', 'hand', 4);
             INSERT INTO files (folder_id, path, picture_id, modified)
                 VALUES (1, 'one.png', 1, 1);
             INSERT INTO tags (id, name, category) VALUES (7, 'sky', 'general');
             INSERT INTO picture_tags (picture_id, tag_id, source, confidence)
                 VALUES (1, 7, 'hand', 1.0);
             INSERT INTO saved_searches (name, search) VALUES ('Skies', 'sky');",
        )
        .unwrap();

    let library = Library::open(&file).unwrap();
    let one = PictureId(1);
    assert_eq!(names(&library, one), ["sky"]);
    assert_eq!(
        rating(&library, one),
        (Some(Rating::Sensitive), Some(Source::Hand))
    );
    assert_eq!(library.picture(one).unwrap().unwrap().stars, 4);
    assert_eq!(library.files().unwrap().len(), 1);
    assert_eq!(
        library.saved_searches().unwrap(),
        [SavedSearch {
            name: "Skies".to_owned(),
            search: "sky".to_owned()
        }]
    );
    assert_eq!(library.not_looked_at(None).unwrap(), [one]);
}
