//! The threads with a real library and real files, and a tagger made up of a
//! closure in place of the model's process.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use image::{Rgb, RgbImage};

use super::*;
use crate::indexer::walk::Mark;
use crate::library::{
    Category, ContentHash, Kind, NewPicture, Rating, RelativePath, Source, TagScore,
};
use crate::testing::TempDir;

/// What the made-up tagger is to do.
#[derive(Default)]
struct Behaviour {
    /// Pictures it has been given.
    given: AtomicUsize,
    /// How many of the next ones it fails on.
    failures: AtomicUsize,
    /// With one, it waits for a word before each picture.
    gate: Mutex<Option<Receiver<()>>>,
}

struct Setup {
    dir: TempDir,
    library: PathBuf,
    tagger: PathBuf,
    pictures: PathBuf,
    folder: FolderId,
    behaviour: Arc<Behaviour>,
}

impl Setup {
    fn new(label: &str) -> Self {
        let dir = TempDir::new(label);
        let tagger = dir.path().join("tagger");
        let pictures = dir.path().join("pictures");
        fs::create_dir_all(&tagger).unwrap();
        fs::create_dir_all(&pictures).unwrap();
        fs::write(
            tagger.join("tiny.onnx"),
            include_bytes!("../autotag/testdata/tiny.onnx"),
        )
        .unwrap();
        fs::write(tagger.join("tags.txt"), "red\nsky\n").unwrap();
        fs::write(
            tagger.join(crate::autotag::SETTINGS),
            "name = Tiny\nversion = 1\nmodel = tiny.onnx\ntags = tags.txt\nsize = 4\n\
             colors = rgb\nmean = 0\nstd = 1\nresize = bilinear\nfit = stretch\n\
             sigmoid = yes\nthreshold = 0.5\n",
        )
        .unwrap();
        let library = dir.path().join("library.db");
        let folder = Library::open(&library)
            .unwrap()
            .edit(|edit| edit.add_folder(&pictures))
            .unwrap();
        Self {
            dir,
            library,
            tagger,
            pictures,
            folder,
            behaviour: Arc::default(),
        }
    }

    fn open(&self) -> Library {
        Library::open(&self.library).unwrap()
    }

    fn file(&self, number: u32) -> PathBuf {
        self.pictures.join(format!("{number:03}.png"))
    }

    /// Writes a file of `contents` and records it, as the indexer would.
    fn record(&self, number: u32, contents: Option<&[u8]>) -> PictureId {
        let path = self.file(number);
        match contents {
            Some(contents) => fs::write(&path, contents).unwrap(),
            None => RgbImage::from_pixel(8, 8, Rgb([200, number as u8, (number >> 8) as u8]))
                .save(&path)
                .unwrap(),
        }
        let mark = Mark::of(&fs::metadata(&path).unwrap());
        let hash = ContentHash::of_file(&path).unwrap();
        let name = RelativePath::new(path.strip_prefix(&self.pictures).unwrap()).unwrap();
        self.open()
            .edit(|edit| {
                let id = edit.add_picture(&NewPicture {
                    hash,
                    size: mark.size,
                    width: 8,
                    height: 8,
                    kind: Kind::Png,
                    duration: None,
                    added: None,
                })?;
                edit.record_file(self.folder, &name, id, mark.modified)?;
                Ok(id)
            })
            .unwrap()
    }

    fn pictures(&self, count: u32) -> Vec<PictureId> {
        self.pictures_from(1, count)
    }

    fn pictures_from(&self, first: u32, last: u32) -> Vec<PictureId> {
        (first..=last)
            .map(|number| self.record(number, None))
            .collect()
    }

    /// Makes the tagger wait to be told before each picture. Dropping what
    /// this returns lets it go on by itself.
    fn gate(&self) -> Sender<()> {
        let (sender, receiver) = mpsc::channel();
        *self.behaviour.gate.lock().unwrap() = Some(receiver);
        sender
    }

