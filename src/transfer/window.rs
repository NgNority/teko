//! The windows for exporting and importing, over the grid. The work is done on
//! other threads.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use eframe::egui;

use super::export::{self, Exported, Progress};
use super::import::{self, Imported, Incoming};
use crate::indexer::{Indexer, Status};
use crate::library::{Error, Library, Result};

const EXPORT: &str = "Export library";
const IMPORT: &str = "Import library";
const WIDTH: f32 = 460.0;
/// The most that is shown of the old folders before they scroll.
const FOLDERS_HEIGHT: f32 = 260.0;
/// How often the progress of an export is redrawn.
const TICK: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, PartialEq, Eq)]
enum What {
    Tags,
    Pictures,
}

/// An answer from another thread.
type Answer<T> = Receiver<T>;

/// The folder chosen for one of an export's, and how many of its files are
/// there.
type Located = Option<(PathBuf, usize)>;

enum State {
    Closed,
    Export(What),
    ChoosingWhere(What, Answer<Option<PathBuf>>),
    /// Waiting for the folders to be looked at, so that what is exported is
    /// up to date.
    Checking {
        what: What,
        into: PathBuf,
        ticket: usize,
    },
    Exporting(Arc<Progress>, Answer<Result<Option<Exported>>>),
    ChoosingFile(Answer<Option<PathBuf>>),
    Reading(Answer<Result<Incoming>>),
    /// Asking where the folders of an import without pictures are now.
    Places {
        incoming: Box<Incoming>,
        locating: Option<(usize, Answer<Located>)>,
    },
    Importing(Answer<Result<Imported>>),
    /// What happened, to be read, under a title.
    Done(&'static str, Vec<String>),
}

pub struct Transfer {
    /// The library's file.
    library: PathBuf,
    state: State,
    /// Imports made since the start.
    imports: usize,
}

impl Transfer {
    pub fn new(library: PathBuf) -> Self {
        Self {
            library,
            state: State::Closed,
            imports: 0,
        }
    }

    /// Whether a window is over the grid, which the keys are then not for.
    pub fn is_open(&self) -> bool {
        !matches!(
            self.state,
            State::Closed | State::ChoosingWhere(..) | State::ChoosingFile(_)
        )
    }

    /// How many imports have changed the library.
    pub fn imports(&self) -> usize {
        self.imports
    }

    /// The buttons that open the windows.
    pub fn menu(&mut self, ui: &mut egui::Ui) {
        let idle = matches!(self.state, State::Closed | State::Done(..));
        if ui
            .add_enabled(idle, egui::Button::new("Export library…"))
            .on_hover_text("Saves your tags, to take to another computer.")
            .clicked()
        {
            self.state = State::Export(What::Tags);
        }
        if ui
            .add_enabled(idle, egui::Button::new("Import library…"))
            .on_hover_text("Adds what was exported on another computer.")
            .clicked()
        {
            let dialog = rfd::AsyncFileDialog::new()
                .set_title("The exported library")
                .add_filter("booru-manager library", &["db"]);
            let chosen = dialog.pick_file();
            self.state = State::ChoosingFile(waiting(ui.ctx(), move || {
                pollster::block_on(chosen).map(|file| file.path().to_owned())
            }));
        }
    }

    /// Call once a frame.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        indexer: &Indexer,
        status: &Status,
    ) {
        let state = std::mem::replace(&mut self.state, State::Closed);
        self.state = self.advance(state, ctx, indexer, status);
        if !self.is_open() {
            return;
        }
        let mut next = None;
        let modal = egui::Modal::new(egui::Id::unique("transfer")).show(ctx, |ui| {
            ui.set_width(WIDTH);
            if let State::Done(title, lines) = &self.state {
                ui.heading(*title);
                ui.add_space(8.0);
                for line in lines {
                    ui.label(line);
                }
                ui.add_space(8.0);
                if ui.button("Close").clicked() {
                    next = Some(State::Closed);
                }
                return;
            }
            ui.heading(match self.state {
                State::Export(_) | State::Checking { .. } | State::Exporting(..) => EXPORT,
                _ => IMPORT,
            });
            ui.add_space(8.0);
            next = self.contents(ui, frame, indexer);
        });
        let dismissible = matches!(
            self.state,
            State::Export(_) | State::Places { locating: None, .. } | State::Done(..)
        );
        if dismissible && modal.should_close() {
            next = Some(State::Closed);
        }
        if let Some(next) = next {
            self.state = next;
            ctx.request_repaint();
        }
    }

