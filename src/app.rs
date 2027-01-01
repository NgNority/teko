//! The window contents: a bar at the top and one at the bottom, and between
//! them the grid or one file shown large.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::auto_tagging::AutoTagging;
use crate::autotag::graphics_card_if_known;
use crate::bars::{self, End, Job, Pressed, Size, Top};
use crate::bench::{Bench, Load, Setup, Step};
use crate::cache::Cache;
use crate::copy::Copier;
use crate::folders::Folders;
use crate::grid::{CELL_SIZES, Grid};
use crate::history::History;
use crate::indexer::Listing;
use crate::library::{Library, PictureId};
use crate::memory;
use crate::messages::{Answer, Messages, Of};
use crate::number::grouped;
use crate::own_taggers::{self, Adding};
use crate::panels::Panels;
use crate::picture_menu::{Around, Chosen, PictureMenu};
use crate::places::Places;
use crate::preview::is_gif;
use crate::readout::Readout;
use crate::reveal::Reveal;
use crate::scan::Scan;
use crate::search_bar::{Change, SearchBar};
use crate::searcher::Results;
use crate::selection::Selection;
use crate::settings::Settings;
use crate::settings_window::{Asked, LibraryView, SettingsWindow, TaggingView};
use crate::sidebar::{Manage, Sidebar};
use crate::stats::{Clock, Timing};
use crate::tag_files::TagFiles;
use crate::tagger_setup::TaggerSetup;
use crate::taggers::Store;
use crate::tagging::{ForSearch, Panel, Targets};
use crate::thumbnails::{Picture, Thumbnails};
use crate::viewer::{self, Viewer};

mod navigate;

/// How soon the window shows how far a download has got.
const DOWNLOAD_NEWS: Duration = Duration::from_millis(100);
/// A sleep shorter than this is no longer than a frame of the screen.
const SHORT_SLEEP: Duration = Duration::from_millis(20);

/// The files in the grid: those of the library, or of the one folder the
/// benchmark was given.
enum Folder {
    /// The library has not been read yet.
    Opening,
    Scanning(Scan),
    Listed(Arc<[PathBuf]>, Box<Thumbnails>),
    Failed(String),
}

pub struct BooruManager {
    /// The benchmark's folder.
    path: Option<PathBuf>,
    folder: Folder,
    /// The library's folders. `None` in a benchmark.
    folders: Option<Folders>,
    /// Tags in text files. `None` in a benchmark.
    tag_files: Option<TagFiles>,
    /// The tags of what is selected. `None` in a benchmark.
    tagging: Option<Panel>,
    /// Tagging in the background. `None` in a benchmark.
    auto: Option<AutoTagging>,
    /// The taggers that are downloaded and on their way. `None` in a benchmark.
    taggers: Option<TaggerSetup>,
    /// Adding a tagger of the user's own.
    adding: Adding,
    /// What the benchmark tags meanwhile, if it was given a tagger.
    load: Option<Load>,
    /// How far the library had got when the background tagging was last told.
    told: Option<(usize, bool)>,
    /// `None` in a benchmark.
    search: Option<SearchBar>,
    /// Past searches and the common tags. `None` in a benchmark.
    sidebar: Option<Sidebar>,
    /// How wide the sidebar and the tags panel are.
    panels: Panels,
    /// What a search found, shown in place of all the files. The grid, the
    /// selection and the viewer count places among these.
    found: Option<Results>,
    grid: Grid,
    selection: Selection,
    /// The menu on a right-clicked picture.
    menu: PictureMenu,
    /// Shows files in the system's file manager.
    reveal: Reveal,
    /// Copies files to the clipboard.
    copier: Copier,
    /// The card with what the app has to say.
    messages: Messages,
    /// The file shown large, in place of the grid.
    viewer: Option<Viewer>,
    /// The searches and pictures visited, to go back and forward through.
    places: Places,
    /// One gone to that is not on screen yet.
    arriving: Option<navigate::Arriving>,
    clock: Clock,
    readout: Readout,
    bench: Option<Bench>,
    settings: Settings,
    settings_window: SettingsWindow,
    /// Where the settings are kept. `None` if the system has no such folder.
    settings_file: Option<PathBuf>,
    /// GIFs moving in the last frame.
    moving: usize,
    /// How long the last frame asked to sleep until the next GIF frame.
    sleep: Option<Duration>,
    /// Whether the GIFs that should move on screen did in the last frame.
    settled: bool,
}