    /// Starts the background tagging, as the app does.
    fn start(&self) -> AutoTagging {
        let behaviour = Arc::clone(&self.behaviour);
        let start: Start = Box::new(move |_| {
            let behaviour = Arc::clone(&behaviour);
            Ok(Box::new(move |_: &Prepared| {
                behaviour.given.fetch_add(1, Ordering::SeqCst);
                if let Some(gate) = &*behaviour.gate.lock().unwrap() {
                    let _ = gate.recv();
                }
                let failing = behaviour.failures.load(Ordering::SeqCst);
                if failing > 0 {
                    behaviour.failures.store(failing - 1, Ordering::SeqCst);
                    return Err("made to fail".to_owned());
                }
                let tag = |name: &str, score| TagScore {
                    name: name.to_owned(),
                    category: Category::General,
                    score,
                };
                Ok(Scores {
                    tags: vec![tag("red", 0.9), tag("sky", 0.7)],
                    ratings: vec![(Rating::Sensitive, 0.9)],
                })
            }))
        });
        let tagging = AutoTagging::with(self.library.clone(), Changes::none(), || (), start);
        tagging.use_tagger(Some(self.tagger.clone()), NORMAL, false);
        tagging.library_changed();
        tagging
    }

    /// The tags of a picture, by name.
    fn tags(&self, picture: PictureId) -> Vec<String> {
        let tags = self.open().tags_of(picture).unwrap();
        tags.into_iter().map(|tag| tag.tag.name).collect()
    }

    fn tagged(&self, pictures: &[PictureId]) -> usize {
        let library = self.open();
        pictures
            .iter()
            .filter(|&&picture| {
                let automatic = library.automatic(picture).unwrap();
                automatic.is_some_and(|automatic| automatic.by.is_some() && !automatic.again)
            })
            .count()
    }

    fn given(&self) -> usize {
        self.behaviour.given.load(Ordering::SeqCst)
    }
}

#[track_caller]
fn until(tagging: &mut AutoTagging, what: &str, mut done: impl FnMut(&AutoTagging) -> bool) {
    let start = Instant::now();
    loop {
        tagging.update();
        if done(tagging) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "{what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn finishing_tags_every_picture_once_and_leaves_what_was_done_by_hand() {
    let setup = Setup::new("auto-finish");
    let pictures = setup.pictures(20);
    let [first, second, third, last] = [pictures[0], pictures[1], pictures[2], pictures[19]];
    let mut library = setup.open();
    let (mine, sky) = library
        .edit(|edit| {
            let mine = edit.tag_for("mine", Category::General)?;
            let sky = edit.tag_for("sky", Category::General)?;
            edit.add_tag(first, mine, &Source::Hand, 1.0)?;
            // Taken off before the run.
            edit.add_tag(second, sky, &Source::Hand, 1.0)?;
            edit.remove_tag(second, sky)?;
            edit.set_rating(third, Some(Rating::Explicit), &Source::Hand)?;
            Ok((mine, sky))
        })
        .unwrap();
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "started", |_| setup.given() == 1);
    assert_eq!(tagging.progress().map(|progress| progress.total), Some(20));
    // And during it.
    library
        .edit(|edit| {
            edit.add_tag(last, mine, &Source::Hand, 1.0)?;
            edit.add_tag(last, sky, &Source::Hand, 1.0)?;
            edit.remove_tag(last, sky)
        })
        .unwrap();
    drop(gate);
    until(&mut tagging, "finished", |tagging| {
        tagging.progress().is_none() && setup.tagged(&pictures) == 20
    });
    assert_eq!(setup.given(), 20);
    assert_eq!(setup.tags(first), ["mine", "red", "sky"]);
    assert_eq!(setup.tags(second), ["red"]);
    assert_eq!(setup.tags(last), ["mine", "red"]);
    let rating = |picture| setup.open().picture(picture).unwrap().unwrap().rating;
    assert_eq!(rating(third), Some(Rating::Explicit));
    assert_eq!(rating(first), Some(Rating::Sensitive));
    until(&mut tagging, "the run is over", |_| {
        setup.open().tagging_run().unwrap() == TaggingRun::default()
    });
    tagging.close();
}

