//! The "Text files" menu, and the bar that offers tags found beside pictures and says
//! how an import or export went. The work is done on threads of its own.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use eframe::egui;

use super::{Exported, Found, Imported, export, find, import};
use crate::indexer::Listing;
use crate::library::{Library, PictureId, Result};

/// How soon after there is progress the window is redrawn.
const NEWS: Duration = Duration::from_millis(100);
/// Kept beside the library: the text files the user did not want.
const DECLINED: &str = "declined-text-files.txt";

enum Report {
    Progress(String),
    Imported(Imported),
    Exported(Result<Exported>, PathBuf),
}

/// The system's dialog for a folder, while it is open.
struct Choosing {
    /// The picture files to export. `None` is everything.
    only: Option<HashSet<PathBuf>>,
    chosen: Receiver<Option<PathBuf>>,
}

pub struct TagFiles {
    library: PathBuf,
    /// The listing that has been looked at.
    looked_at: Option<Arc<Listing>>,
    /// Looking beside the pictures. The flag says the user asked for it.
    finding: Option<(bool, Receiver<Result<Found>>)>,
    offer: Option<Found>,
    /// An import or export that is running, and its latest news.
    working: Option<(Receiver<Report>, String)>,
    choosing: Option<Choosing>,
    /// How the last one went, until dismissed.
    message: Option<String>,
    declined: HashSet<PathBuf>,
}

impl TagFiles {
    /// Works on the library in `library`, which it opens for each job.
    pub fn new(library: PathBuf) -> Self {
        let declined = fs::read_to_string(library.with_file_name(DECLINED))
            .unwrap_or_default()
            .lines()
            .map(PathBuf::from)
            .collect();
        Self {
            library,
            looked_at: None,
            finding: None,
            offer: None,
            working: None,
            choosing: None,
            message: None,
            declined,
        }
    }

