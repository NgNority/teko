//! The taggers as the settings offer them: which are downloaded or on their
//! way, deleting them, those of the user's own, and telling the background
//! tagging which one to use.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::thread;

use crate::auto_tagging::AutoTagging;
use crate::autotag::{graphics_card, graphics_if_known};
use crate::messages::{Message, Of};
use crate::own_taggers::{Own, OwnStore};
use crate::settings::{NORMAL, Settings, TagWith, anime_for};
use crate::taggers::{BUILT_IN, Download, Downloaded, Kind, State, Store, Tagger};

pub struct TaggerSetup {
    /// `None` if the system has no folder for data.
    store: Option<Store>,
    /// What is downloaded, but for what is being deleted.
    downloaded: Vec<Downloaded>,
    downloads: Vec<Download>,
    /// Cancelled ones that may still be removing what had arrived.
    cancelled: Vec<Download>,
    /// Downloads that did not finish and are not going on, with the room each
    /// takes.
    unfinished: Vec<(&'static Tagger, u64)>,
    /// The user's own taggers.
    own: Vec<Own>,
    /// Why the one of those that is chosen cannot be used, and what of that
    /// has been dismissed.
    own_problem: Option<String>,
    dismissed: Option<String>,
    /// What could not be downloaded or deleted, and why, until dismissed.
    failures: Vec<(&'static Tagger, String)>,
    deleting: Vec<&'static Tagger>,
    /// The folder and the threshold that the background tagging was last told.
    told: Option<(Option<PathBuf>, u8)>,
    /// Stands in for what the computer's graphics card was found to be.
    #[cfg(test)]
    strong: Option<bool>,
}

impl TaggerSetup {
    pub fn new(store: Option<Store>) -> Self {
        let mut setup = Self {
            store,
            downloaded: Vec::new(),
            downloads: Vec::new(),
            cancelled: Vec::new(),
            unfinished: Vec::new(),
            own: Vec::new(),
            own_problem: None,
            dismissed: None,
            failures: Vec::new(),
            deleting: Vec::new(),
            told: None,
            #[cfg(test)]
            strong: None,
        };
        if let Some(own) = setup.own_store() {
            own.clear_drafts();
        }
        setup.refresh();
        // Looked for now, apart from the window, so that the answer is there
        // when it is wanted.
        thread::spawn(graphics_card);
        setup
    }

    /// Where the user's own taggers are kept.
    pub fn own_store(&self) -> Option<OwnStore> {
        self.store
            .as_ref()
            .map(|store| OwnStore::new(store.folder()))
    }

    /// Looks again at what is downloaded, and at the user's own.
    pub fn refresh(&mut self) {
        self.own = self
            .own_store()
            .map(|store| store.list())
            .unwrap_or_default();
        self.downloaded = self
            .store
            .as_ref()
            .map(Store::downloaded)
            .unwrap_or_default();
        let deleting = &self.deleting;
        self.downloaded
            .retain(|each| !deleting.contains(&each.tagger));
        let on_their_way = || self.downloads.iter().chain(&self.cancelled);
        self.unfinished = BUILT_IN
            .iter()
            .filter(|tagger| !deleting.contains(tagger))
            .filter(|&tagger| on_their_way().all(|download| download.tagger != tagger))
            .filter_map(|tagger| {
                let bytes = self.store.as_ref()?.unfinished(tagger);
                (bytes > 0).then_some((tagger, bytes))
            })
            .collect();
    }

    pub fn downloaded(&self) -> &[Downloaded] {
        &self.downloaded
    }

    pub fn own(&self) -> &[Own] {
        &self.own
    }

    /// The folder of the tagger `id`, if it can be used.
    fn folder(&self, id: &str) -> Option<&Path> {
        let found = self.downloaded.iter().find(|each| each.tagger.id == id);
        if let Some(found) = found {
            return Some(&found.folder);
        }
        let own = self.own.iter().find(|own| own.id == id);
        own.filter(|own| own.problem.is_none())
            .map(|own| own.folder.as_path())
    }

    /// Adds the user's own tagger that `described` says how to use, and
    /// chooses it.
    pub fn add_own(
        &mut self,
        described: BTreeMap<String, String>,
        settings: &mut Settings,
    ) -> Result<(), String> {
        let store = self.own_store().ok_or("There is no folder for data.")?;
        let added = store.save(described)?;
        settings.choose_own(&added.id);
        self.refresh();
        // Read again, even if one in the same folder was in use.
        self.told = None;
        Ok(())
    }

    /// Takes the user's own tagger `id` out of the list. Their files and the
    /// tags it gave stay.
    pub fn remove_own(&mut self, id: &str, settings: &mut Settings, auto: &AutoTagging) {
        let Some(store) = self.own_store() else {
            return;
        };
        if let Some(own) = self.own.iter().find(|own| own.id == id) {
            auto.forget(own.folder.clone());
        }
        if let Err(error) = store.remove(id) {
            eprintln!("could not remove a tagger: {error}");
        }
        settings.forget_own(id);
        self.refresh();
    }

    /// Whether the tagger chosen in `settings` can be used.
    pub fn ready(&mut self, settings: &Settings) -> bool {
        let Some(id) = settings.tagger_id() else {
            return false;
        };
        // Another window of the app may have downloaded it since.
        if self.folder(id).is_none() {
            self.refresh();
        }
        self.folder(id).is_some()
    }

    /// Those on their way, with how far each has got in percent.
    pub fn downloading(&self) -> Vec<(&'static Tagger, u8)> {
        let each = self.downloads.iter();
        each.map(|download| (download.tagger, download.progress().percent()))
            .collect()
    }

    /// What to say of those on their way that nothing is arriving for.
    pub fn stalled(&self) -> Vec<(&'static Tagger, String)> {
        let each = self.downloads.iter();
        each.filter_map(|download| Some((download.tagger, download.stalled()?)))
            .collect()
    }

    pub fn unfinished(&self) -> &[(&'static Tagger, u64)] {
        &self.unfinished
    }

    pub fn deleting(&self) -> &[&'static Tagger] {
        &self.deleting
    }

    pub fn failures(&self) -> &[(&'static Tagger, String)] {
        &self.failures
    }

    /// Whether the computer runs the most accurate anime tagger quickly. Not
    /// until it has been looked at.
    fn strong(&self) -> bool {
        #[cfg(test)]
        if let Some(strong) = self.strong {
            return strong;
        }
        graphics_if_known().is_some_and(|graphics| graphics.strong)
    }

    /// The model for anime while the user has not picked one. One that is here
    /// comes first, so that a computer never stops tagging for want of another
    /// download.
    fn anime_default(&self) -> &'static Tagger {
        BUILT_IN
            .iter()
            .filter(|tagger| tagger.kind == Kind::Anime)
            .find(|&tagger| self.downloaded.iter().any(|each| each.tagger == tagger))
            .unwrap_or_else(|| anime_for(self.strong()))
    }

    /// Tells the background tagging to use the chosen tagger at its threshold,
    /// if that is not what it was last told.
    pub fn sync(&mut self, settings: &mut Settings, auto: &AutoTagging) {
        settings.anime_default = self.anime_default();
        let id = settings.tagger_id();
        let folder = id.and_then(|id| self.folder(id));
        let threshold = id.map_or(NORMAL, |id| settings.threshold(id));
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
                id.is_some_and(|id| settings.unapplied(id)),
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
        if busy || self.deleting.contains(&tagger) || self.folder(tagger.id).is_some() {
            return;
        }
        self.failures.retain(|(failed, _)| *failed != tagger);
        self.unfinished.retain(|(each, _)| *each != tagger);
        self.downloads
            .push(Download::start(store, tagger, graphics_card(), notify));
    }

    /// Stops a download and removes what has arrived of it.
    pub fn cancel(&mut self, tagger: &Tagger) {
        let cancelled = self
            .downloads
            .extract_if(.., |download| download.tagger == tagger);
        for download in cancelled {
            download.cancel();
            self.cancelled.push(download);
        }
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
            // One that failed may have left files to be listed.
            look |= state.over();
            if let State::Failed(failure) = &state {
                failures.push((download.tagger, failure.to_string()));
            }
            !state.over()
        });
        self.cancelled.retain(|download| {
            let ended = download.ended();
            look |= ended;
            !ended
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
            // A tagger's folder is named after its id.
            let id = folder.file_name().and_then(|name| name.to_str());
            // Not if the slider has moved on since.
            if let Some(id) = id
                && settings.unapplied(id)
                && settings.threshold(id) == threshold
            {
                settings.set_unapplied(id, false);
                changed = true;
            }
        }
        self.own_problem = self
            .own
            .iter()
            .filter(|_| settings.tag_with == TagWith::Own)
            .find(|own| Some(own.id.as_str()) == settings.own_tagger.as_deref())
            .and_then(|own| {
                let why = own.problem.as_ref()?;
                Some(format!("{} cannot be used: {why}", own.name))
            });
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
        if self.own_problem != self.dismissed
            && let Some(text) = &self.own_problem
        {
            messages.push(Message::Notice {
                text: text.clone(),
                problem: true,
                of: Of::Taggers,
                place: self.failures.len(),
            });
        }
    }

    pub fn dismiss(&mut self, notice: usize) {
        if notice < self.failures.len() {
            self.failures.remove(notice);
        } else {
            self.dismissed.clone_from(&self.own_problem);
        }
    }
}

#[cfg(test)]
mod tests;
