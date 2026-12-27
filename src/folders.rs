//! The controls for the folders in the library: adding, finding and removing
//! them, and what the thread that looks after them has to say.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use eframe::egui;

use crate::indexer::{Activity, FolderStatus, Indexer, Listing, Status};
use crate::library::FolderId;
use crate::searcher::Changes;
use crate::transfer::Transfer;

/// How soon after the library thread has news the window is redrawn. Progress
/// comes often, and is not worth a frame each time.
const NEWS: Duration = Duration::from_millis(100);
/// The most that is shown of the folders menu before it scrolls.
const MENU_HEIGHT: f32 = 400.0;

/// What a folder is being chosen for.
#[derive(Clone, Copy)]
enum Choose {
    Add,
    /// Where this folder is now.
    Locate(FolderId),
}

pub struct Folders {
    indexer: Indexer,
    status: Status,
    /// The listing last handed out.
    shown: Option<Arc<Listing>>,
    /// The system's dialog, while it is open.
    choosing: Option<(Choose, Receiver<Vec<PathBuf>>)>,
    /// Not yet dismissed.
    notices: Vec<String>,
    /// Exporting and importing the library.
    transfer: Transfer,
}

impl Folders {
    /// Opens the library in `file` and adds the folders in `add`.
    pub fn start(file: PathBuf, add: Vec<PathBuf>, changes: Changes, ctx: &egui::Context) -> Self {
        let ctx = ctx.clone();
        let transfer = Transfer::new(file.clone());
        let indexer = Indexer::start(file, add, changes, move || ctx.request_repaint_after(NEWS));
        Self {
            indexer,
            status: Status::default(),
            shown: None,
            choosing: None,
            notices: Vec::new(),
            transfer,
        }
    }

    /// Call once a frame. Takes folders dropped on the window or chosen in the
    /// dialog. If the files to show changed, returns what they were and are.
    pub fn update(&mut self, ctx: &egui::Context) -> Option<(Option<Arc<Listing>>, Arc<Listing>)> {
        let dropped: Vec<PathBuf> = ctx.input(|input| {
            let files = input.raw.dropped_files.iter();
            files.map(|file| file.path().to_owned()).collect()
        });
        if !dropped.is_empty() {
            self.indexer.add(dropped);
        }
        if let Some((choose, chosen)) = &self.choosing {
            match chosen.try_recv() {
                Ok(mut paths) => {
                    match *choose {
                        Choose::Add if !paths.is_empty() => self.indexer.add(paths),
                        Choose::Add => {}
                        Choose::Locate(folder) => {
                            if let Some(path) = paths.pop() {
                                self.indexer.relocate(folder, path);
                            }
                        }
                    }
                    self.choosing = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.choosing = None,
            }
        }
        self.status = self.indexer.status();
        self.notices.extend(self.indexer.notices());

        let listing = self.status.listing.as_ref()?;
        let same = self
            .shown
            .as_ref()
            .is_some_and(|shown| Arc::ptr_eq(shown, listing));
        if same {
            return None;
        }
        let before = self.shown.replace(Arc::clone(listing));
        Some((before, Arc::clone(listing)))
    }

    /// The files to show, unless the library is still taking some in.
    pub fn settled(&self) -> Option<&Arc<Listing>> {
        (self.status.activity == Activity::Idle)
            .then_some(self.shown.as_ref())
            .flatten()
    }

    /// Why there is no library.
    pub fn failed(&self) -> Option<&str> {
        self.status.failed.as_deref()
    }

    /// What the library is busy with, to show in the top bar.
    pub fn activity(&self) -> Option<String> {
        match self.status.activity {
            Activity::Idle => None,
            Activity::Looking { found: 0 } => Some("checking the folders".to_owned()),
            Activity::Looking { found } => Some(format!("checking the folders, {found} found")),
            Activity::Adding { done, total } => {
                Some(format!("adding {done} of {total} to the library"))
            }
        }
    }

    /// How many files have been read into the library, and imports made, since
    /// the start, or `None` while it is busy with more.
    pub fn recorded(&self) -> Option<usize> {
        let recorded = self.status.read + self.transfer.imports();
        (self.status.activity == Activity::Idle).then_some(recorded)
    }

    /// Whether an export or import window is open.
    pub fn covered(&self) -> bool {
        self.transfer.is_open()
    }

    /// The button in the top bar and its menu.
    pub fn menu(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        if self.failed().is_some() {
            return;
        }
        ui.menu_button("Folders", |ui| {
            ui.set_min_width(260.0);
            self.add_button(ui, frame);
            if ui
                .button("Check for changes")
                .on_hover_text("Looks for new, changed, moved and removed files.")
                .clicked()
            {
                self.indexer.rescan();
            }
            ui.separator();
            self.transfer.menu(ui);
            let folders = Arc::clone(&self.status.folders);
            egui::ScrollArea::vertical()
                .max_height(MENU_HEIGHT)
                .show(ui, |ui| {
                    for folder in folders.iter() {
                        ui.separator();
                        self.folder(ui, frame, folder);
                    }
                });
        });
    }

    fn folder(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, folder: &FolderStatus) {
        let path = folder.path.display().to_string();
        ui.add(egui::Label::new(&path).truncate())
            .on_hover_text(path);
        if folder.found {
            let mut text = match folder.files {
                1 => "1 file".to_owned(),
                count => format!("{count} files"),
            };
            if folder.missing > 0 {
                text = format!("{text}, {} missing", folder.missing);
            }
            ui.weak(text)
                .on_hover_text("Missing files keep their tags, and get them back if they return.");
        } else {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Not found, or cannot be read. Its tags are kept.",
            );
        }
        ui.horizontal(|ui| {
            let locate = ui
                .add_enabled(self.choosing.is_none(), egui::Button::new("Locate…"))
                .on_hover_text("Choose where this folder is now, if it moved.");
            if locate.clicked() {
                self.choose(Choose::Locate(folder.id), frame, ui.ctx());
            }
            if ui
                .button("Remove")
                .on_hover_text("Takes it out of the library. Its files are not touched.")
                .clicked()
            {
                self.indexer.remove(folder.id);
            }
        });
    }

