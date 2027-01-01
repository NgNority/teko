//! Going back and forward through the searches and pictures visited.

use eframe::egui;

use super::{BooruManager, Folder, open_viewer};
use crate::places::{self, Place};
use crate::viewer::Viewer;

/// A place gone to, which waits for its search to be answered.
pub(super) struct Arriving {
    place: Place,
    /// The grid has to be put back where it was for this search.
    new_search: bool,
}

impl BooruManager {
    /// Takes note of where we are, and goes back or forward if the keys ask.
    /// With `covered`, a window over this one has the keys.
    pub(super) fn navigate(&mut self, ctx: &egui::Context, covered: bool) {
        let ways = if covered {
            Vec::new()
        } else {
            places::keys(ctx)
        };
        // On the way somewhere, what is on screen is not a place of its own.
        if self.arriving.is_none() {
            self.visit(ctx, !ways.is_empty());
        }
        let mut moved = false;
        for way in ways {
            moved |= self.places.go(way);
        }
        if moved {
            self.head_for(ctx);
        }
        self.arrive(ctx);
    }

    /// Notes what is on screen. A search still being typed is not a place yet,
    /// unless `leaving` it.
    fn visit(&mut self, ctx: &egui::Context, leaving: bool) {
        let Some(search) = &self.search else {
            return;
        };
        if !matches!(self.folder, Folder::Listed(..))
            || (!leaving && self.viewer.is_none() && search.typing(ctx))
        {
            return;
        }
        let picture = self.viewer.as_ref().map(Viewer::file);
        self.places
            .visit(search.text().trim(), picture, self.grid.offset());
    }

    /// Searches for what the current place had.
    fn head_for(&mut self, ctx: &egui::Context) {
        let Some(search) = &mut self.search else {
            return;
        };
        let place = self.places.current().clone();
        let mut new_search = self.arriving.take().is_some_and(|was| was.new_search);
        if search.text().trim() != place.search {
            // A picture on screen is of the search being left.
            if self.viewer.take().is_some() {
                self.grid.restore(None);
            }
            search.run_past(ctx, place.search.clone());
            new_search = true;
        }
        self.arriving = Some(Arriving { place, new_search });
    }

    /// Shows the rest of the place gone to, once its search has been answered.
    fn arrive(&mut self, ctx: &egui::Context) {
        let (Some(search), Some(arriving)) = (&self.search, &self.arriving) else {
            return;
        };
        // Something else has been searched for since.
        if search.text().trim() != arriving.place.search {
            self.arriving = None;
            return;
        }
        if search.waiting() {
            return;
        }
        let Some(Arriving { place, new_search }) = self.arriving.take() else {
            return;
        };
        if new_search {
            self.grid.put_back(place.scroll);
        }
        ctx.request_repaint();
        let Some(path) = place.picture else {
            self.close_viewer(ctx);
            return;
        };
        let Folder::Listed(all, _) = &self.folder else {
            return;
        };
        let files = self.found.as_ref().map_or(all, |found| &found.files);
        let path = path.as_os_str();
        let Some(index) = files.iter().position(|file| file.as_os_str() == path) else {
            // Deleted, or no longer matching.
            self.places.forget_picture();
            self.close_viewer(ctx);
            return;
        };
        self.selection.only(index);
        match &mut self.viewer {
            Some(viewer) => viewer.go(index),
            None => self.viewer = Some(open_viewer(files.clone(), index, self.settings.muted, ctx)),
        }
    }
}