impl BooruManager {
    /// `paths` are folders to add to the library. With `bench` set, the app
    /// instead runs the scroll test on the first of them and then closes,
    /// without opening the library. `cell` is the size of the cells to start
    /// with, and `tagger` a tagger's folder to tag with during the test.
    pub fn new(
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
        bench: Option<PathBuf>,
        cell: Option<f32>,
        tagger: Option<PathBuf>,
    ) -> Self {
        let mut grid = Grid::default();
        if let Some(cell) = cell {
            grid.cell = cell;
        }
        let (mut path, mut folders, mut search) = (None, None, None);
        let (mut sidebar, mut tagging, mut tag_files) = (None, None, None);
        let (mut auto, mut taggers, mut load) = (None, None, None);
        let settings_file = Settings::default_file();
        let mut settings = settings_file
            .as_deref()
            .map(Settings::load)
            .unwrap_or_default();
        let folder = if let Some(output) = &bench {
            path = paths.into_iter().next();
            if let (Some(folder), Some(tagger)) = (&path, tagger) {
                load = Some(Load::start(folder, tagger, output, ctx));
            }
            let ctx = ctx.clone();
            Folder::Scanning(Scan::start(path.clone().unwrap_or_default(), move || {
                ctx.request_repaint()
            }))
        } else if let Some(file) = Library::default_file() {
            tag_files = Some(TagFiles::new(file.clone()));
            tagging = Some(Panel::start(file.clone(), ctx));
            sidebar = Some(Sidebar::default());
            let bar = SearchBar::new(file.clone(), History::default_file(), ctx);
            folders = Some(Folders::start(file.clone(), paths, bar.changes(), ctx));
            let tagger_in_the_background = AutoTagging::start(file, bar.changes(), ctx);
            let mut setup = TaggerSetup::new(Store::default_folder().map(Store::new));
            tagger_in_the_background.pause(settings.tagging_paused);
            setup.sync(&mut settings, &tagger_in_the_background);
            taggers = Some(setup);
            auto = Some(tagger_in_the_background);
            search = Some(bar);
            Folder::Opening
        } else {
            Folder::Failed("the system has no folder for data".to_owned())
        };
        Self {
            auto,
            taggers,
            adding: Adding::new(own_taggers::in_a_process()),
            load,
            told: None,
            settings,
            settings_window: SettingsWindow::default(),
            settings_file,
            path,
            folder,
            folders,
            tag_files,
            tagging,
            search,
            sidebar,
            panels: Panels::default(),
            found: None,
            grid,
            selection: Selection::default(),
            menu: PictureMenu::default(),
            reveal: Reveal::default(),
            copier: Copier::default(),
            messages: Messages::default(),
            viewer: None,
            places: Places::default(),
            arriving: None,
            moving: 0,
            sleep: None,
            settled: false,
            clock: Clock::default(),
            readout: Readout::default(),
            bench: bench.map(Bench::new),
        }
    }

    /// Puts the library's files in the grid. What is selected, open or loaded
    /// stays with its file.
    fn show_listing(
        &mut self,
        ctx: &egui::Context,
        before: Option<Arc<Listing>>,
        after: Arc<Listing>,
    ) {
        let files = Arc::clone(&after.files);
        // Told of the files too, in `tell_tagging`.
        self.told = None;
        if let Some(search) = &mut self.search {
            search.listing(Arc::clone(&after));
        }
        let Folder::Listed(all, thumbnails) = &mut self.folder else {
            let thumbnails = Thumbnails::start(
                Arc::clone(&files),
                Cache::default_folder(),
                self.settings.preview_fps,
                ctx.clone(),
            );
            self.folder = Folder::Listed(files, Box::new(thumbnails));
            return;
        };
        let before = before.unwrap_or_default();
        let moved = after.places_of(&before);
        // Not one whose contents changed.
        let kept = |old: usize| moved(old).filter(|&new| before.marks[old] == after.marks[new]);
        thumbnails.relist(
            Arc::clone(&files),
            Cache::default_folder(),
            kept,
            ctx.clone(),
        );
        *all = Arc::clone(&files);
        // What a search found stays, as far as it is still there, until the
        // search has been run on these files.
        let found = self.found.take();
        self.found = found.as_ref().map(|found| found.moved(&files, &moved));
        self.rearrange(ctx, found, before.files.len(), &moved, |old| {
            kept(old).is_some()
        });
    }

    /// Shows what a search found, or all the files again.
    fn show_search(&mut self, ctx: &egui::Context, change: Change) {
        let Folder::Listed(files, _) = &self.folder else {
            return;
        };
        let all = files.len();
        let (found, new) = match change {
            Change::All if self.found.is_none() => return,
            Change::All => (None, true),
            Change::Found { results, new } => (Some(results), new),
        };
        let before = std::mem::replace(&mut self.found, found);
        let shown = before.as_ref().map_or(all, |found| found.files.len());
        self.rearrange(ctx, before, shown, Some, |_| true);
        if new {
            // A new search is read from the start. Without one, the selected
            // picture is found again among all of them.
            self.grid.scroll_to_top();
            if self.found.is_none() {
                self.grid.restore(self.selection.cursor());
            }
        }
    }

    /// Keeps the selection, the scroll position and the open file with their
    /// files, now that the grid shows others, or the same in another order.
    /// `before` is what a search had found and `shown` how many files were in
    /// the grid. `moved` says where a file is now in the list of all of them,
    /// and `kept` whether its contents are the same.
    fn rearrange(
        &mut self,
        ctx: &egui::Context,
        before: Option<Results>,
        shown: usize,
        moved: impl Fn(usize) -> Option<usize>,
        kept: impl Fn(usize) -> bool,
    ) {
        let Folder::Listed(all, _) = &self.folder else {
            return;
        };
        let file_at = |place: usize| match &before {
            Some(found) => found.order.get(place).map(|&file| file as usize),
            None => Some(place),
        };
        let places = self.found.as_ref().map(|found| found.places(all.len()));
        let place_of = |file: usize| match &places {
            Some(places) => places.get(file).copied().flatten(),
            None => Some(file),
        };
        let moved = |old: usize| place_of(moved(file_at(old)?)?);
        self.selection.remap(moved);
        self.grid.relist(shown, moved);
        if let Some(viewer) = &mut self.viewer {
            let files = self.found.as_ref().map_or(all, |found| &found.files);
            let kept = |old: usize| moved(old).filter(|_| file_at(old).is_some_and(&kept));
            if !viewer.relist(Arc::clone(files), moved, kept, ctx) {
                self.viewer = None;
                self.grid.restore(None);
            }
        }
    }

    /// Puts a changed setting to use, and keeps it.
    fn apply_settings(&mut self) {
        if let Folder::Listed(_, thumbnails) = &mut self.folder {
            thumbnails.set_preview_fps(self.settings.preview_fps);
        }
        if let (Some(taggers), Some(auto)) = (&mut self.taggers, &self.auto) {
            taggers.sync(&mut self.settings, auto);
        }
        self.save_settings();
    }

