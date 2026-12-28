//! The taggers as the settings offer them: which are downloaded or on their
//! way, deleting them, and telling the background tagging which one to use.

use std::path::{Path, PathBuf};

use crate::auto_tagging::AutoTagging;
use crate::messages::{Message, Of};
use crate::settings::Settings;
use crate::taggers::{BUILT_IN, Download, Downloaded, State, Store, Tagger};

pub struct TaggerSetup {
    /// `None` if the system has no folder for data.
    store: Option<Store>,
    /// What is downloaded, but for what is being deleted.
    downloaded: Vec<Downloaded>,
    downloads: Vec<Download>,
    /// What could not be downloaded or deleted, and why, until dismissed.
    failures: Vec<(&'static Tagger, String)>,
    deleting: Vec<&'static Tagger>,
    /// The folder and the threshold that the background tagging was last told.
    told: Option<(Option<PathBuf>, u8)>,
    /// Whether there is a graphics card to run a tagger on. `None` until the
    /// window has said.
    graphics: Option<bool>,
}

impl TaggerSetup {
    pub fn new(store: Option<Store>) -> Self {
        let mut setup = Self {
            store,
            downloaded: Vec::new(),
            downloads: Vec::new(),
            failures: Vec::new(),
            deleting: Vec::new(),
            told: None,
            graphics: None,
        };
        setup.refresh();
        setup
    }

    /// Looks again at what is downloaded.
    pub fn refresh(&mut self) {
        self.downloaded = self
            .store
            .as_ref()
            .map(Store::downloaded)
            .unwrap_or_default();
        let deleting = &self.deleting;
        self.downloaded
            .retain(|each| !deleting.contains(&each.tagger));
    }

    pub fn graphics_known(&self) -> bool {
        self.graphics.is_some()
    }

    pub fn set_graphics(&mut self, graphics: bool) {
        self.graphics = Some(graphics);
    }

    /// Whether there is a graphics card, as far as is known.
    pub fn graphics(&self) -> bool {
        self.graphics.unwrap_or(true)
    }

    pub fn downloaded(&self) -> &[Downloaded] {
        &self.downloaded
    }

    /// The folder of `tagger`, if it can be used.
    fn folder(&self, tagger: &Tagger) -> Option<&Path> {
        let found = self.downloaded.iter().find(|each| each.tagger == tagger);
        found.map(|each| each.folder.as_path())
    }

    /// Whether the tagger chosen in `settings` can be used.
    pub fn ready(&mut self, settings: &Settings) -> bool {
        // Another window of the app may have downloaded it since.
        if self.folder(settings.tagger()).is_none() {
            self.refresh();
        }
        self.folder(settings.tagger()).is_some()
    }

    /// Those on their way, with how far each has got in percent.
    pub fn downloading(&self) -> Vec<(&'static Tagger, u8)> {
        let each = self.downloads.iter();
        each.map(|download| (download.tagger, download.progress().percent()))
            .collect()
    }

    pub fn deleting(&self) -> &[&'static Tagger] {
        &self.deleting
    }

    pub fn failures(&self) -> &[(&'static Tagger, String)] {
        &self.failures
    }

    /// Tells the background tagging to use the chosen tagger at its threshold,
    /// if that is not what it was last told.
    pub fn sync(&mut self, settings: &Settings, auto: &AutoTagging) {
        let tagger = settings.tagger();
        let folder = self.folder(tagger);
        let threshold = settings.threshold(tagger);
        match &self.told {
            Some((told, at)) if told.as_deref() == folder => {
                if *at == threshold {
                    return;
                }
                if folder.is_some() {
                    auto.set_threshold(threshold);
                }
            }
            _ => auto.use_tagger(
                folder.map(Path::to_owned),
                threshold,
                settings.unapplied(tagger),
            ),
        }
        self.told = Some((folder.map(Path::to_owned), threshold));
    }

    /// Starts downloading `tagger`. `notify` is called from another thread when
    /// there is something new to show.
    pub fn download(&mut self, tagger: &'static Tagger, notify: impl Fn() + Send + Sync + 'static) {
        let Some(store) = &self.store else {
            return;
        };
        let busy = self.downloads.iter().any(|each| each.tagger == tagger);
        if busy || self.deleting.contains(&tagger) || self.folder(tagger).is_some() {
            return;
        }
        self.failures.retain(|(failed, _)| *failed != tagger);
        self.downloads
            .push(Download::start(store, tagger, self.graphics(), notify));
    }

    /// Stops a download and removes what has arrived of it.
    pub fn cancel(&mut self, tagger: &Tagger) {
        self.downloads.retain(|download| {
            let this = download.tagger == tagger;
            if this {
                download.cancel();
            }
            !this
        });
    }

    pub fn delete(&mut self, tagger: &'static Tagger, auto: &AutoTagging) {
        let Some(store) = &self.store else {
            return;
        };
        if self.deleting.contains(&tagger) {
            return;
        }
        self.failures.retain(|(failed, _)| *failed != tagger);
        auto.delete(store.clone(), tagger);
        self.deleting.push(tagger);
        self.refresh();
    }

    /// Call once a frame. Takes in what has been downloaded, deleted and
    /// applied, and keeps the background tagging in step with the settings.
    /// Returns whether the settings changed and are to be saved.
    pub fn update(&mut self, settings: &mut Settings, auto: &mut AutoTagging) -> bool {
        let mut look = false;
        let failures = &mut self.failures;
        self.downloads.retain(|download| {
            let state = download.progress().state;
            look |= state == State::Done;
            if let State::Failed(failure) = &state {
                failures.push((download.tagger, failure.to_string()));
            }
            !state.over()
        });
        for (tagger, failed) in auto.take_deleted() {
            self.deleting.retain(|&each| each != tagger);
            if let Some(why) = failed {
                self.failures.push((tagger, why));
            }
            look = true;
        }
        if look {
            self.refresh();
        }

        let mut changed = false;
        for (folder, threshold) in auto.take_applied() {
            let tagger = BUILT_IN
                .iter()
                .find(|tagger| folder.file_name().is_some_and(|name| name == tagger.id));
            // Not if the slider has moved on since.
            if let Some(tagger) = tagger
                && settings.unapplied(tagger)
                && settings.threshold(tagger) == threshold
            {
                settings.set_unapplied(tagger, false);
                changed = true;
            }
        }
        self.sync(settings, auto);
        changed
    }

    /// What could not be done, for the card, until it is dismissed.
    pub fn messages(&self, messages: &mut Vec<Message>) {
        let failures = self.failures.iter().enumerate();
        messages.extend(failures.map(|(place, (tagger, why))| Message::Notice {
            text: format!("{}: {why}", tagger.name),
            problem: true,
            of: Of::Taggers,
            place,
        }));
    }

    pub fn dismiss(&mut self, failure: usize) {
        if failure < self.failures.len() {
            self.failures.remove(failure);
        }
    }
}

#[cfg(test)]
mod tests;