#[test]
fn a_run_cut_short_is_finished_at_the_next_start() {
    let setup = Setup::new("auto-restart");
    let pictures = setup.pictures(30);
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.finish();
    for _ in 0..12 {
        gate.send(()).unwrap();
    }
    until(&mut tagging, "part way", |_| setup.given() == 13);
    // Closed during the thirteenth, which is finished and written.
    let thread = tagging.thread.take();
    drop(tagging);
    drop(gate);
    thread.unwrap().join().unwrap();
    assert_eq!(setup.tagged(&pictures), 13);
    assert_eq!(setup.open().tagging_run().unwrap().done, 13);

    let gate = setup.gate();
    let mut tagging = setup.start();
    until(&mut tagging, "going on", |tagging| {
        let progress = tagging.progress();
        progress.is_some_and(|progress| (progress.done, progress.total) == (13, 30))
    });
    drop(gate);
    until(&mut tagging, "finished", |_| setup.tagged(&pictures) == 30);
    assert_eq!(setup.given(), 30);
    tagging.close();
}

#[test]
fn new_pictures_are_tagged_by_themselves() {
    let setup = Setup::new("auto-new");
    let old = setup.pictures(2);
    let mut tagging = setup.start();
    until(&mut tagging, "looked", |_| {
        let newest: Option<i64> = rusqlite::Connection::open(&setup.library)
            .unwrap()
            .query_row("SELECT seen FROM tagging_run", [], |row| row.get(0))
            .unwrap();
        newest.is_some()
    });
    let new = setup.record(3, None);
    tagging.library_changed();
    until(&mut tagging, "tagged", |_| setup.tagged(&[new]) == 1);
    assert_eq!(setup.tagged(&old), 0);
    assert_eq!(setup.given(), 1);
    tagging.close();
}

#[test]
fn pictures_on_screen_come_first() {
    let setup = Setup::new("auto-screen");
    let pictures = setup.pictures(5);
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.on_screen([setup.file(4)].iter());
    tagging.finish();
    until(&mut tagging, "started", |_| setup.given() == 1);
    // So that its result is written as soon as it is there.
    thread::sleep(BATCH_AGE);
    gate.send(()).unwrap();
    until(&mut tagging, "one written", |_| {
        setup.tagged(&pictures) == 1
    });
    assert_eq!(setup.tagged(&pictures[3..4]), 1);
    drop(gate);
    tagging.close();
}

#[test]
fn pausing_stops_after_the_picture_in_hand_and_the_grid_goes_first() {
    let setup = Setup::new("auto-pause");
    let pictures = setup.pictures(6);
    let mut tagging = setup.start();
    tagging.pause(true);
    tagging.finish();
    until(&mut tagging, "counted", |tagging| {
        tagging.progress().is_some()
    });
    thread::sleep(Duration::from_millis(100));
    assert_eq!(setup.given(), 0);
    // Held for the grid, but not for ever.
    tagging.hold(true);
    tagging.pause(false);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(setup.given(), 0);
    tagging.hold(false);
    until(&mut tagging, "finished", |_| setup.tagged(&pictures) == 6);
    tagging.close();
}

#[test]
fn a_picture_that_cannot_be_read_is_counted_and_not_tried_again() {
    let setup = Setup::new("auto-broken");
    let good = setup.pictures(2);
    let broken = setup.record(3, Some(b"not a picture"));
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "told", |tagging| !tagging.notices.is_empty());
    assert_eq!(
        tagging.notices,
        ["1 picture could not be read, so it was not tagged."]
    );
    assert_eq!(setup.tagged(&good), 2);
    assert!(setup.tags(broken).is_empty());
    tagging.close();

    let mut tagging = setup.start();
    tagging.finish();
    thread::sleep(Duration::from_millis(200));
    tagging.update();
    assert!(tagging.progress().is_none() && tagging.notices.is_empty());
    tagging.close();
}

#[test]
fn a_file_that_is_not_there_waits() {
    let setup = Setup::new("auto-missing");
    let pictures = setup.pictures(3);
    let away = setup.dir.path().join("away.png");
    fs::rename(setup.file(2), &away).unwrap();
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "the others", |tagging| {
        setup.tagged(&pictures) == 2 && tagging.progress().is_none()
    });
    assert!(tagging.notices.is_empty());
    fs::rename(&away, setup.file(2)).unwrap();
    tagging.library_changed();
    until(&mut tagging, "then that one", |_| {
        setup.tagged(&pictures) == 3
    });
    tagging.close();
}