    /// Takes in what the other threads have to say.
    fn advance(
        &mut self,
        state: State,
        ctx: &egui::Context,
        indexer: &Indexer,
        status: &Status,
    ) -> State {
        match state {
            State::ChoosingWhere(what, chosen) => match chosen.try_recv() {
                Ok(Some(into)) => {
                    let ticket = indexer.rescan();
                    State::Checking { what, into, ticket }
                }
                Ok(None) | Err(TryRecvError::Disconnected) => State::Export(what),
                Err(TryRecvError::Empty) => State::ChoosingWhere(what, chosen),
            },
            State::Checking { what, into, ticket } if status.has_done(ticket) => {
                self.start_export(ctx, what, into)
            }
            State::Exporting(progress, done) => match done.try_recv() {
                Ok(Ok(Some(exported))) => State::Done(EXPORT, said_of_export(&exported)),
                Ok(Ok(None)) => State::Closed,
                // The other words are about the library's own file, which what
                // could not be written here is not.
                Ok(Err(Error::Io(error))) => failed(EXPORT, "Could not export", &error),
                Ok(Err(error)) => failed(EXPORT, "Could not export", &error),
                Err(TryRecvError::Disconnected) => {
                    failed(EXPORT, "Could not export", &"it stopped")
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(TICK);
                    State::Exporting(progress, done)
                }
            },
            State::ChoosingFile(chosen) => match chosen.try_recv() {
                Ok(Some(source)) => {
                    let ours = self.library.clone();
                    State::Reading(waiting(ctx, move || import::read(&ours, &source)))
                }
                Ok(None) | Err(TryRecvError::Disconnected) => State::Closed,
                Err(TryRecvError::Empty) => State::ChoosingFile(chosen),
            },
            State::Reading(read) => match read.try_recv() {
                // With its pictures, there is nothing to ask.
                Ok(Ok(incoming)) if incoming.with_pictures => merge(ctx, indexer, incoming),
                Ok(Ok(incoming)) => State::Places {
                    incoming: Box::new(incoming),
                    locating: None,
                },
                Ok(Err(error)) => failed(IMPORT, "Could not import", &error),
                Err(TryRecvError::Disconnected) => {
                    failed(IMPORT, "Could not import", &"it stopped")
                }
                Err(TryRecvError::Empty) => State::Reading(read),
            },
            State::Places {
                mut incoming,
                locating: Some((number, chosen)),
            } => {
                let locating = match chosen.try_recv() {
                    Ok(located) => {
                        if let Some((here, there)) = located {
                            let folder = &mut incoming.folders[number];
                            (folder.here, folder.there) = (Some(here), there);
                        }
                        None
                    }
                    Err(TryRecvError::Disconnected) => None,
                    Err(TryRecvError::Empty) => Some((number, chosen)),
                };
                State::Places { incoming, locating }
            }
            State::Importing(done) => match done.try_recv() {
                Ok(Ok(imported)) => {
                    self.imports += 1;
                    State::Done(IMPORT, said_of_import(&imported))
                }
                Ok(Err(error)) => {
                    failed(IMPORT, "Could not import, and nothing was changed", &error)
                }
                Err(TryRecvError::Disconnected) => {
                    failed(IMPORT, "Could not import", &"it stopped")
                }
                Err(TryRecvError::Empty) => State::Importing(done),
            },
            state => state,
        }
    }

