//! The settings' side of the taggers against the real background tagging, with
//! made-up downloaded taggers and an empty library.

use std::collections::BTreeMap;
use std::fs;
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use super::*;
use crate::library::Library;
use crate::searcher::Changes;
use crate::settings::TagWith;
use crate::taggers::BUILT_IN;
use crate::testing::TempDir;

struct Setup {
    dir: TempDir,
    taggers: TaggerSetup,
    settings: Settings,
    auto: AutoTagging,
}

impl Setup {
    /// With these taggers downloaded.
    fn new(label: &str, downloaded: &[usize]) -> Self {
        let dir = TempDir::new(label);
        for &at in downloaded {
            download(dir.path(), BUILT_IN[at].id);
        }
        let library = dir.path().join("library.db");
        drop(Library::open(&library).unwrap());
        let auto = AutoTagging::start(library, Changes::none(), &egui::Context::default());
        let mut taggers = TaggerSetup::new(Some(Store::new(dir.path().to_owned())));
        // Whatever the computer that runs the tests has.
        taggers.strong = Some(false);
        Self {
            dir,
            taggers,
            settings: Settings::default(),
            auto,
        }
    }

    /// Runs frames until `done`, and returns whether any had settings to save.
    #[track_caller]
    fn until(&mut self, what: &str, mut done: impl FnMut(&Self) -> bool) -> bool {
        let start = Instant::now();
        let mut save = false;
        loop {
            self.auto.update();
            save |= self.taggers.update(&mut self.settings, &mut self.auto);
            if done(self) {
                return save;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn sync(&mut self) {
        self.taggers.sync(&mut self.settings, &self.auto);
    }

    fn told(&self) -> (Option<&str>, u8) {
        let (folder, threshold) = self.taggers.told.as_ref().expect("told");
        let id = folder
            .as_ref()
            .and_then(|folder| folder.file_name()?.to_str());
        (id, *threshold)
    }
}

/// A tagger that can be opened, though not run, where a download would be.
fn download(store: &Path, id: &str) {
    let folder = store.join(id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("model.onnx"), b"not a model").unwrap();
    fs::write(folder.join("tags.txt"), "sky\n").unwrap();
    fs::write(
        folder.join(crate::autotag::SETTINGS),
        "name = Made up\nversion = 1\nmodel = model.onnx\ntags = tags.txt\nsize = 4\n\
         colors = rgb\nmean = 0\nstd = 1\nresize = bilinear\nfit = stretch\n\
         sigmoid = yes\nthreshold = 0.5\n",
    )
    .unwrap();
}

#[test]
fn the_tagger_in_use_is_the_chosen_one_once_it_is_downloaded() {
    let mut setup = Setup::new("setup-choose", &[1, 2]);
    // The one picked is not here.
    setup.settings.choose(&BUILT_IN[0]);
    setup.sync();
    assert_eq!(setup.told(), (None, 50));
    setup.settings.choose(&BUILT_IN[1]);
    setup.sync();
    assert_eq!(setup.told(), (Some("pixai-v1"), 50));
    setup.settings.tag_with = TagWith::General;
    setup.settings.set_threshold(BUILT_IN[2].id, 70);
    setup.sync();
    assert_eq!(setup.told(), (Some("ram-plus"), 70));
    // One that is not downloaded tags nothing.
    setup.settings.choose(&BUILT_IN[3]);
    setup.sync();
    assert_eq!(setup.told(), (None, 50));
}

#[test]
fn a_powerful_computer_starts_with_the_more_accurate_anime_tagger() {
    let mut setup = Setup::new("setup-strong", &[]);
    setup.sync();
    assert_eq!(setup.settings.tagger_id(), Some("wd-canary"));
    setup.taggers.strong = Some(true);
    setup.sync();
    assert_eq!(setup.settings.tagger_id(), Some("pixai-v1"));
    assert_eq!(setup.told(), (None, 50));
    // Picking the other one sticks.
    setup.settings.choose(&BUILT_IN[0]);
    setup.sync();
    assert_eq!(setup.settings.tagger_id(), Some("wd-canary"));
}

#[test]
fn a_model_that_is_here_is_used_over_the_computers_default() {
    for (here, strong) in [(0, true), (1, false)] {
        let mut setup = Setup::new("setup-here", &[here]);
        setup.taggers.strong = Some(strong);
        setup.sync();
        assert_eq!(setup.told(), (Some(BUILT_IN[here].id), 50));
        assert_eq!(setup.settings.anime_picked, None);
    }
}

#[test]
fn a_new_threshold_is_noted_until_it_has_been_applied() {
    let mut setup = Setup::new("setup-threshold", &[0]);
    setup.sync();
    setup.settings.set_threshold(BUILT_IN[0].id, 80);
    setup.settings.set_unapplied(BUILT_IN[0].id, true);
    setup.auto.library_changed();
    assert!(setup.until("applied", |setup| !setup.settings.unapplied(BUILT_IN[0].id)));
    assert_eq!(setup.told(), (Some("wd-canary"), 80));
}

#[test]
fn a_deleted_tagger_is_gone_from_the_list_at_once() {
    let mut setup = Setup::new("setup-delete", &[0, 3]);
    setup.sync();
    assert_eq!(setup.taggers.downloaded().len(), 2);
    setup.taggers.delete(&BUILT_IN[0], &setup.auto);
    assert_eq!(setup.taggers.downloaded().len(), 1);
    assert_eq!(setup.taggers.deleting(), [&BUILT_IN[0]]);
    setup.until("deleted", |setup| setup.taggers.deleting().is_empty());
    assert!(!setup.dir.path().join("wd-canary").exists());
    assert_eq!(setup.taggers.downloaded().len(), 1);
    assert!(setup.taggers.failures().is_empty());
    assert_eq!(setup.told(), (None, 50));
}

#[test]
fn what_is_downloaded_is_not_downloaded_again() {
    let mut setup = Setup::new("setup-again", &[0]);
    setup.taggers.download(&BUILT_IN[0], || ());
    assert!(setup.taggers.downloading().is_empty());
}

/// What a download of `id` that did not finish leaves.
fn half_downloaded(store: &Path, id: &str) {
    let folder = store.join(format!("{id}.partial"));
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("model.onnx.part"), [0; 30]).unwrap();
}

#[test]
fn an_unfinished_download_is_listed_until_it_is_deleted() {
    let mut setup = Setup::new("setup-unfinished", &[0]);
    half_downloaded(setup.dir.path(), BUILT_IN[1].id);
    setup.taggers.refresh();
    assert_eq!(setup.taggers.unfinished(), [(&BUILT_IN[1], 30)]);
    setup.taggers.delete(&BUILT_IN[1], &setup.auto);
    assert!(setup.taggers.unfinished().is_empty());
    setup.until("deleted", |setup| setup.taggers.deleting().is_empty());
    assert!(!setup.dir.path().join("pixai-v1.partial").exists());
    assert!(setup.taggers.unfinished().is_empty());
}

/// A server that is not there.
fn offline(setup: &mut Setup) {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", closed.local_addr().unwrap());
    let store = Store::at(setup.dir.path().to_owned(), address);
    setup.taggers = TaggerSetup::new(Some(store));
}

#[test]
fn a_download_that_fails_is_listed_as_unfinished_and_a_cancelled_one_is_not() {
    let mut setup = Setup::new("setup-fails", &[]);
    offline(&mut setup);
    let tagger = &BUILT_IN[0];
    half_downloaded(setup.dir.path(), tagger.id);
    // As the app wrote it, or the part would be taken for another version's.
    let note = setup.dir.path().join("wd-canary.partial/version");
    fs::write(note, tagger.version).unwrap();
    let part = setup
        .dir
        .path()
        .join("wd-canary.partial")
        .join(format!("{}.part", tagger.model.name));
    fs::write(part, [0; 30]).unwrap();
    setup.taggers.refresh();
    assert_eq!(setup.taggers.unfinished().len(), 1);

    setup.taggers.download(tagger, || ());
    // Not listed while it is on its way.
    assert!(setup.taggers.unfinished().is_empty());
    setup.until("failed", |setup| !setup.taggers.failures().is_empty());
    assert_eq!(setup.taggers.unfinished().len(), 1);

    setup.taggers.download(tagger, || ());
    setup.taggers.cancel(tagger);
    setup.until("removed", |setup| setup.taggers.cancelled.is_empty());
    assert!(setup.taggers.unfinished().is_empty());
}

/// The settings of a tagger of the user's own, with its files in `folder`.
fn described(folder: &Path, name: &str) -> BTreeMap<String, String> {
    download(folder, name);
    let folder = folder.join(name);
    let text = fs::read_to_string(folder.join(crate::autotag::SETTINGS)).unwrap();
    let mut settings = crate::autotag::settings_lines(&text).unwrap();
    for key in ["model", "tags"] {
        let file = folder.join(&settings[key]);
        settings.insert(key.to_owned(), file.to_str().unwrap().to_owned());
    }
    settings.insert("name".to_owned(), name.to_owned());
    settings
}

#[test]
fn ones_own_tagger_is_chosen_once_added_and_its_files_stay_when_it_is_removed() {
    let mut setup = Setup::new("setup-own", &[0]);
    setup.sync();
    let mine = described(&setup.dir.path().join("mine"), "Painter");
    let model = PathBuf::from(&mine["model"]);
    setup.taggers.add_own(mine, &mut setup.settings).unwrap();
    let id = setup.settings.own_tagger.clone().unwrap();
    assert_eq!(setup.settings.tag_with, TagWith::Own);
    setup.sync();
    assert_eq!(setup.told(), (Some(id.as_str()), 50));
    assert_eq!(setup.taggers.own()[0].name, "Painter");
    // So the menu on a picture tags with it.
    assert!(setup.taggers.ready(&setup.settings));

    // A threshold of its own, applied like a built-in one's.
    setup.settings.set_threshold(&id, 80);
    setup.settings.set_unapplied(&id, true);
    setup.auto.library_changed();
    setup.until("applied", |setup| !setup.settings.unapplied(&id));

    setup
        .taggers
        .remove_own(&id, &mut setup.settings, &setup.auto);
    assert!(setup.taggers.own().is_empty());
    assert_eq!(setup.settings.tagger_id(), None);
    assert!(setup.settings.thresholds.is_empty());
    assert!(!setup.taggers.ready(&setup.settings));
    setup.sync();
    assert_eq!(setup.told(), (None, 50));
    assert!(model.is_file());
}

#[test]
fn ones_own_tagger_whose_files_are_gone_tags_nothing_and_says_so() {
    let mut setup = Setup::new("setup-own-gone", &[]);
    let mine = described(&setup.dir.path().join("mine"), "Painter");
    let model = PathBuf::from(&mine["model"]);
    setup.taggers.add_own(mine, &mut setup.settings).unwrap();
    let said = |setup: &Setup| {
        let mut messages = Vec::new();
        setup.taggers.messages(&mut messages);
        messages
    };
    setup.until("in use", |setup| setup.told().0.is_some());
    assert!(said(&setup).is_empty());

    fs::remove_file(&model).unwrap();
    setup.taggers.refresh();
    setup.until("gone", |setup| setup.told().0.is_none());
    let messages = said(&setup);
    let [Message::Notice { text, .. }] = messages.as_slice() else {
        panic!("{messages:?}");
    };
    assert!(text.starts_with("Painter cannot be used: "), "{text}");
    assert!(
        text.ends_with("model.onnx is not there any more."),
        "{text}"
    );
    setup.taggers.dismiss(0);
    assert!(said(&setup).is_empty());
}
