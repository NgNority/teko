//! The folders in the library: adding, finding and removing them, and what the
//! thread that looks after them has to say.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use eframe::egui;

use crate::dialog;
use crate::indexer::{Activity, FolderStatus, Indexer, Listing, Status};
use crate::library::FolderId;
use crate::messages::{Message, Of};
use crate::number::grouped;
use crate::searcher::Changes;
use crate::transfer::Transfer;

/// How soon after the library thread has news the window is redrawn. Progress
/// comes often, and is not worth a frame each time.
const NEWS: Duration = Duration::from_millis(100);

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

    /// What the library is busy with, to show in the bottom bar.
    pub fn activity(&self) -> Option<String> {
        match self.status.activity {
            Activity::Idle => None,
            Activity::Looking { found: 0 } => Some("checking the folders".to_owned()),
            Activity::Looking { found } => {
                Some(format!("checking the folders, {} found", grouped(found)))
            }
            Activity::Adding { done, total } => {
                Some(format!("adding {} of {}", grouped(done), grouped(total)))
            }
        }
    }

    /// How many files have been read into the library, and imports made, since
    /// the start, or `None` while it is busy with more.
    pub fn recorded(&self) -> Option<usize> {
        let recorded = self.status.read + self.transfer.imports();
        (self.status.activity == Activity::Idle).then_some(recorded)
    }

    /// [`Self::recorded`] while the library is still busy too, and whether it
    /// is done. `None` until the library has been read.
    pub fn recorded_so_far(&self) -> Option<(usize, bool)> {
        self.shown.as_ref()?;
        let recorded = self.status.read + self.transfer.imports();
        Some((recorded, self.status.activity == Activity::Idle))
    }

    /// Whether an export or import window is open.
    pub fn covered(&self) -> bool {
        self.transfer.is_open()
    }

    /// The folders, in the order they were added.
    pub fn list(&self) -> &[FolderStatus] {
        &self.status.folders
    }

    /// Whether a folder can be chosen: the system's dialog is not open.
    pub fn can_choose(&self) -> bool {
        self.choosing.is_none()
    }

    /// Asks for folders to add.
    pub fn add(&mut self, frame: &eframe::Frame, ctx: &egui::Context) {
        self.choose(Choose::Add, frame, ctx);
    }

    /// Asks where `folder` is now.
    pub fn locate(&mut self, folder: FolderId, frame: &eframe::Frame, ctx: &egui::Context) {
        self.choose(Choose::Locate(folder), frame, ctx);
    }

    /// Looks for new, changed, moved and removed files.
    pub fn rescan(&self) {
        self.indexer.rescan();
    }

    /// Switches "Watch this folder for new pictures".
    pub fn watch(&mut self, folder: FolderId, on: bool) {
        self.indexer.watch(folder, on);
        self.status = self.indexer.status();
    }

    /// Takes `folder` out of the library. Its files are not touched.
    pub fn remove(&self, folder: FolderId) {
        self.indexer.remove(folder);
    }

    /// What could not be done, and is not yet dismissed.
    pub fn unread_notices(&self) -> &[String] {
        &self.notices
    }

    pub fn dismiss(&mut self, notice: usize) {
        if notice < self.notices.len() {
            self.notices.remove(notice);
        }
    }

    /// Whether the library can be exported or imported now.
    pub fn can_transfer(&self) -> bool {
        self.transfer.free()
    }

    /// Exporting and importing the library.
    pub fn library_transfer(&mut self) -> &mut Transfer {
        &mut self.transfer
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
            let add = egui::Button::new("Add folder…");
            if ui.add_enabled(self.can_choose(), add).clicked() {
                self.add(frame, ui.ctx());
            }
        });
    }

    /// The windows for exporting and importing, when one is open. No key is
    /// left for anything behind them.
    pub fn transfer(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let was_open = self.covered();
        self.transfer.show(ctx, frame, &self.indexer, &self.status);
        // Not the one that closed it either.
        if was_open || self.covered() {
            dialog::swallow_keys(ctx);
        }
    }

    /// Adds something that could not be done, unless it is already shown.
    pub fn notice(&mut self, text: String) {
        if !self.notices.contains(&text) {
            self.notices.push(text);
        }
    }

    /// What could not be done, for the card, until it is dismissed.
    pub fn messages(&self, messages: &mut Vec<Message>) {
        let notices = self.notices.iter().enumerate();
        messages.extend(notices.map(|(place, text)| Message::Notice {
            text: text.clone(),
            problem: true,
            of: Of::Folders,
            place,
        }));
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