    fn save_settings(&self) {
        if let Some(file) = &self.settings_file
            && let Err(error) = self.settings.save(file)
        {
            eprintln!("could not save {}: {error}", file.display());
        }
    }

    /// Keeps the background tagging in step with the library and the taggers,
    /// and takes in what it has written.
    fn tell_tagging(&mut self) {
        let (Some(auto), Some(folders)) = (&mut self.auto, &self.folders) else {
            return;
        };
        let recorded = folders.recorded_so_far();
        if recorded.is_some() && recorded != self.told {
            self.told = recorded;
            auto.library_changed();
        }
        if auto.update()
            && let Some(panel) = &mut self.tagging
        {
            panel.refresh();
        }
        if let Some(taggers) = &mut self.taggers
            && taggers.update(&mut self.settings, auto)
        {
            self.save_settings();
        }
    }

    /// Does what the button beside the tagging's progress says.
    fn pause_or_resume_tagging(&mut self) {
        let Some(auto) = &self.auto else {
            return;
        };
        let progress = auto.progress().unwrap_or_default();
        if progress.failed {
            auto.resume();
        }
        // "Resume" also ends a pause.
        self.settings.tagging_paused = progress.pauses(self.settings.tagging_paused);
        auto.pause(self.settings.tagging_paused);
        self.apply_settings();
    }

    /// "Stop": gives up the run, and ends the pause, so that new pictures are
    /// tagged by themselves again.
    fn stop_tagging(&mut self) {
        if let Some(auto) = &mut self.auto {
            auto.stop();
        }
        self.settings.tagging_paused = false;
        self.apply_settings();
    }

    /// "Finish tagging" or "Retag all pictures", which also end a pause.
    fn start_run(&mut self, retag: bool) {
        self.settings.tagging_paused = false;
        self.apply_settings();
        if let Some(auto) = &self.auto {
            auto.pause(false);
            if retag {
                auto.retag_all();
            } else {
                auto.finish();
            }
        }
    }

    /// Draws the settings window, and does what is asked for in it. Returns
    /// whether a changed setting is to be put to use.
    fn settings_window(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        may_open: bool,
    ) -> bool {
        let folders = self.folders.as_ref();
        let tag_files = self.tag_files.as_ref();
        let library = LibraryView {
            folders: folders.map(Folders::list).unwrap_or_default(),
            failed: folders.and_then(Folders::failed),
            activity: folders.and_then(Folders::activity),
            notices: folders.map(Folders::unread_notices).unwrap_or_default(),
            can_choose: folders.is_some_and(Folders::can_choose),
            can_transfer: folders.is_some_and(Folders::can_transfer),
            can_read_text: tag_files.is_some_and(TagFiles::can_import),
            can_write_text: tag_files.is_some_and(TagFiles::free),
            tag_switch: self.auto.is_some() && cfg!(onnxruntime),
            folders_off: self
                .auto
                .as_ref()
                .map(AutoTagging::folders_off)
                .unwrap_or_default(),
        };
        let tagging = match (&self.taggers, &self.auto) {
            (Some(taggers), Some(auto)) => TaggingView {
                available: cfg!(onnxruntime),
                slow: graphics_card_if_known() == Some(false) || auto.on_processor(),
                downloaded: taggers.downloaded(),
                downloading: taggers.downloading(),
                stalled: taggers.stalled(),
                unfinished: taggers.unfinished(),
                deleting: taggers.deleting(),
                own: taggers.own(),
                choosing: self.adding.choosing(),
                refused: self.adding.refused(),
                failures: taggers.failures(),
                notices: auto.notices(),
                untagged: auto.untagged(),
                run: auto.progress(),
                applying: auto.applying(),
            },
            _ => TaggingView::default(),
        };
        let was_open = self.settings_window.is_open();
        let shown =
            self.settings_window
                .show(ctx, &mut self.settings, &library, &tagging, may_open);
        // Another window of the app may have downloaded or deleted since.
        if !was_open
            && self.settings_window.is_open()
            && let Some(taggers) = &mut self.taggers
        {
            taggers.refresh();
            self.adding.forget_refused();
        }
        match shown.asked {
            Some(Asked::ChooseTagger) => {
                self.adding.choose(self.picture_to_try(), frame, ctx);
            }
            Some(asked) if !self.asked_of_tagging(ctx, asked) => {
                self.asked_of_library(ctx, frame, asked);
            }
            _ => {}
        }
        shown.changed
    }

    /// Does what was asked for in the settings window, if it is about tagging.
    fn asked_of_tagging(&mut self, ctx: &egui::Context, asked: Asked) -> bool {
        match asked {
            Asked::FinishTagging => self.start_run(false),
            Asked::RetagAll => self.start_run(true),
            Asked::PauseTagging => self.pause_or_resume_tagging(),
            Asked::StopTagging => self.stop_tagging(),
            _ => {
                let (Some(taggers), Some(auto)) = (&mut self.taggers, &mut self.auto) else {
                    return false;
                };
                match asked {
                    Asked::Download(tagger) => {
                        let ctx = ctx.clone();
                        taggers.download(tagger, move || ctx.request_repaint_after(DOWNLOAD_NEWS));
                    }
                    Asked::CancelDownload(tagger) => taggers.cancel(tagger),
                    Asked::DeleteTagger(tagger) => taggers.delete(tagger, auto),
                    Asked::RemoveTagger(at) => {
                        if let Some(id) = taggers.own().get(at).map(|own| own.id.clone()) {
                            taggers.remove_own(&id, &mut self.settings, auto);
                            self.apply_settings();
                        }
                    }
                    Asked::DismissTagging(notice) => auto.dismiss(notice),
                    Asked::TagFolder(folder, on) => auto.set_folder(folder, on),
                    _ => return false,
                }
            }
        }
        ctx.request_repaint();
        true
    }

