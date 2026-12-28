//! What the scroll test runs beside itself when it is given a tagger: the
//! folder is added to a library of the test's own, and tagged in the
//! background as the app does it, with search kept up to date. None of it is
//! drawn.

use std::fs;
use std::path::{Path, PathBuf};

use eframe::egui;

use crate::auto_tagging::AutoTagging;
use crate::folders::Folders;
use crate::search_bar::SearchBar;

pub struct Load {
    folders: Folders,
    search: SearchBar,
    tagging: AutoTagging,
    /// The test's own library, removed when it is over.
    library: PathBuf,
    recorded: Option<(usize, bool)>,
    finished: bool,
    /// Pictures tagged before the test began.
    before: Option<usize>,
}

impl Load {
    /// Tags `folder` with the tagger in `tagger`, keeping a library beside
    /// `output`.
    pub fn start(folder: &Path, tagger: PathBuf, output: &Path, ctx: &egui::Context) -> Self {
        let library = output.with_extension("library.db");
        remove(&library);
        let search = SearchBar::new(library.clone(), None, ctx);
        let folders = Folders::start(
            library.clone(),
            vec![folder.to_owned()],
            search.changes(),
            ctx,
        );
        let tagging = AutoTagging::start(library.clone(), search.changes(), ctx);
        tagging.use_tagger(Some(tagger), crate::settings::NORMAL, false);
        Self {
            folders,
            search,
            tagging,
            library,
            recorded: None,
            finished: false,
            before: None,
        }
    }

    /// Call once a frame. Returns whether pictures are being tagged and
    /// nothing else is going on, so that the test can begin.
    pub fn ready(&mut self, ctx: &egui::Context) -> bool {
        let changed = self.folders.update(ctx);
        if let Some((_, listing)) = &changed {
            self.search.listing(listing.clone());
        }
        let recorded = self.folders.recorded_so_far();
        if changed.is_some() || recorded != self.recorded {
            self.recorded = recorded;
            self.tagging.library_changed();
            if !self.finished && recorded.is_some() {
                self.finished = true;
                self.tagging.finish();
            }
        }
        self.search.update();
        self.tagging.update();
        let done = self.tagging.progress().map_or(0, |progress| progress.done);
        let idle = recorded.is_some_and(|(_, idle)| idle);
        if idle && done > 0 {
            self.before.get_or_insert(done);
        }
        self.before.is_some()
    }

    /// What the summary says of it.
    pub fn summary(&self) -> String {
        let mut notices = Vec::new();
        self.tagging.messages(&mut notices);
        let during = match (self.tagging.progress(), self.before) {
            (Some(progress), Some(before)) => format!(
                "tagged meanwhile:     {} pictures ({} of {} done)\n",
                progress.done.saturating_sub(before),
                progress.done,
                progress.total
            ),
            _ => "tagged meanwhile:     nothing was being tagged\n".to_owned(),
        };
        notices
            .iter()
            .fold(during, |text, notice| format!("{text}{notice:?}\n"))
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        remove(&self.library);
    }
}

fn remove(library: &Path) {
    for ending in ["", "-wal", "-shm"] {
        let mut name = library.to_owned().into_os_string();
        name.push(ending);
        let _ = fs::remove_file(name);
    }
}