#[test]
fn a_tagger_that_fails_three_times_in_a_row_is_stopped() {
    let setup = Setup::new("auto-fails");
    let pictures = setup.pictures(5);
    setup.behaviour.failures.store(3, Ordering::SeqCst);
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "stopped", |tagging| {
        tagging.progress().is_some_and(|progress| progress.failed)
    });
    assert_eq!(setup.given(), 3);
    assert_eq!(
        tagging.notices,
        ["Automatic tagging stopped: the tagger failed 3 times in a row. made to fail"]
    );
    // Told to go on, it does, and two failures are not enough to stop it.
    setup.behaviour.failures.store(2, Ordering::SeqCst);
    tagging.resume();
    until(&mut tagging, "finished", |_| setup.tagged(&pictures) == 5);
    assert_eq!(tagging.notices.len(), 1);
    tagging.close();
}

/// Pauses a run whose tagger waits at `gate`, lets the picture in hand be
/// finished, and then stops the run.
fn pause_and_stop(tagging: &mut AutoTagging, gate: Sender<()>) {
    tagging.pause(true);
    drop(gate);
    until(tagging, "paused", |tagging| {
        tagging.progress().is_some_and(|p| !p.pauses(true))
    });
    tagging.stop();
    assert!(tagging.progress().is_none(), "at once");
}

/// Waits until the run is over in the library too, and then a little, so that
/// anything it went on to tag would show.
fn stopped(setup: &Setup, tagging: &mut AutoTagging, untagged: usize) {
    until(tagging, "stopped", |tagging| {
        let library = setup.open();
        library.waiting_for_tagger().unwrap().is_empty()
            && library.tagging_run().unwrap() == TaggingRun::default()
            && tagging.untagged() == Some(untagged)
            && tagging.progress().is_none()
    });
    let given = setup.given();
    thread::sleep(Duration::from_millis(200));
    tagging.update();
    assert_eq!(setup.given(), given);
    assert!(tagging.progress().is_none());
}

/// A new picture is tagged by itself, and no other with it.
fn a_new_one_is_tagged(setup: &Setup, tagging: &mut AutoTagging, number: u32) {
    let given = setup.given();
    let new = setup.record(number, None);
    tagging.library_changed();
    until(tagging, "the new one", |tagging| {
        setup.tagged(&[new]) == 1 && tagging.progress().is_none()
    });
    assert_eq!(setup.given(), given + 1);
}

#[test]
fn a_stopped_run_stays_stopped_and_keeps_what_it_did() {
    let setup = Setup::new("auto-stop");
    let pictures = setup.pictures(6);
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "started", |_| setup.given() == 1);
    gate.send(()).unwrap();
    until(&mut tagging, "on to the next", |_| setup.given() == 2);
    pause_and_stop(&mut tagging, gate);
    stopped(&setup, &mut tagging, 4);
    // Those done, also the ones not yet written when it was stopped.
    assert_eq!(setup.tagged(&pictures[..2]), 2);
    tagging.close();

    // Nothing starts when the app is opened again.
    let mut tagging = setup.start();
    stopped(&setup, &mut tagging, 4);
    assert_eq!(setup.given(), 2);
    a_new_one_is_tagged(&setup, &mut tagging, 7);
    // "Finish tagging" takes the rest.
    tagging.finish();
    until(&mut tagging, "finished", |_| setup.tagged(&pictures) == 6);
    tagging.close();
}

#[test]
fn a_stopped_retag_leaves_the_rest_with_their_old_tags() {
    let setup = Setup::new("auto-stop-retag");
    let pictures = setup.pictures(4);
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "tagged", |tagging| {
        setup.tagged(&pictures) == 4 && tagging.progress().is_none()
    });
    let gate = setup.gate();
    tagging.retag_all();
    until(&mut tagging, "retagging", |_| setup.given() == 5);
    pause_and_stop(&mut tagging, gate);
    stopped(&setup, &mut tagging, 0);
    assert_eq!(setup.given(), 5);
    for &picture in &pictures {
        assert_eq!(setup.tags(picture), ["red", "sky"]);
    }
    a_new_one_is_tagged(&setup, &mut tagging, 5);
    tagging.close();
}