    /// Does what was asked for in the settings window.
    fn asked_of_library(&mut self, ctx: &egui::Context, frame: &eframe::Frame, asked: Asked) {
        let (Some(folders), Some(tag_files)) = (&mut self.folders, &mut self.tag_files) else {
            return;
        };
        match asked {
            Asked::AddFolder => folders.add(frame, ctx),
            Asked::CheckForChanges => folders.rescan(),
            Asked::Locate(folder) => folders.locate(folder, frame, ctx),
            Asked::Remove(folder) => folders.remove(folder),
            Asked::WatchFolder(folder, on) => folders.watch(folder, on),
            Asked::Dismiss(notice) => folders.dismiss(notice),
            Asked::ExportLibrary => folders.library_transfer().export(),
            Asked::ImportLibrary => folders.library_transfer().import(ctx),
            Asked::ImportTextFiles => tag_files.import_asked(ctx),
            Asked::ExportTextFiles => tag_files.export_all(frame, ctx),
            // Done in `asked_of_tagging`.
            Asked::TagFolder(..)
            | Asked::Download(_)
            | Asked::CancelDownload(_)
            | Asked::DeleteTagger(_)
            | Asked::ChooseTagger
            | Asked::RemoveTagger(_)
            | Asked::DismissTagging(_)
            | Asked::FinishTagging
            | Asked::PauseTagging
            | Asked::StopTagging
            | Asked::RetagAll => {}
        }
        ctx.request_repaint();
    }

    /// The picture to try a tagger on: the one shown large, else the one
    /// selected, else the first in the grid.
    fn picture_to_try(&self) -> Option<PathBuf> {
        let Folder::Listed(all, _) = &self.folder else {
            return None;
        };
        let files = self.found.as_ref().map_or(all, |found| &found.files);
        let selected = self
            .selection
            .cursor()
            .filter(|&index| self.selection.contains(index))
            .or_else(|| self.selection.chosen().next());
        let viewing = self.viewer.as_ref().map(Viewer::index);
        files.get(viewing.or(selected).unwrap_or(0)).cloned()
    }

    /// Draws the window that adds a tagger of the user's own, while there is
    /// one, and adds what it returns.
    fn add_tagger(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let (Some(taggers), Some(auto)) = (&mut self.taggers, &mut self.auto) else {
            return;
        };
        // The tagger being tried has the graphics card to itself.
        auto.lend(self.adding.is_open());
        let Some(store) = taggers.own_store() else {
            return;
        };
        let Some(described) = self.adding.show(ctx, frame, &store) else {
            return;
        };
        match taggers.add_own(described, &mut self.settings) {
            Ok(()) => self.apply_settings(),
            Err(why) => self.adding.refuse(why),
        }
        ctx.request_repaint();
    }

    /// What the bottom bar says of the pictures.
    fn status(&self) -> String {
        let (files, thumbnails) = match &self.folder {
            Folder::Failed(_) => return String::new(),
            Folder::Opening => return "Opening the library…".to_owned(),
            Folder::Scanning(scan) => return format!("Scanning… {} found", grouped(scan.found())),
            Folder::Listed(files, thumbnails) => (files, thumbnails),
        };
        let (progress, previews) = (thumbnails.progress(), thumbnails.previews());
        let of =
            |ready, total, what| format!("{} of {} {what} ready", grouped(ready), grouped(total));
        let busy = self
            .folders
            .as_ref()
            .and_then(Folders::activity)
            .or_else(|| {
                (progress.ready() < progress.total)
                    .then(|| of(progress.ready(), progress.total, "thumbnails"))
            })
            .or_else(|| {
                (previews.ready() < previews.total)
                    .then(|| of(previews.ready(), previews.total, "GIF previews"))
            })
            .or_else(|| {
                let (done, total) = self.auto.as_ref()?.applying()?;
                let count = format!("{} of {}", grouped(done), grouped(total));
                Some(format!("applying the tag threshold, {count}"))
            });
        bars::status(files.len(), self.selection.len(), busy)
    }

    /// Whether the sidebar and the tags panel are to be drawn.
    fn open_panels(&self) -> [bool; 2] {
        let Folder::Listed(all, _) = &self.folder else {
            return [false; 2];
        };
        let files = self.found.as_ref().map_or(all, |found| &found.files);
        let sidebar = self.sidebar.is_some() && self.settings.sidebar && self.viewer.is_none();
        let tags = self.tagging.is_some() && self.settings.details && !files.is_empty();
        [sidebar, tags]
    }