    /// Call once a frame. `settled` is the grid's files once the library has
    /// finished taking them in, and each new list is looked through for text
    /// files. Returns the pictures an import changed, once.
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        settled: Option<&Arc<Listing>>,
    ) -> Option<Vec<PictureId>> {
        if let Some(listing) = settled
            && self.working.is_none()
            && self.finding.is_none()
            && !self
                .looked_at
                .as_ref()
                .is_some_and(|seen| Arc::ptr_eq(seen, listing))
        {
            self.looked_at = Some(Arc::clone(listing));
            self.look(false, ctx);
        }
        self.found();
        self.chosen(ctx);
        self.news()
    }

    /// Takes in what looking beside the pictures found.
    fn found(&mut self) {
        let Some((asked, result)) = &self.finding else {
            return;
        };
        let asked = *asked;
        match result.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(Ok(found)) if found.pictures() > 0 => self.offer = Some(found),
            Ok(Ok(_)) => {
                self.offer = None;
                if asked {
                    self.message =
                        Some("No new tags in text files beside your pictures.".to_owned());
                }
            }
            Ok(Err(error)) => {
                eprintln!("could not look for text files of tags: {error}");
                if asked {
                    self.message = Some(error.to_string());
                }
            }
            Err(TryRecvError::Disconnected) => {}
        }
        self.finding = None;
    }

    /// Starts the export once a folder has been chosen for it.
    fn chosen(&mut self, ctx: &egui::Context) {
        let Some(choosing) = &self.choosing else {
            return;
        };
        let to = match choosing.chosen.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(to) => to,
            Err(TryRecvError::Disconnected) => None,
        };
        let only = self.choosing.take().and_then(|choosing| choosing.only);
        let Some(to) = to else { return };
        let library = self.library.clone();
        self.start("Writing text files…", ctx, move |report, wake| {
            let exported = Library::open(&library).and_then(|library| {
                export(&library, only.as_ref(), &to, |done, total| {
                    if done.is_multiple_of(256) {
                        let text = format!("Writing text files… {done} of {total}");
                        let _ = report.send(Report::Progress(text));
                        wake();
                    }
                })
            });
            Report::Exported(exported, to)
        });
    }

    /// Takes in the news from an import or export.
    fn news(&mut self) -> Option<Vec<PictureId>> {
        let (reports, activity) = self.working.as_mut()?;
        loop {
            match reports.try_recv() {
                Ok(Report::Progress(text)) => *activity = text,
                Ok(Report::Imported(imported)) => {
                    self.working = None;
                    self.message = Some(imported_text(&imported));
                    return Some(imported.pictures).filter(|pictures| !pictures.is_empty());
                }
                Ok(Report::Exported(exported, to)) => {
                    self.working = None;
                    self.message = Some(match exported {
                        Ok(exported) => exported_text(&exported, &to),
                        Err(error) => format!("Could not export: {error}"),
                    });
                    return None;
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.working = None;
                    self.message = Some("That stopped unexpectedly.".to_owned());
                    return None;
                }
            }
        }
    }

    /// Looks beside the pictures. When the user asks, what was declined before
    /// is offered again.
    fn look(&mut self, asked: bool, ctx: &egui::Context) {
        let (sender, result) = mpsc::channel();
        let library = self.library.clone();
        let skip = if asked {
            HashSet::new()
        } else {
            self.declined.clone()
        };
        let ctx = ctx.clone();
        thread::spawn(move || {
            let found = Library::open(&library).and_then(|library| find(&library, &skip));
            // Nobody is listening if the window has closed.
            let _ = sender.send(found);
            ctx.request_repaint();
        });
        self.finding = Some((asked, result));
    }

    fn start(
        &mut self,
        activity: &str,
        ctx: &egui::Context,
        job: impl FnOnce(&Sender<Report>, &dyn Fn()) -> Report + Send + 'static,
    ) {
        let (sender, reports) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let last = job(&sender, &|| ctx.request_repaint_after(NEWS));
            let _ = sender.send(last);
            ctx.request_repaint();
        });
        self.message = None;
        self.working = Some((reports, activity.to_owned()));
        // What is being looked for may be out of date by the time this is done.
        // It is looked for again then.
        if self.finding.take().is_some() {
            self.looked_at = None;
        }
    }

    fn import_offer(&mut self, ctx: &egui::Context) {
        let Some(found) = self.offer.take() else {
            return;
        };
        let library = self.library.clone();
        self.start("Importing tags…", ctx, move |report, wake| {
            let imported = match Library::open(&library) {
                Ok(mut library) => import(&mut library, &found, |done| {
                    let text = format!("Importing tags… {done} of {}", found.pictures());
                    let _ = report.send(Report::Progress(text));
                    wake();
                }),
                Err(error) => Imported {
                    error: Some(error),
                    ..Imported::default()
                },
            };
            Report::Imported(imported)
        });
    }

    fn decline(&mut self) {
        let Some(found) = self.offer.take() else {
            return;
        };
        self.declined.extend(found.sources);
        let mut lines: Vec<_> = self
            .declined
            .iter()
            .filter_map(|file| file.to_str())
            .collect();
        lines.sort_unstable();
        let file = self.library.with_file_name(DECLINED);
        if let Err(error) = fs::write(&file, lines.join("\n")) {
            eprintln!("could not save {}: {error}", file.display());
        }
    }

    /// The button in the top bar and its menu. `selected` is how many pictures
    /// are selected, and `selection` lists their files.
    pub fn menu(
        &mut self,
        ui: &mut egui::Ui,
        frame: &eframe::Frame,
        selected: usize,
        selection: impl FnOnce() -> HashSet<PathBuf>,
    ) {
        ui.menu_button("Text files", |ui| {
            let free = self.working.is_none() && self.choosing.is_none();
            let asked = self.finding.as_ref().is_some_and(|(asked, _)| *asked);
            let look = egui::Button::new("Import from text files…");
            if ui
                .add_enabled(free && !asked, look)
                .on_hover_text(
                    "Looks for picture.jpg.txt or picture.txt beside your pictures, \
                     and shows what it found before importing anything.",
                )
                .clicked()
            {
                self.message = None;
                self.look(true, ui.ctx());
            }
            ui.separator();
            let hover = "Writes picture.jpg.txt files into a folder you choose. \
                         Files already there are never written over.";
            if ui
                .add_enabled(free, egui::Button::new("Export all to text files…"))
                .on_hover_text(hover)
                .clicked()
            {
                self.choose(None, frame, ui.ctx());
            }
            let some = egui::Button::new(format!("Export selected ({selected}) to text files…"));
            if ui
                .add_enabled(free && selected > 0, some)
                .on_hover_text(hover)
                .clicked()
            {
                self.choose(Some(selection()), frame, ui.ctx());
            }
        });
    }

    /// Opens the system's dialog, without stopping the window.
    fn choose(
        &mut self,
        only: Option<HashSet<PathBuf>>,
        frame: &eframe::Frame,
        ctx: &egui::Context,
    ) {
        // Made here, because macOS only allows it on the main thread, and
        // waited for on another.
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(frame)
            .set_title("Where to write the text files")
            .pick_folder();
        let (sender, chosen) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let folder = pollster::block_on(dialog).map(|folder| folder.path().to_owned());
            let _ = sender.send(folder);
            ctx.request_repaint();
        });
        self.choosing = Some(Choosing { only, chosen });
    }

    /// The bar under the top one, while there is something to say.
    pub fn bar(&mut self, ui: &mut egui::Ui) {
        let asked = self.finding.as_ref().is_some_and(|(asked, _)| *asked);
        if !asked && self.offer.is_none() && self.working.is_none() && self.message.is_none() {
            return;
        }
        egui::Panel::top("tag files").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some((_, activity)) = &self.working {
                    ui.spinner();
                    ui.label(activity);
                } else if asked {
                    ui.spinner();
                    ui.label("Looking for text files of tags…");
                } else if let Some(message) = &self.message {
                    if ui.button("Dismiss").clicked() {
                        self.message = None;
                    } else {
                        ui.add(egui::Label::new(message).truncate())
                            .on_hover_text(message);
                    }
                } else if let Some(found) = &self.offer {
                    let text = offer_text(found);
                    if ui.button("Import").clicked() {
                        self.import_offer(ui.ctx());
                    } else if ui
                        .button("No thanks")
                        .on_hover_text(
                            "\"Text files\" > \"Import from text files…\" offers them again.",
                        )
                        .clicked()
                    {
                        self.decline();
                    } else {
                        ui.add(egui::Label::new(&text).truncate())
                            .on_hover_text(text);
                    }
                }
            });
        });
    }
}