#[test]
fn stopping_also_drops_what_was_chosen() {
    let setup = Setup::new("auto-stop-chosen");
    let pictures = setup.pictures(5);
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.ask(pictures[..4].to_vec());
    until(&mut tagging, "started", |_| setup.given() == 1);
    pause_and_stop(&mut tagging, gate);
    stopped(&setup, &mut tagging, 4);
    assert_eq!(setup.given(), 1);
    assert_eq!(setup.tagged(&pictures), 1);
    a_new_one_is_tagged(&setup, &mut tagging, 6);
    tagging.close();
}

#[test]
fn a_run_that_failed_can_be_stopped() {
    let setup = Setup::new("auto-stop-failed");
    let pictures = setup.pictures(5);
    setup.behaviour.failures.store(3, Ordering::SeqCst);
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "failed", |tagging| {
        tagging.progress().is_some_and(|progress| progress.failed)
    });
    tagging.stop();
    stopped(&setup, &mut tagging, 5);
    assert_eq!(setup.tagged(&pictures), 0);
    a_new_one_is_tagged(&setup, &mut tagging, 6);
    tagging.close();
}

#[test]
fn stopping_says_how_many_could_not_be_read() {
    let setup = Setup::new("auto-stop-broken");
    setup.record(1, Some(b"not a picture"));
    setup.pictures_from(2, 4);
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "started", |_| setup.given() == 1);
    pause_and_stop(&mut tagging, gate);
    until(&mut tagging, "told", |tagging| !tagging.notices.is_empty());
    assert_eq!(
        tagging.notices,
        ["1 picture could not be read, so it was not tagged."]
    );
    tagging.close();
}

#[test]
fn a_folder_switched_off_keeps_the_rest_untagged() {
    let setup = Setup::new("auto-off");
    let pictures = setup.pictures(10);
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "started", |_| setup.given() == 1);
    tagging.set_folder(setup.folder, false);
    drop(gate);
    until(&mut tagging, "over", |tagging| tagging.progress().is_none());
    thread::sleep(Duration::from_millis(200));
    assert!(setup.tagged(&pictures) <= 1);
    assert!(setup.given() <= 2);
    tagging.close();
}

#[test]
fn a_new_threshold_applies_to_what_was_tagged_and_what_comes() {
    let setup = Setup::new("auto-threshold");
    let pictures = setup.pictures(3);
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "tagged", |_| setup.tagged(&pictures) == 3);
    assert_eq!(setup.tags(pictures[0]), ["red", "sky"]);

    // The tagger asks 0.5, which 100 makes 0.88: too much for the sky.
    tagging.set_threshold(100);
    let mut applied = Vec::new();
    until(&mut tagging, "applied", |tagging| {
        applied.clone_from(&tagging.applied);
        !applied.is_empty()
    });
    assert_eq!(applied, [(setup.tagger.clone(), 100)]);
    for &picture in &pictures {
        assert_eq!(setup.tags(picture), ["red"]);
    }
    // What is tagged from now on gets it too.
    let new = setup.record(4, None);
    tagging.library_changed();
    until(&mut tagging, "tagged", |_| setup.tagged(&[new]) == 1);
    assert_eq!(setup.tags(new), ["red"]);

    // And back, from the scores that were kept.
    tagging.set_threshold(NORMAL);
    until(&mut tagging, "back", |_| setup.tags(new).len() == 2);
    assert_eq!(setup.given(), 4);
    tagging.close();
}

#[test]
fn a_threshold_left_unapplied_is_applied_when_its_tagger_is_used() {
    let setup = Setup::new("auto-unapplied");
    let pictures = setup.pictures(2);
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "tagged", |_| setup.tagged(&pictures) == 2);
    tagging.close();

    // The app starts again, after being closed with the change half made.
    let mut tagging = setup.start();
    tagging.use_tagger(Some(setup.tagger.clone()), 100, true);
    until(&mut tagging, "applied", |tagging| {
        !tagging.applied.is_empty()
    });
    assert_eq!(setup.tags(pictures[1]), ["red"]);
    tagging.close();
}