    /// Past searches and the common tags, beside the grid.
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        if self.open_panels()[0]
            && let (Some(sidebar), Some(search)) = (&mut self.sidebar, &mut self.search)
        {
            let found = self.found.as_ref().map(|found| &*found.tags);
            let recent = self.settings.recent_searches;
            if let Some(manage) = sidebar.show(ui, search, found, recent, &mut self.panels)
                && let Some(panel) = &mut self.tagging
            {
                let tag = match manage {
                    Manage::Tags => None,
                    Manage::Tag(name) => Some(name),
                };
                panel.open_manager(ui.ctx(), tag);
            }
        }
    }

    /// Tells search what tagging has written, and draws the window for
    /// managing tags, which takes every key while it is open.
    fn manage(&mut self, ctx: &egui::Context) {
        let Some(panel) = &mut self.tagging else {
            return;
        };
        let changes = self.search.as_ref().map(SearchBar::changes);
        let written = panel.written();
        let to_tag = panel.found_to_tag();
        if written.as_ref().is_some_and(|written| written.queue)
            && let Some(auto) = &self.auto
        {
            auto.library_changed();
        }
        if let Some(written) = written
            && let Some(changes) = changes
        {
            if written.managed {
                changes.managed(written.pictures);
            } else {
                if written.tags {
                    changes.tags();
                }
                changes.pictures(written.pictures);
            }
        }
        let vocabulary = self
            .search
            .as_ref()
            .map(SearchBar::vocabulary)
            .unwrap_or_default();
        panel.manage(ctx, &vocabulary);
        if !to_tag.is_empty() {
            self.tag_asked(to_tag);
        }
    }

    /// Has the background tagging look at these first.
    fn tag_asked(&mut self, pictures: Vec<PictureId>) {
        let Some(auto) = &self.auto else {
            return;
        };
        // With nothing else waiting, a pause has nothing to hold back. A run
        // that is paused stays so, and these are tagged all the same, until it
        // is paused again.
        let resume = self.settings.tagging_paused && auto.progress().is_none();
        if resume {
            auto.pause(false);
        }
        auto.ask(pictures);
        if resume {
            self.settings.tagging_paused = false;
            self.apply_settings();
        }
    }

    /// The panel with the tags of what is selected or shown large.
    fn details(&mut self, ui: &mut egui::Ui) {
        let open = self.open_panels()[1];
        let Some(panel) = &mut self.tagging else {
            return;
        };
        let Folder::Listed(all, _) = &self.folder else {
            return;
        };
        let files = self.found.as_ref().map_or(all, |found| &found.files);
        if !open {
            panel.hidden();
            return;
        }
        let targets = Targets {
            files,
            viewing: self.viewer.as_ref().map(Viewer::index),
            selection: &self.selection,
        };
        let recorded = self.folders.as_ref().and_then(Folders::recorded);
        let vocabulary = self
            .search
            .as_ref()
            .map(SearchBar::vocabulary)
            .unwrap_or_default();
        let viewer = self.viewer.as_ref();
        let queued = |tag: &str| viewer.and_then(|viewer| viewer.queued(tag));
        let asked = panel.show(
            ui,
            targets,
            &vocabulary,
            recorded,
            &queued,
            &mut self.panels,
        );
        if let Some(for_search) = asked.search {
            let ForSearch {
                tag,
                exclude,
                button,
            } = for_search;
            // With a picture open, it waits for Enter.
            if let Some(viewer) = &mut self.viewer {
                viewer.queue(&tag, exclude, button);
                ui.ctx().request_repaint();
            } else if let Some(search) = &mut self.search {
                search.refine(ui.ctx(), &tag, exclude);
            }
        }
        let Some(index) = asked.go else {
            return;
        };
        match &mut self.viewer {
            Some(viewer) => viewer.go(index),
            None => {
                self.selection.only(index);
                self.grid.restore(Some(index));
            }
        }
        ui.ctx().request_repaint();
    }

    /// The card over the bottom of `space` with what there is to say, and what
    /// was clicked on it.
    fn messages(&mut self, ctx: &egui::Context, space: egui::Rect) {
        let mut messages = Vec::new();
        if let Some(folders) = &self.folders {
            folders.messages(&mut messages);
        }
        if let Some(tag_files) = &self.tag_files {
            tag_files.messages(&mut messages);
        }
        if let Some(auto) = &self.auto {
            auto.messages(&mut messages);
        }
        if let Some(taggers) = &self.taggers {
            taggers.messages(&mut messages);
        }
        let Some(answer) = self.messages.show(ctx, space, &messages) else {
            return;
        };
        match answer {
            Answer::Dismiss(Of::Folders, place) => {
                if let Some(folders) = &mut self.folders {
                    folders.dismiss(place);
                }
            }
            Answer::Dismiss(Of::TagFiles, place) => {
                if let Some(tag_files) = &mut self.tag_files {
                    tag_files.dismiss(place);
                }
            }
            Answer::Dismiss(Of::Tagging, place) => {
                if let Some(auto) = &mut self.auto {
                    auto.dismiss(place);
                }
            }
            Answer::Dismiss(Of::Taggers, place) => {
                if let Some(taggers) = &mut self.taggers {
                    taggers.dismiss(place);
                }
            }
            Answer::Import => {
                if let Some(tag_files) = &mut self.tag_files {
                    tag_files.import_offer(ctx);
                }
            }
            Answer::Decline => {
                if let Some(tag_files) = &mut self.tag_files {
                    tag_files.decline();
                }
            }
        }
        ctx.request_repaint();
    }

    /// The menu on a right-clicked picture, and what was picked in it.
    fn picture_menu(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        right_clicked: Option<(usize, egui::Pos2)>,
    ) {
        let Folder::Listed(all, _) = &self.folder else {
            self.menu.close();
            return;
        };
        let files = Arc::clone(self.found.as_ref().map_or(all, |found| &found.files));
        let around = Around {
            grid: &self.grid,
            files: &files,
            selection: &mut self.selection,
            panel: self.tagging.as_mut(),
            export: self.tag_files.as_ref().is_some_and(TagFiles::free),
        };
        match self.menu.show(ctx, around, right_clicked) {
            Some(Chosen::Open(place)) => {
                self.viewer = Some(open_viewer(files, place, self.settings.muted, ctx));
                ctx.request_repaint();
            }
            Some(Chosen::Copy) => self.copy_selected(&files, ctx),
            Some(Chosen::Reveal(place)) => {
                if let Some(file) = files.get(place) {
                    self.reveal.show(file.clone(), ctx);
                }
            }
            Some(Chosen::Tag) => {
                let ready = cfg!(onnxruntime)
                    && self
                        .taggers
                        .as_mut()
                        .is_some_and(|taggers| taggers.ready(&self.settings));
                if !ready {
                    self.settings_window.open_tagging(ctx);
                    ctx.request_repaint();
                } else if let Some(panel) = &mut self.tagging {
                    panel.ask_to_tag(Targets {
                        files: &files,
                        viewing: None,
                        selection: &self.selection,
                    });
                }
            }
            Some(Chosen::Untag) => {
                if let Some(panel) = &mut self.tagging {
                    panel.remove_automatic(Targets {
                        files: &files,
                        viewing: None,
                        selection: &self.selection,
                    });
                }
            }
            Some(Chosen::Export) => {
                if let Some(tag_files) = &mut self.tag_files {
                    let chosen = self.selection.chosen();
                    let only = chosen
                        .filter_map(|index| files.get(index).cloned())
                        .collect();
                    tag_files.export(only, frame, ctx);
                }
            }
            None => {}
        }
    }

    /// Copies what is selected of the files in the grid, in their order.
    fn copy_selected(&self, files: &[PathBuf], ctx: &egui::Context) {
        let chosen = self.selection.chosen();
        let chosen = chosen.filter_map(|index| files.get(index).cloned());
        self.copier.copy(chosen.collect(), ctx);
    }

    /// Goes back to the grid. If the arrows moved to another file, that one
    /// is selected and scrolled to. Tags that Enter took from the queue are
    /// added to the search, and any others are dropped.
    fn close_viewer(&mut self, ctx: &egui::Context) {
        let Some(mut viewer) = self.viewer.take() else {
            return;
        };
        if let Some(added) = viewer.take_search()
            && let Some(search) = &mut self.search
        {
            search.refine_all(ctx, &added);
        }
        let reveal = viewer.moved().then_some(viewer.index());
        if let Some(index) = reveal {
            self.selection.only(index);
        }
        self.grid.restore(reveal);
        ctx.request_repaint();
    }

    /// Moves the benchmark along by one frame, and closes the window when it
    /// is over.
    fn run_bench(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        now: Instant,
        timing: Option<Timing>,
        textures: u64,
    ) {
        let Some(bench) = &mut self.bench else { return };
        // Draw frames without waiting for input.
        ctx.request_repaint();
        if let Some(load) = &mut self.load
            && !load.ready(ctx)
        {
            return;
        }
        let text = match &self.folder {
            Folder::Scanning(_) => return,
            Folder::Listed(files, thumbnails) if !files.is_empty() => {
                let Some(extent) = self.grid.extent() else {
                    return;
                };
                match bench.step(now, timing, textures, self.settled, files, extent) {
                    Step::ScrollTo(offset) => {
                        self.grid.drive_to(offset);
                        return;
                    }
                    Step::Done => {
                        let window = ctx.content_rect().size();
                        let tagged = self.load.as_ref().map(Load::summary);
                        let summary = bench.summary(&Setup {
                            folder: self.path.clone().unwrap_or_default(),
                            files: files.len(),
                            gifs: files.iter().filter(|path| is_gif(path)).count(),
                            window: [window.x, window.y],
                            scale: ctx.pixels_per_point(),
                            cell: self.grid.cell,
                            graphics: graphics(frame),
                            thumbnails: thumbnails.progress(),
                            previews: thumbnails.previews(),
                            preview_fps: self.settings.preview_fps,
                            moving_gifs: self.settings.moving_gifs,
                            peak_memory: memory::process().map(|memory| memory.peak),
                        });
                        summary + &tagged.unwrap_or_default()
                    }
                }
            }
            Folder::Listed(..) => "The benchmark failed: no images in the folder.\n".to_owned(),
            Folder::Failed(error) => format!("The benchmark failed: {error}\n"),
            Folder::Opening => return,
        };
        println!("{text}");
        if let Err(error) = std::fs::write(&bench.output, text) {
            eprintln!("could not write {}: {error}", bench.output.display());
        }
        self.bench = None;
        self.load = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

/// The file at `index` shown large, as silent as the last one was left.
fn open_viewer(files: Arc<[PathBuf]>, index: usize, muted: bool, ctx: &egui::Context) -> Viewer {
    let mut viewer = Viewer::open(files, index, ctx);
    viewer.set_muted(muted);
    viewer
}

impl eframe::App for BooruManager {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let now = Instant::now();
        let timing = self
            .clock
            .tick(ui.ctx().cumulative_frame_nr(), now, frame.info().cpu_usage);
        if let Some(timing) = timing {
            let waited = self.sleep.is_some_and(|sleep| {
                sleep > SHORT_SLEEP && timing.interval >= 0.9 * 1000.0 * sleep.as_secs_f32()
            });
            self.readout.record(timing, waited);
        }

        if let Folder::Scanning(scan) = &self.folder
            && let Some(result) = scan.poll()
        {
            self.folder = match result {
                Ok(files) => {
                    let files: Arc<[PathBuf]> = files.into();
                    let thumbnails = Thumbnails::start(
                        Arc::clone(&files),
                        Cache::default_folder(),
                        self.settings.preview_fps,
                        ui.ctx().clone(),
                    );
                    Folder::Listed(files, Box::new(thumbnails))
                }
                Err(error) => Folder::Failed(error.to_string()),
            };
        }

        if let Some(folders) = &mut self.folders {
            let changed = folders.update(ui.ctx());
            if let Some(error) = folders.failed() {
                self.folder = Folder::Failed(error.to_owned());
            } else if let Some((before, after)) = changed {
                self.show_listing(ui.ctx(), before, after);
            }
        }
        if let Some(folders) = &mut self.folders {
            for problem in self.reveal.problems().chain(self.copier.problems()) {
                folders.notice(problem);
            }
        }
        if let Some(change) = self.search.as_mut().and_then(SearchBar::update) {
            self.show_search(ui.ctx(), change);
        }
        self.tell_tagging();

        if let Some(tag_files) = &mut self.tag_files {
            let settled = self.folders.as_ref().and_then(Folders::settled);
            let imported = tag_files.update(ui.ctx(), settled);
            if let Some(imported) = imported {
                if let Some(search) = &self.search {
                    search.changes().pictures(imported);
                }
                if let Some(panel) = &mut self.tagging {
                    panel.refresh();
                }
            }
        }

        let textures = texture_bytes(ui.ctx());
        // Asked before the last frame of the benchmark ends it.
        let benchmarking = self.bench.is_some();
        self.run_bench(ui.ctx(), frame, now, timing, textures);

        // A copy, so that the settings can change while it is in use.
        let path = self.path.clone().unwrap_or_default();
        let path = path.display();

        // Words copied from a text box are a later copy than a picture that is
        // not ready yet.
        let copies = |event: &egui::Event| matches!(event, egui::Event::Copy | egui::Event::Cut);
        if ui.ctx().text_edit_focused() && ui.input(|input| input.events.iter().any(copies)) {
            self.copier.cancel();
        }

        // The settings window comes first: while it is open, no keys are anyone
        // else's. It does not open over another window, or in the benchmark,
        // and steps aside while an export or import started from it has its
        // own.
        let exporting = self.folders.as_ref().is_some_and(Folders::covered);
        // As it does while a tagger of the user's own is being added.
        self.adding.update();
        let adding = self.adding.is_open();
        let may_open = !exporting && self.bench.is_none();
        // Applied after the bar, which borrows what this needs.
        let managing = self.tagging.as_ref().is_some_and(Panel::managing);
        let mut chosen =
            !exporting && !adding && self.settings_window(ui.ctx(), frame, may_open && !managing);
        self.add_tagger(ui.ctx(), frame);
        // So does the window for managing tags.
        self.manage(ui.ctx());
        // The keys for tags come first of the rest, and none are anyone else's
        // while a tag is being typed.
        let mut typing = false;
        // Nor are any for what a window is over.
        let managing = self.tagging.as_ref().is_some_and(Panel::managing);
        let covered = exporting || adding || self.settings_window.is_open() || managing;
        // The menu on a picture takes the keys that are not for what it has.
        if covered || self.viewer.is_some() {
            self.menu.close();
        }
        self.menu.keys(ui.ctx());
        // As does the one on the picture shown large.
        if let Some(viewer) = &mut self.viewer {
            if covered {
                viewer.close_menu();
            }
            viewer.menu_keys(ui.ctx());
        }
        // Before the grid and the picture, whose arrow keys these include.
        self.navigate(ui.ctx(), covered);
        if let Some(panel) = &mut self.tagging
            && !covered
            && let Folder::Listed(all, _) = &self.folder
        {
            let files = self.found.as_ref().map_or(all, |found| &found.files);
            let targets = Targets {
                files,
                viewing: self.viewer.as_ref().map(Viewer::index),
                selection: &self.selection,
            };
            let shown = self.settings.details || self.menu.is_open();
            typing = panel.keys(ui.ctx(), targets, shown);
        }
        let mut close = !typing
            && !covered
            && self
                .viewer
                .as_mut()
                .is_some_and(|viewer| viewer.keys(ui.ctx()));
        // Before the bar, so that an export or import window takes the keys
        // from the search box too.
        if let Some(folders) = &mut self.folders {
            folders.transfer(ui.ctx(), frame);
        }
        // The benchmark has nothing for the top bar, and its grid stays the
        // size it was when the only bar was at the top.
        if !benchmarking {
            let listed = matches!(self.folder, Folder::Listed(..));
            let sidebar = self.sidebar.is_some() && self.viewer.is_none();
            let top = Top {
                sidebar: sidebar.then_some(&mut self.settings.sidebar),
                tags: self.tagging.is_some().then_some(&mut self.settings.details),
                viewing: self.viewer.is_some(),
                settings_open: self.settings_window.is_open(),
                may_open_settings: may_open,
            };
            let clicked = bars::top(ui, top, |ui| {
                if let Some(viewer) = &mut self.viewer {
                    close |= viewer.bar(ui);
                } else if let Some(search) = &mut self.search
                    && listed
                {
                    let found = self.found.as_ref();
                    search.show(ui, found.map(|found| (found.files.len(), found.stale)));
                }
            });
            chosen |= clicked.panel;
            if clicked.settings {
                self.settings_window.open(ui.ctx());
            }
        }

        if chosen {
            self.apply_settings();
        }
        if close {
            self.close_viewer(ui.ctx());
        }

        let mut status = self.status();
        if self.path.is_some() {
            status = format!("{status}   {path}");
        }
        let readout = self
            .settings
            .speed_and_memory
            .then(|| self.readout.text(now, textures, self.moving));
        let end = match &self.viewer {
            Some(viewer) => viewer
                .details()
                .map(|(pixels, zoom)| End::Picture { pixels, zoom }),
            None => Some(End::Grid(Size {
                cell: &mut self.grid.cell,
                sizes: CELL_SIZES,
                locked: self.bench.is_some(),
            })),
        };
        let paused = self.settings.tagging_paused;
        let progress = self.auto.as_ref().and_then(AutoTagging::progress);
        let text = progress.map(|progress| progress.text(paused));
        let job = progress.zip(text.as_deref()).map(|(progress, text)| Job {
            text,
            resume: !progress.pauses(paused),
        });
        match bars::bottom(ui, &status, job, readout, end) {
            Some(Pressed::PauseOrResume) => self.pause_or_resume_tagging(),
            Some(Pressed::Stop) => self.stop_tagging(),
            None => {}
        }

        self.panels
            .lay_out(ui.available_width(), self.open_panels());
        self.sidebar(ui);
        self.details(ui);

        (self.moving, self.sleep, self.settled) = (0, None, false);
        // Whether the background tagging should leave the computer to what is
        // on screen.
        let mut thumbnails_first = false;
        let mut right_clicked = None;
        // The files to copy what is selected of, if the keys for it were
        // pressed.
        let mut copy_of = None;
        // What was asked to be done with the picture shown large.
        let mut asked = None;
        // One picture fills its space to the edges.
        let mut central = egui::Frame::central_panel(ui.style());
        if self.viewer.is_some() {
            central = central.inner_margin(0).fill(viewer::BACKDROP);
        }
        let central = egui::CentralPanel::default().frame(central);
        let vocabulary = self
            .search
            .as_ref()
            .map(SearchBar::vocabulary)
            .unwrap_or_default();
        let central = central.show(ui, |ui| match &mut self.folder {
            Folder::Opening | Folder::Scanning(_) => {
                ui.centered_and_justified(|ui| ui.spinner());
            }
            Folder::Failed(error) if self.folders.is_some() => {
                message(ui, &format!("Could not open the library: {error}"));
            }
            Folder::Failed(error) => message(ui, &format!("Could not open {path}: {error}")),
            Folder::Listed(files, _) if files.is_empty() => match &mut self.folders {
                Some(folders) => folders.empty(ui, frame),
                None => message(ui, &format!("No pictures or videos in {path}")),
            },
            Folder::Listed(all, thumbnails) if self.viewer.is_some() => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.set_looping(self.settings.loop_videos);
                    let place = viewer.index();
                    let file = self
                        .found
                        .as_ref()
                        .map_or(place, |found| found.order[place] as usize);
                    let placeholder = match thumbnails.picture(file) {
                        Picture::Ready(shown) => Some(shown),
                        Picture::Loading | Picture::Broken => None,
                    };
                    asked = viewer.show(ui, placeholder, &vocabulary);
                    self.sleep = viewer.sleep;
                    if let Some(auto) = &mut self.auto {
                        let files = self.found.as_ref().map_or(&*all, |found| &found.files);
                        auto.on_screen(files.get(place).into_iter());
                    }
                }
            }
            Folder::Listed(files, thumbnails) => {
                let order = self.found.as_ref().map(|found| Arc::clone(&found.order));
                let files = self.found.as_ref().map_or(&*files, |found| &found.files);
                let space = ui.available_rect_before_wrap();
                let shown = self.grid.show(ui, files, &mut self.selection, |place| {
                    thumbnails.picture(order.as_ref().map_or(place, |o| o[place] as usize))
                });
                right_clicked = shown.menu;
                copy_of = shown.copy.then(|| Arc::clone(files));
                if files.is_empty() {
                    ui.painter().text(
                        space.center(),
                        egui::Align2::CENTER_CENTER,
                        "No pictures match this search.",
                        egui::FontId::proportional(14.0),
                        ui.visuals().weak_text_color(),
                    );
                }
                // Not while the benchmark drives the grid.
                if let Some(index) = shown.open
                    && self.bench.is_none()
                {
                    self.viewer = Some(open_viewer(
                        Arc::clone(files),
                        index,
                        self.settings.muted,
                        ui.ctx(),
                    ));
                    ui.ctx().request_repaint();
                }
                let mut view = shown.view;
                view.order = order;
                if let Some(auto) = &mut self.auto {
                    let visible = view.visible.start.min(files.len())..view.visible.end;
                    let visible = visible.start..visible.end.min(files.len());
                    auto.on_screen(files[visible].iter());
                }
                if let Some(bench) = &mut self.bench {
                    let shown = view
                        .visible
                        .clone()
                        .filter(|&place| {
                            !matches!(thumbnails.picture(view.file(place)), Picture::Loading)
                        })
                        .count();
                    bench.cells(shown, view.visible.len());
                }
                let most = usize::from(self.settings.moving_gifs);
                let tick = thumbnails.update(ui.ctx(), &view, files.len(), most);
                if let Some(bench) = &mut self.bench {
                    bench.gifs(tick.moving, tick.frames, tick.late);
                }
                (self.moving, self.sleep, self.settled) = (tick.moving, tick.wake, tick.settled);
                thumbnails_first = !thumbnails.screen_ready();
            }
        });
        if let Some(auto) = &mut self.auto {
            auto.hold(thumbnails_first);
        }
        // Silencing a video lasts.
        if let Some(muted) = self.viewer.as_ref().map(Viewer::muted)
            && muted != self.settings.muted
        {
            self.settings.muted = muted;
            self.save_settings();
        }
        if let Some(files) = copy_of {
            self.copy_selected(&files, ui.ctx());
        }
        match asked {
            Some(viewer::Asked::Copy(file)) => self.copier.copy(vec![file], ui.ctx()),
            Some(viewer::Asked::Reveal(file)) => self.reveal.show(file, ui.ctx()),
            Some(viewer::Asked::Loop(looping)) => {
                self.settings.loop_videos = looping;
                self.save_settings();
                // Put to use in the next frame.
                ui.ctx().request_repaint();
            }
            None => {}
        }
        self.messages(ui.ctx(), central.response.rect);
        self.picture_menu(ui.ctx(), frame, right_clicked);
    }
}

fn message(ui: &mut egui::Ui, text: &str) {
    ui.centered_and_justified(|ui| ui.label(text));
}

/// Bytes of the textures the app has allocated. All of them are made through
/// egui for now, so any made directly with wgpu must be added here.
fn texture_bytes(ctx: &egui::Context) -> u64 {
    let textures = ctx.tex_manager();
    let textures = textures.read();
    textures
        .allocated()
        .map(|(_, texture)| texture.bytes_used() as u64)
        .sum()
}

/// The graphics card or software renderer in use.
fn graphics(frame: &eframe::Frame) -> String {
    frame.wgpu_render_state().map_or_else(
        || "unknown".to_owned(),
        |state| {
            let info = state.adapter.get_info();
            format!("{} ({:?}, {:?})", info.name, info.device_type, info.backend)
        },
    )
}
