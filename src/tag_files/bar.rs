//! Offers the tags found beside pictures, and says how an import or export
//! went. The work is done on threads of its own.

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
use crate::messages::{Message, Of};

/// How soon after there is progress the window is redrawn.
const NEWS: Duration = Duration::from_millis(100);
/// What an export does, said on pointing at what starts one.
pub const EXPORT_HOVER: &str = "Writes picture.jpg.txt files into a folder you choose. \
                                Files already there are never written over.";
/// Kept beside the library: the text files the user did not want.
pub const DECLINED: &str = "declined-text-files.txt";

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

/// How an import or export went, or looking for text files.
struct Said {
    text: String,
    /// Something went wrong. It stays until dismissed.
    failed: bool,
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
    /// How the last one went, and what went wrong before it, until dismissed.
    said: Vec<Said>,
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
            said: Vec::new(),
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
                    let text = "No new tags in text files beside your pictures.";
                    self.say(text.to_owned(), false);
                }
            }
            Ok(Err(error)) => {
                eprintln!("could not look for text files of tags: {error}");
                if asked {
                    self.say(format!("Could not look for text files: {error}"), true);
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
                    self.say(imported_text(&imported), imported.error.is_some());
                    return Some(imported.pictures).filter(|pictures| !pictures.is_empty());
                }
                Ok(Report::Exported(exported, to)) => {
                    self.working = None;
                    match exported {
                        Ok(exported) => {
                            let failed = exported.error.is_some();
                            self.say(exported_text(&exported, &to), failed);
                        }
                        Err(error) => self.say(format!("Could not export: {error}"), true),
                    }
                    return None;
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.working = None;
                    self.say("That stopped unexpectedly.".to_owned(), true);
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
        self.forget_done();
        self.working = Some((reports, activity.to_owned()));
        // What is being looked for may be out of date by the time this is done.
        // It is looked for again then.
        if self.finding.take().is_some() {
            self.looked_at = None;
        }
    }

    /// Imports what was offered.
    pub fn import_offer(&mut self, ctx: &egui::Context) {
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

    /// Leaves what was offered, and does not offer it again unless asked.
    pub fn decline(&mut self) {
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

    /// Whether an import or export can be started.
    pub fn free(&self) -> bool {
        self.working.is_none() && self.choosing.is_none()
    }

    /// Asks for a folder, and writes the text files of the pictures in `only`
    /// there.
    pub fn export(&mut self, only: HashSet<PathBuf>, frame: &eframe::Frame, ctx: &egui::Context) {
        self.choose(Some(only), frame, ctx);
    }

    /// Whether tags can be looked for in text files: nothing else is going on,
    /// and it has not been asked for already.
    pub fn can_import(&self) -> bool {
        self.free() && !self.finding.as_ref().is_some_and(|(asked, _)| *asked)
    }

    /// Looks for text files beside the pictures, as the user asked, and offers
    /// what they hold.
    pub fn import_asked(&mut self, ctx: &egui::Context) {
        self.forget_done();
        self.look(true, ctx);
    }

    /// Asks for a folder, and writes the text files of every picture there.
    pub fn export_all(&mut self, frame: &eframe::Frame, ctx: &egui::Context) {
        self.choose(None, frame, ctx);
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

    /// Adds how something went. One that went well takes the place of the one
    /// before.
    fn say(&mut self, text: String, failed: bool) {
        self.forget_done();
        self.said.retain(|said| said.text != text);
        self.said.push(Said { text, failed });
    }

    /// Drops what went well. What went wrong stays.
    fn forget_done(&mut self) {
        self.said.retain(|said| said.failed);
    }

    pub fn dismiss(&mut self, place: usize) {
        if place < self.said.len() {
            self.said.remove(place);
        }
    }

    /// What there is to say, for the card. The latest is last.
    pub fn messages(&self, messages: &mut Vec<Message>) {
        let asked = self.finding.as_ref().is_some_and(|(asked, _)| *asked);
        let busy = match &self.working {
            Some((_, activity)) => Some(activity.clone()),
            None => asked.then(|| "Looking for text files of tags…".to_owned()),
        };
        // The offer waits while something is going on.
        if busy.is_none()
            && let Some(found) = &self.offer
        {
            messages.push(Message::Offer {
                text: offer_text(found),
                can_import: self.free(),
            });
        }
        let said = self.said.iter().enumerate();
        messages.extend(said.map(|(place, said)| Message::Notice {
            text: said.text.clone(),
            problem: said.failed,
            of: Of::TagFiles,
            place,
        }));
        messages.extend(busy.map(Message::Busy));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn texts(files: &TagFiles) -> Vec<(String, bool)> {
        let mut messages = Vec::new();
        files.messages(&mut messages);
        messages
            .into_iter()
            .map(|message| match message {
                Message::Notice { text, problem, .. } => (text, problem),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn what_went_wrong_stays_until_dismissed() {
        let dir = TempDir::new("tag-messages");
        let mut files = TagFiles::new(dir.path().join("library.db"));
        let said = |text: &str, failed| (text.to_owned(), failed);
        files.say("Imported 1 tag for 1 picture.".to_owned(), false);
        files.say("Could not export: no room".to_owned(), true);
        assert_eq!(texts(&files), [said("Could not export: no room", true)]);
        files.say("Wrote 1 text file.".to_owned(), false);
        // As when another job starts.
        files.forget_done();
        files.say("Could not export: no room".to_owned(), true);
        files.say("Wrote 2 text files.".to_owned(), false);
        assert_eq!(
            texts(&files),
            [
                said("Could not export: no room", true),
                said("Wrote 2 text files.", false),
            ]
        );
        files.dismiss(0);
        assert_eq!(texts(&files), [said("Wrote 2 text files.", false)]);
        files.dismiss(0);
        assert_eq!(texts(&files), []);
    }
}