fn count(number: usize, what: &str) -> String {
    match number {
        1 => format!("1 {what}"),
        _ => format!("{number} {what}s"),
    }
}

fn offer_text(found: &Found) -> String {
    let mut new = Vec::new();
    if found.tags > 0 {
        new.push(count(found.tags, "new tag"));
    }
    if found.ratings > 0 {
        new.push(count(found.ratings, "rating"));
    }
    let mut text = format!(
        "Text files beside your pictures have {} for {}",
        new.join(" and "),
        count(found.pictures(), "picture")
    );
    if !found.sample.is_empty() {
        text = format!("{text}, such as {}", found.sample.join(", "));
    }
    text + "."
}

fn imported_text(imported: &Imported) -> String {
    let mut done = count(imported.tags, "tag");
    if imported.ratings > 0 {
        done = format!("{done} and {}", count(imported.ratings, "rating"));
    }
    let text = format!(
        "Imported {done} for {}.",
        count(imported.pictures.len(), "picture")
    );
    match &imported.error {
        Some(error) => format!("{text} Then it stopped: {error}"),
        None => text,
    }
}

fn exported_text(exported: &Exported, to: &Path) -> String {
    let mut text = format!(
        "Wrote {} to {}.",
        count(exported.written, "text file"),
        to.display()
    );
    if exported.written == 0 && exported.kept == 0 && exported.failed == 0 {
        return "Nothing to export: none of those pictures has tags or a rating.".to_owned();
    }
    if exported.kept > 0 {
        text = format!(
            "{text} Left {} alone that already had the same name.",
            count(exported.kept, "file")
        );
    }
    if let Some(error) = &exported.error {
        text = format!(
            "{text} Could not write {}: {error}",
            count(exported.failed, "file")
        );
    }
    text
}
