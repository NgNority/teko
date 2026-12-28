//! The settings' side of the taggers against the real background tagging, with
//! made-up downloaded taggers and an empty library.

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use super::*;
use crate::library::Library;
use crate::searcher::Changes;
use crate::taggers::Kind;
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
        let taggers = TaggerSetup::new(Some(Store::new(dir.path().to_owned())));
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
    // The first choice, the faster anime tagger, is not here.
    setup.taggers.sync(&setup.settings, &setup.auto);
    assert_eq!(setup.told(), (None, 50));
    setup.settings.choose(&BUILT_IN[1]);
    setup.taggers.sync(&setup.settings, &setup.auto);
    assert_eq!(setup.told(), (Some("pixai-v1"), 50));
    setup.settings.tag_with = Kind::General;
    setup.settings.set_threshold(&BUILT_IN[2], 70);
    setup.taggers.sync(&setup.settings, &setup.auto);
    assert_eq!(setup.told(), (Some("ram-plus"), 70));
    // One that is not downloaded tags nothing.
    setup.settings.choose(&BUILT_IN[3]);
    setup.taggers.sync(&setup.settings, &setup.auto);
    assert_eq!(setup.told(), (None, 50));
}

#[test]
fn a_new_threshold_is_noted_until_it_has_been_applied() {
    let mut setup = Setup::new("setup-threshold", &[0]);
    setup.taggers.sync(&setup.settings, &setup.auto);
    setup.settings.set_threshold(&BUILT_IN[0], 80);
    setup.settings.set_unapplied(&BUILT_IN[0], true);
    setup.auto.library_changed();
    assert!(setup.until("applied", |setup| !setup.settings.unapplied(&BUILT_IN[0])));
    assert_eq!(setup.told(), (Some("wd-canary"), 80));
}

#[test]
fn a_deleted_tagger_is_gone_from_the_list_at_once() {
    let mut setup = Setup::new("setup-delete", &[0, 3]);
    setup.taggers.sync(&setup.settings, &setup.auto);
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
