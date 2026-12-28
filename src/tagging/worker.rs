//! The thread that reads and writes the library for the panel, so that neither
//! thousands of pictures nor a busy database holds up a frame.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use eframe::egui;

use crate::library::{DeletedTag, Library, MergedName, PictureId, Records, Result, TagId};
use crate::number::grouped;

use super::change::{self, Change, History, Summary, Written};
use super::merged::{self, Preview};
use super::rules::{self, Details, Look, TagChange};

/// Some of the files in the grid.
#[derive(Clone)]
pub struct Files {
    pub all: Arc<[PathBuf]>,
    /// Their places in `all`.
    pub chosen: Vec<usize>,
}

impl Files {
    fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.chosen.iter().filter_map(|&index| self.all.get(index))
    }
}

pub enum Request {
    /// Say what these have. The number comes back with the answer.
    Show(u64, Files),
    Apply(Change, Files),
    /// Take off what taggers gave these, and leave them alone from now on.
    RemoveAutomatic(Files),
    /// Say which pictures are in these, for a tagger to look at.
    ToTag(Files),
    /// Change the tags themselves.
    Manage(TagChange),
    /// Say all there is about this tag. The number comes back with the answer.
    Look(u64, Look),
    /// List the deleted tags, now and after every change from now on.
    ListDeleted,
    /// List the merged tags, likewise.
    ListMerged,
    /// Say what removing the merge of this name would do.
    PreviewRemoval(String),
    Undo,
    Redo,
    /// Find the next file without tags after `from`.
    Next {
        all: Arc<[PathBuf]>,
        from: usize,
    },
}

/// Where the next untagged picture is. By path, because the files shown may
/// have been listed again meanwhile.
#[derive(Debug)]
pub struct Found {
    /// The file it was looked for from.
    pub from: Option<PathBuf>,
    pub next: Option<PathBuf>,
}

#[derive(Default)]
pub struct News {
    /// What the files of the latest [`Request::Show`] have.
    pub summary: Option<(u64, Arc<Summary>)>,
    /// Everything written since it was last taken.
    pub written: Written,
    /// The pictures of [`Request::ToTag`], since they were last taken.
    pub to_tag: Vec<PictureId>,
    pub undoes: Option<String>,
    pub redoes: Option<String>,
    pub found: Option<Found>,
    /// The tag of the latest [`Request::Look`]. `None` inside if it is gone.
    pub tag: Option<(u64, Option<Arc<Details>>)>,
    /// The deleted tags, as of the latest reading.
    pub deleted: Option<Arc<Vec<DeletedTag>>>,
    /// The merged tags, as of the latest reading.
    pub merged: Option<Arc<Vec<MergedName>>>,
    /// The answer to a [`Request::PreviewRemoval`].
    pub preview: Option<Preview>,
    /// The tag that a [`Request::Manage`] left to be shown.
    pub show: Option<TagId>,
    /// What could not be done.
    pub error: Option<String>,
}

pub struct Worker {
    requests: Sender<Request>,
    news: Arc<Mutex<News>>,
}

impl Worker {
    pub fn start(file: PathBuf, ctx: &egui::Context) -> Self {
        let (requests, received) = mpsc::channel();
        let news = Arc::new(Mutex::new(News::default()));
        let theirs = Arc::clone(&news);
        let ctx = ctx.clone();
        thread::Builder::new()
            .name("tagging".to_owned())
            .spawn(move || run(&file, received, &theirs, &|| ctx.request_repaint()))
            .expect("the system can start a thread");
        Self { requests, news }
    }

    pub fn ask(&self, request: Request) {
        // The thread is only gone if the library could not be opened, and it
        // said so.
        let _ = self.requests.send(request);
    }

    pub fn news(&self) -> MutexGuard<'_, News> {
        lock(&self.news)
    }
}