    /// Draws the window of the current state. Returns the state to go to.
    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        frame: &eframe::Frame,
        indexer: &Indexer,
    ) -> Option<State> {
        let mut next = None;
        match &mut self.state {
            State::Export(what) => {
                ui.radio_value(what, What::Tags, "Tags only, in one small file");
                ui.weak(
                    "Tags, aliases, ratings, stars and favorites. \
                     You copy the pictures yourself.",
                );
                ui.add_space(4.0);
                ui.radio_value(what, What::Pictures, "Tags and pictures, in one folder");
                ui.weak("The same, with a copy of every picture, to move on a drive.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Choose where…").clicked() {
                        let dialog = rfd::AsyncFileDialog::new()
                            .set_title("Where to put the export")
                            .set_parent(frame);
                        let chosen = dialog.pick_folder();
                        let what = *what;
                        next = Some(State::ChoosingWhere(
                            what,
                            waiting(ui.ctx(), move || {
                                pollster::block_on(chosen).map(|folder| folder.path().to_owned())
                            }),
                        ));
                    }
                    if ui.button("Cancel").clicked() {
                        next = Some(State::Closed);
                    }
                });
            }
            State::Checking { .. } => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Checking the folders first…");
                });
                if ui.button("Cancel").clicked() {
                    next = Some(State::Closed);
                }
            }
            State::Exporting(progress, _) => {
                let done = progress.done.load(Ordering::Relaxed);
                let total = progress.total.load(Ordering::Relaxed);
                if total == 0 {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Writing…");
                    });
                } else {
                    ui.label(format!("Copying {done} of {total} files"));
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32));
                    let stopping = progress.cancel.load(Ordering::Relaxed);
                    if ui
                        .add_enabled(!stopping, egui::Button::new("Cancel"))
                        .clicked()
                    {
                        progress.cancel.store(true, Ordering::Relaxed);
                    }
                }
            }
            State::Reading(_) | State::Importing(_) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(match self.state {
                        State::Reading(_) => "Reading the export…",
                        _ => "Importing…",
                    });
                });
            }
            State::Places { incoming, locating } => {
                ui.label(format!(
                    "{} and {}. Say where each of these folders is on this computer. \
                     Pictures of a folder you leave out keep their tags, and get them \
                     back when you add them.",
                    counted(incoming.pictures, "picture"),
                    counted(incoming.tags, "tag"),
                ));
                ui.add_space(4.0);
                let free = locating.is_none();
                egui::ScrollArea::vertical()
                    .max_height(FOLDERS_HEIGHT)
                    .show(ui, |ui| {
                        for (number, folder) in incoming.folders.iter_mut().enumerate() {
                            ui.separator();
                            line(ui, "Was", &folder.path);
                            let files = counted(folder.files.len(), "file");
                            match &folder.here {
                                Some(here) => {
                                    line(ui, "Now", here);
                                    let found = format!("{} of {files} found there", folder.there);
                                    ui.weak(found).on_hover_text(
                                        "Ones that were moved or renamed inside it are found too.",
                                    );
                                }
                                None => {
                                    ui.weak(files);
                                    ui.colored_label(
                                        ui.visuals().warn_fg_color,
                                        "Not chosen, so left out",
                                    );
                                }
                            }
                            ui.horizontal(|ui| {
                                let locate = ui.add_enabled(free, egui::Button::new("Locate…"));
                                if locate.clicked() {
                                    let dialog = rfd::AsyncFileDialog::new()
                                        .set_title("Where this folder is now")
                                        .set_parent(frame);
                                    let chosen = dialog.pick_folder();
                                    let files = Arc::clone(&folder.files);
                                    *locating = Some((
                                        number,
                                        waiting(ui.ctx(), move || {
                                            let folder = pollster::block_on(chosen)?;
                                            let here = folder.path().to_owned();
                                            let there = import::count_there(&here, &files);
                                            Some((here, there))
                                        }),
                                    ));
                                }
                                let leave = ui.add_enabled(
                                    free && folder.here.is_some(),
                                    egui::Button::new("Leave out"),
                                );
                                if leave.clicked() {
                                    folder.here = None;
                                }
                            });
                        }
                    });
                ui.separator();
                let mut import = false;
                ui.horizontal(|ui| {
                    import = ui.add_enabled(free, egui::Button::new("Import")).clicked();
                    if ui.button("Cancel").clicked() {
                        next = Some(State::Closed);
                    }
                });
                if import {
                    let state = std::mem::replace(&mut self.state, State::Closed);
                    if let State::Places { incoming, .. } = state {
                        next = Some(merge(ui.ctx(), indexer, *incoming));
                    }
                }
            }
            State::Closed | State::ChoosingWhere(..) | State::ChoosingFile(_) | State::Done(..) => {
            }
        }
        next
    }

    fn start_export(&self, ctx: &egui::Context, what: What, into: PathBuf) -> State {
        let progress = Arc::new(Progress::default());
        let theirs = Arc::clone(&progress);
        let file = self.library.clone();
        let done = waiting(ctx, move || {
            let library = Library::open(&file)?;
            let date = jiff::ZonedDateTime::now().date().to_string();
            match what {
                What::Tags => export::tags(&library, &into, &date).map(Some),
                What::Pictures => export::with_pictures(&library, &into, &date, &theirs),
            }
        });
        State::Exporting(progress, done)
    }
}