#[test]
fn the_pictures_still_to_tag_are_counted_in_the_folders_that_are_on() {
    let setup = Setup::new("auto-count");
    let pictures = setup.pictures(5);
    let mut tagging = setup.start();
    until(&mut tagging, "counted", |tagging| {
        tagging.untagged() == Some(5)
    });
    tagging.set_folder(setup.folder, false);
    assert_eq!(tagging.folders_off(), [setup.folder]);
    until(&mut tagging, "off", |tagging| tagging.untagged() == Some(0));
    assert_eq!(tagging.folders_off(), [setup.folder]);
    tagging.set_folder(setup.folder, true);
    until(&mut tagging, "on", |tagging| tagging.untagged() == Some(5));
    assert_eq!(tagging.folders_off(), []);
    tagging.finish();
    until(&mut tagging, "tagged", |tagging| {
        setup.tagged(&pictures) == 5 && tagging.untagged() == Some(0)
    });
    tagging.close();
}

#[test]
fn deleting_the_tagger_in_use_ends_the_run_and_keeps_its_tags() {
    let mut setup = Setup::new("auto-delete");
    let store = setup.dir.path().join("taggers");
    let offered = &crate::taggers::BUILT_IN[0];
    let folder = store.join(offered.id);
    fs::create_dir_all(&store).unwrap();
    fs::rename(&setup.tagger, &folder).unwrap();
    setup.tagger = folder.clone();
    let pictures = setup.pictures(6);
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.finish();
    until(&mut tagging, "started", |_| setup.given() == 1);
    gate.send(()).unwrap();
    until(&mut tagging, "on to the next", |_| setup.given() == 2);

    tagging.delete(Store::new(store), offered);
    drop(gate);
    until(&mut tagging, "deleted", |tagging| {
        !tagging.deleted.is_empty()
    });
    assert_eq!(tagging.deleted, [(offered, None)]);
    assert!(!folder.exists());
    until(&mut tagging, "over", |tagging| tagging.progress().is_none());
    let tagged = setup.tagged(&pictures);
    assert!((1..6).contains(&tagged), "{tagged}");
    assert_eq!(setup.tags(pictures[0]), ["red", "sky"]);
    // None of the rest waits for the next tagger.
    assert!(setup.open().waiting_for_tagger().unwrap().is_empty());
    assert_eq!(tagging.untagged(), Some(6 - tagged));
    tagging.close();
}

#[test]
fn a_tagger_that_cannot_be_opened_is_said_so() {
    let setup = Setup::new("auto-no-tagger");
    let mut tagging = setup.start();
    tagging.use_tagger(Some(setup.dir.path().join("nothing")), NORMAL, false);
    until(&mut tagging, "told", |tagging| !tagging.notices.is_empty());
    assert!(
        tagging.notices[0].contains("tagger.txt"),
        "{:?}",
        tagging.notices
    );
    tagging.close();
}

#[test]
fn the_bar_says_how_far_it_is() {
    let mut progress = Progress {
        done: 120,
        total: 3112,
        ..Progress::default()
    };
    assert_eq!(progress.text(false), "tagging 120 of 3,112");
    progress.left = Some(Duration::from_secs(40 * 60 - 5));
    assert_eq!(
        progress.text(false),
        "tagging 120 of 3,112, about 40 min left"
    );
    assert_eq!(progress.text(true), "tagging paused, 120 of 3,112");
    progress.retagging = true;
    progress.left = Some(Duration::from_secs(3));
    assert_eq!(
        progress.text(false),
        "retagging 120 of 3,112, about 1 min left"
    );
    progress.failed = true;
    assert_eq!(progress.text(false), "retagging failed, 120 of 3,112");
    assert_eq!(duration(Duration::from_secs(3600)), "1 hr");
    assert_eq!(duration(Duration::from_secs(3 * 3600 + 61)), "3 hr 2 min");
}