fn lock(news: &Mutex<News>) -> MutexGuard<'_, News> {
    // Only ever replaced a field at a time, so it stays usable.
    news.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn run(file: &std::path::Path, requests: Receiver<Request>, news: &Mutex<News>, wake: &dyn Fn()) {
    // Not opened before something is asked: by then the library thread has
    // made and upgraded it.
    let Ok(mut first) = requests.recv() else {
        return;
    };
    let mut library = match Library::open(file) {
        Ok(library) => library,
        Err(error) => {
            lock(news).error = Some(error.to_string());
            wake();
            return;
        }
    };
    let mut history = History::default();
    // What the panel last asked about, to say again after a change.
    let mut shown: Option<(u64, Files)> = None;
    let mut looked: Option<(u64, Look)> = None;
    let mut listing = false;
    let mut listing_merged = false;
    loop {
        // Everything waiting is done before looking at what is selected, so
        // that selections which have already gone by are not read.
        let mut look = false;
        let mut look_at_tag = false;
        let mut list = false;
        let mut list_merged = false;
        for request in std::iter::once(first).chain(requests.try_iter()) {
            let done = match request {
                Request::Show(number, files) => {
                    shown = Some((number, files));
                    look = true;
                    continue;
                }
                Request::Look(number, tag) => {
                    looked = Some((number, tag));
                    look_at_tag = true;
                    continue;
                }
                Request::ListDeleted => {
                    listing = true;
                    list = true;
                    continue;
                }
                Request::ListMerged => {
                    listing_merged = true;
                    list_merged = true;
                    continue;
                }
                Request::PreviewRemoval(name) => {
                    match merged::preview(&library, &name) {
                        Ok(preview) => lock(news).preview = Some(preview),
                        Err(error) => lock(news).error = Some(error.to_string()),
                    }
                    continue;
                }
                Request::Manage(change) => {
                    history
                        .manage(&mut library, &change)
                        .map(|(written, show)| {
                            lock(news).show = show;
                            written
                        })
                }
                Request::Apply(change, files) => apply(&mut library, &mut history, &change, &files),
                Request::RemoveAutomatic(files) => remove_automatic(&mut library, &files),
                Request::ToTag(files) => {
                    match change::pictures_in(&library, files.paths()) {
                        Ok((pictures, unknown)) => {
                            let mut news = lock(news);
                            news.to_tag.extend(pictures);
                            if unknown > 0 {
                                news.written.message = not_in_the_library(unknown);
                            }
                        }
                        Err(error) => lock(news).error = Some(error.to_string()),
                    }
                    continue;
                }
                Request::Undo => history.undo(&mut library),
                Request::Redo => history.redo(&mut library),
                Request::Next { all, from } => {
                    match change::next_untagged(&library, &all, from) {
                        Ok(next) => {
                            lock(news).found = Some(Found {
                                from: all.get(from).cloned(),
                                next: next.map(|index| all[index].clone()),
                            });
                        }
                        Err(error) => lock(news).error = Some(error.to_string()),
                    }
                    continue;
                }
            };
            look = true;
            look_at_tag = true;
            list = listing;
            list_merged = listing_merged;
            let mut news = lock(news);
            match done {
                Ok(written) => {
                    news.written.pictures.extend(written.pictures);
                    news.written.tags |= written.tags;
                    news.written.managed |= written.managed;
                    news.written.queue |= written.queue;
                    news.written.message = written.message;
                }
                Err(error) => news.error = Some(error.to_string()),
            }
            news.undoes = history.undoes().map(str::to_owned);
            news.redoes = history.redoes().map(str::to_owned);
        }
        if look && let Some((number, files)) = &shown {
            match change::summarize(&library, files.paths()) {
                Ok(summary) => lock(news).summary = Some((*number, Arc::new(summary))),
                Err(error) => lock(news).error = Some(error.to_string()),
            }
        }
        if look_at_tag && let Some((number, tag)) = &looked {
            match rules::details(&library, tag) {
                Ok(details) => lock(news).tag = Some((*number, details.map(Arc::new))),
                Err(error) => lock(news).error = Some(error.to_string()),
            }
        }
        if list {
            match library.deleted_tags() {
                Ok(deleted) => lock(news).deleted = Some(Arc::new(deleted)),
                Err(error) => lock(news).error = Some(error.to_string()),
            }
        }
        if list_merged {
            match library.merged_names() {
                Ok(merged) => lock(news).merged = Some(Arc::new(merged)),
                Err(error) => lock(news).error = Some(error.to_string()),
            }
        }
        wake();
        let Ok(next) = requests.recv() else {
            return;
        };
        first = next;
    }
}

fn apply(
    library: &mut Library,
    history: &mut History,
    change: &Change,
    files: &Files,
) -> Result<Written> {
    let (pictures, unknown) = change::pictures_in(&*library, files.paths())?;
    let mut written = history.apply(library, change, &pictures)?;
    if unknown > 0 {
        add_left_out(&mut written, unknown);
    }
    Ok(written)
}

/// Not part of the history: a tagger can give the tags again.
fn remove_automatic(library: &mut Library, files: &Files) -> Result<Written> {
    let (pictures, unknown) = change::pictures_in(&*library, files.paths())?;
    // All of them are left alone from now on, also those with none to take off.
    let had = change::with_automatic(&*library, &pictures)?;
    let pictures = library.edit(|edit| edit.remove_automatic(Some(&pictures), true))?;
    let mut written = Written {
        message: match had {
            0 => "No automatic tags to remove".to_owned(),
            1 => "Removed automatic tags from 1 picture".to_owned(),
            count => format!("Removed automatic tags from {} pictures", grouped(count)),
        },
        pictures,
        queue: true,
        ..Written::default()
    };
    if unknown > 0 {
        add_left_out(&mut written, unknown);
    }
    Ok(written)
}

fn not_in_the_library(files: usize) -> String {
    match files {
        1 => "1 file is not in the library yet, so it was left as it was.".to_owned(),
        count => {
            format!("{count} files are not in the library yet, so they were left as they were.")
        }
    }
}

fn add_left_out(written: &mut Written, files: usize) {
    written.message = format!("{} {}", written.message, not_in_the_library(files))
        .trim_start()
        .to_owned();
}