/// Merges on the thread that looks after the folders, which then reads what
/// was added.
fn merge(ctx: &egui::Context, indexer: &Indexer, incoming: Incoming) -> State {
    let (sender, done) = mpsc::channel();
    let ctx = ctx.clone();
    indexer.run(move |library, changes| {
        // Nobody is listening if the window has closed.
        let _ = sender.send(import::apply(library, &incoming, changes));
        ctx.request_repaint();
    });
    State::Importing(done)
}

/// Runs `work` on its own thread and wakes the window when it is done.
fn waiting<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> Answer<T> {
    let (sender, receiver) = mpsc::channel();
    let ctx = ctx.clone();
    thread::spawn(move || {
        let _ = sender.send(work());
        ctx.request_repaint();
    });
    receiver
}

/// A path on one line, cut short if it is long.
fn line(ui: &mut egui::Ui, when: &str, path: &Path) {
    let path = path.display().to_string();
    ui.add(egui::Label::new(format!("{when}: {path}")).truncate())
        .on_hover_text(path);
}

fn counted(count: usize, thing: &str) -> String {
    match count {
        1 => format!("1 {thing}"),
        _ => format!("{count} {thing}s"),
    }
}

fn failed(title: &'static str, what: &str, error: &dyn std::fmt::Display) -> State {
    State::Done(title, vec![format!("{what}: {error}")])
}

fn said_of_export(exported: &Exported) -> Vec<String> {
    let mut lines = vec![format!("Saved to {}", exported.path.display())];
    if exported.path.is_dir() {
        lines.push(format!("{} copied.", counted(exported.copied, "file")));
        lines.push(
            "On the other computer, copy this folder to where the pictures should stay, \
             then choose Import library and pick library.db in it."
                .to_owned(),
        );
    } else {
        lines.push(
            "Copy this file to the other computer and choose Import library there.".to_owned(),
        );
    }
    if exported.unread > 0 {
        let files = counted(exported.unread, "file");
        lines.push(format!("Could not read, so did not copy: {files}."));
    }
    for folder in &exported.not_found {
        lines.push(format!(
            "Not found, so not copied (its tags are in the export): {}",
            folder.display()
        ));
    }
    lines
}

fn said_of_import(imported: &Imported) -> Vec<String> {
    let mut lines = vec![format!(
        "Imported, with {} and {} that were not here before.",
        counted(imported.merged.new_pictures, "picture"),
        counted(imported.merged.new_tags, "tag"),
    )];
    if imported.found > 0 {
        lines.push(format!(
            "{} found in place. They are being checked in the background.",
            counted(imported.found, "file")
        ));
    }
    if imported.not_found > 0 {
        lines.push(format!(
            "{} not where expected. Moved or renamed ones are found by what is in them, \
             and the rest keep their tags until they appear.",
            counted(imported.not_found, "file")
        ));
    }
    lines
}