#[test]
fn what_is_asked_for_is_tagged_during_a_pause_also_after_being_removed() {
    let setup = Setup::new("auto-asked");
    let pictures = setup.pictures(6);
    let mut tagging = setup.start();
    tagging.pause(true);
    tagging.finish();
    until(&mut tagging, "counted", |tagging| {
        tagging.progress().is_some()
    });
    setup
        .open()
        .edit(|edit| edit.remove_automatic(Some(&pictures[4..5]), true))
        .unwrap();
    tagging.library_changed();

    tagging.ask(vec![pictures[4], pictures[5]]);
    // The library is read after the progress was taken, and may be ahead of
    // it: wait for the progress to count both too.
    until(&mut tagging, "tagged those asked for", |tagging| {
        let counted = tagging.progress();
        counted.is_some_and(|p| (p.done, p.chosen) == (2, 0)) && setup.tagged(&pictures[4..]) == 2
    });
    thread::sleep(Duration::from_millis(100));
    tagging.update();
    assert_eq!(setup.given(), 2, "the rest stay paused");
    let progress = tagging.progress().unwrap();
    assert_eq!(progress.text(true), "tagging paused, 2 of 6");

    // One that was tagged before is tagged again.
    tagging.ask(vec![pictures[5]]);
    until(&mut tagging, "tagged it again", |_| setup.given() == 3);
    tagging.pause(false);
    until(&mut tagging, "finished", |_| setup.tagged(&pictures) == 6);
    assert_eq!(setup.given(), 7);
    tagging.close();
}

#[test]
fn a_pause_holds_what_was_asked_for_before_it() {
    let setup = Setup::new("auto-hold");
    let pictures = setup.pictures(8);
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.ask(pictures.clone());
    until(&mut tagging, "began", |_| setup.given() == 1);
    tagging.pause(true);
    drop(gate);
    thread::sleep(Duration::from_millis(300));
    tagging.update();
    assert_eq!(setup.given(), 1, "the one in hand, and no more");
    let progress = tagging.progress().unwrap();
    assert_eq!(progress.text(true), "tagging paused, 1 of 8");
    assert!(!progress.pauses(true), "the button says Resume");

    // One chosen during the pause goes through, and Pause holds it too.
    let gate = setup.gate();
    tagging.ask(vec![pictures[7]]);
    until(&mut tagging, "began the chosen one", |tagging| {
        setup.given() == 2 && tagging.progress().is_some_and(|p| p.chosen == 1)
    });
    assert!(tagging.progress().unwrap().pauses(true));
    tagging.pause(true);
    drop(gate);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(setup.given(), 2);
    tagging.close();
}

#[test]
fn a_picture_chosen_again_is_in_the_total_once() {
    let setup = Setup::new("auto-twice");
    let pictures = setup.pictures(20);
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.finish();
    // Far enough for the first batch to be written.
    for _ in 0..10 {
        gate.send(()).unwrap();
    }
    until(&mut tagging, "began", |_| setup.given() == 11);
    tagging.ask(pictures[..3].to_vec());
    gate.send(()).unwrap();
    until(&mut tagging, "took the choice", |_| setup.given() == 12);
    tagging.update();
    let progress = tagging.progress().unwrap();
    assert_eq!(progress.total, 20, "{progress:?}");
    drop(gate);
    until(&mut tagging, "finished", |_| setup.given() == 23);
    tagging.close();
}

#[test]
fn what_is_asked_for_goes_ahead_of_the_rest() {
    let setup = Setup::new("auto-ahead");
    let pictures = setup.pictures(30);
    let gate = setup.gate();
    let mut tagging = setup.start();
    tagging.finish();
    // The first is with the tagger, and the second has been read.
    until(&mut tagging, "began", |_| setup.given() == 1);
    tagging.ask(pictures[25..].to_vec());
    for _ in 0..6 {
        gate.send(()).unwrap();
    }
    // Long enough that the next picture has all of them written.
    until(&mut tagging, "gave the next", |_| setup.given() == 7);
    thread::sleep(BATCH_AGE);
    gate.send(()).unwrap();
    until(&mut tagging, "wrote them", |_| setup.tagged(&pictures) >= 6);
    assert_eq!(setup.tagged(&pictures[25..]), 5, "they went first");
    drop(gate);
    tagging.close();
}

#[test]
fn the_bar_says_that_those_asked_for_go_on_during_a_pause() {
    let progress = Progress {
        done: 2,
        total: 1003,
        chosen: 3,
        ..Progress::default()
    };
    assert_eq!(progress.text(true), "tagging 3 you chose, the rest paused");
    let only = Progress {
        total: 5,
        ..progress
    };
    assert_eq!(only.text(true), "tagging 3 you chose");
}