    /// Fills the window when there are no files to show.
    pub fn empty(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let text = if self.status.activity != Activity::Idle {
            "Looking for pictures…"
        } else if self.status.folders.is_empty() {
            "Add a folder of pictures, or drop one on this window."
        } else {
            "No JPEG, PNG, WebP or GIF files in your folders."
        };
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() / 2.0 - 30.0);
            ui.label(text);
            ui.add_space(8.0);
            self.add_button(ui, frame);
        });
    }

    /// The windows for exporting and importing, when one is open.
    pub fn transfer(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        self.transfer.show(ctx, frame, &self.indexer, &self.status);
    }

    /// Shows what could not be done, until it is dismissed.
    pub fn notices(&mut self, ui: &mut egui::Ui) {
        if self.notices.is_empty() {
            return;
        }
        egui::Panel::top("notices").show(ui, |ui| {
            let mut dismissed = None;
            for (number, notice) in self.notices.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.button("Dismiss").clicked() {
                        dismissed = Some(number);
                    }
                    ui.colored_label(ui.visuals().warn_fg_color, notice);
                });
            }
            if let Some(number) = dismissed {
                self.notices.remove(number);
            }
        });
    }

    fn add_button(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let add = ui.add_enabled(self.choosing.is_none(), egui::Button::new("Add folder…"));
        if add.clicked() {
            self.choose(Choose::Add, frame, ui.ctx());
        }
    }

    /// Opens the system's dialog for folders, without stopping the window.
    fn choose(&mut self, choose: Choose, frame: &eframe::Frame, ctx: &egui::Context) {
        // Made here, because macOS only allows it on the main thread, and
        // waited for on another.
        let dialog = rfd::AsyncFileDialog::new().set_parent(frame);
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        let send = move |chosen: Vec<rfd::FileHandle>| {
            let paths = chosen.iter().map(|file| file.path().to_owned()).collect();
            // Nobody is listening if the window has closed.
            let _ = sender.send(paths);
            ctx.request_repaint();
        };
        match choose {
            Choose::Add => {
                let chosen = dialog.set_title("Add folders").pick_folders();
                thread::spawn(move || send(pollster::block_on(chosen).unwrap_or_default()));
            }
            Choose::Locate(_) => {
                let chosen = dialog.set_title("Where the folder is now").pick_folder();
                thread::spawn(move || send(pollster::block_on(chosen).into_iter().collect()));
            }
        }
        self.choosing = Some((choose, receiver));
    }
}
