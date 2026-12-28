//! Searches the library on a thread of its own, so that the window never waits
//! for it.
//!
//! The thread holds the [`Index`]. Whatever changes the library says so through
//! [`Changes`], and the search on screen and the tags suggested follow.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::panic::resume_unwind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use crate::indexer::Listing;
use crate::library::{Library, PictureId};
use crate::priority;
use crate::search::{Context, Counted, Index, Problem, Vocabulary, order_terms};

/// With more pictures than this changed at once, and they are a good part of
/// the library, the index is built anew.
const MANY: usize = 20_000;

/// Where to say that records of the library changed. Everything that writes to
/// the library calls this once the change is made. Cheap to clone, and can be
/// used from any thread. Calls that arrive close together are taken as one.
#[derive(Clone, Debug)]
pub struct Changes(Sender<Command>);

impl Changes {
    /// These pictures are new, or their tags, rating, stars, favorite or files
    /// changed. Tags made for them are picked up too.
    pub fn pictures(&self, pictures: Vec<PictureId>) {
        if !pictures.is_empty() {
            self.send(Command::Pictures(pictures));
        }
    }

    /// Tags were renamed, deleted or moved to another category, or aliases or
    /// implications changed. After a merge, also call [`Self::pictures`] with
    /// those that were retagged.
    pub fn tags(&self) {
        self.send(Command::Tags);
    }

    /// The user changed the tags themselves, such as by merging two, and these
    /// pictures' tags with them. Unlike after other changes, the search on
    /// screen then shows exactly what it finds, and keeps nothing that has
    /// stopped matching.
    pub fn managed(&self, pictures: Vec<PictureId>) {
        self.send(Command::Managed(pictures));
    }

    /// Folders were moved or removed, or files are now recorded under other
    /// folders.
    pub fn files(&self) {
        self.send(Command::Files);
    }

    /// For when nothing searches.
    #[cfg(test)]
    pub fn none() -> Self {
        Self(mpsc::channel().0)
    }

    fn send(&self, command: Command) {
        // The thread is only gone when the app is closing.
        let _ = self.0.send(command);
    }
}

#[derive(Debug)]
enum Command {
    Listing(Arc<Listing>),
    Pictures(Vec<PictureId>),
    Tags,
    Managed(Vec<PictureId>),
    Files,
    Search(Option<Query>),
    /// Stops the thread.
    Close,
}

#[derive(Clone, Debug)]
pub struct Query {
    /// A different number is a new search, which gets all it finds afresh. A
    /// search run again because the library changed keeps what it showed.
    pub number: u64,
    pub text: String,
    /// For `order:random`.
    pub seed: u64,
}

/// What a search found among the files of one listing.
#[derive(Debug)]
pub struct Found {
    pub number: u64,
    pub listing: Arc<Listing>,
    /// On mistakes in the text, what is wrong with it.
    pub results: Result<Results, Vec<Problem>>,
}

#[derive(Clone, Debug)]
pub struct Results {
    /// The place in the listing of each file found, in the order to show them.
    pub order: Arc<[u32]>,
    /// Their paths, in the same order.
    pub files: Arc<[PathBuf]>,
    /// The most common tags among them.
    pub tags: Arc<[Counted]>,
    /// Searching again would show something else: what is shown is kept as it
    /// was through changes to the library, so that a picture does not vanish
    /// while it is being tagged.
    pub stale: bool,
}

impl Results {
    /// The place in the grid of each of the `files` of the listing that is
    /// shown.
    pub fn places(&self, files: usize) -> Vec<Option<usize>> {
        let mut places = vec![None; files];
        for (place, &file) in self.order.iter().enumerate() {
            places[file as usize] = Some(place);
        }
        places
    }

    /// The same files in another listing, `files`, without those that are not
    /// in it. `moved` says where each is in it.
    pub fn moved(&self, files: &[PathBuf], moved: impl Fn(usize) -> Option<usize>) -> Self {
        let order: Vec<u32> = self
            .order
            .iter()
            .filter_map(|&file| Some(moved(file as usize)? as u32))
            .collect();
        let shown = order
            .iter()
            .map(|&file| files[file as usize].clone())
            .collect();
        Self {
            order: order.into(),
            files: shown,
            tags: Arc::clone(&self.tags),
            stale: self.stale,
        }
    }
}

#[derive(Default)]
struct Shared {
    found: Mutex<Option<Found>>,
    vocabulary: Mutex<Arc<Vocabulary>>,
    failed: Mutex<Option<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Only ever replaced whole, so it stays usable.
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

pub struct Searcher {
    commands: Sender<Command>,
    shared: Arc<Shared>,
}

impl Searcher {
    /// Searches the library in `file`, which is not opened before the first
    /// [`Self::listing`]: by then it has been made and upgraded. `wake` is
    /// called when there is something new.
    pub fn start(file: PathBuf, wake: impl Fn() + Send + 'static) -> Self {
        let (commands, received) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let theirs = Arc::clone(&shared);
        thread::Builder::new()
            .name("search".to_owned())
            .spawn(move || run(file, &theirs, &received, &wake))
            .expect("the system can start a thread");
        Self { commands, shared }
    }

    pub fn changes(&self) -> Changes {
        Changes(self.commands.clone())
    }

    /// The files the grid can show. Results are places among these.
    pub fn listing(&self, listing: Arc<Listing>) {
        self.send(Command::Listing(listing));
    }

    /// Runs this search, and again whenever the library changes. `None` stops.
    pub fn search(&self, query: Option<Query>) {
        self.send(Command::Search(query));
    }

    /// The newest answer since the last call.
    pub fn take_found(&self) -> Option<Found> {
        lock(&self.shared.found).take()
    }

    /// The tags to suggest.
    pub fn vocabulary(&self) -> Arc<Vocabulary> {
        Arc::clone(&lock(&self.shared.vocabulary))
    }

    /// Why nothing can be searched.
    pub fn failed(&self) -> Option<String> {
        lock(&self.shared.failed).clone()
    }

    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

impl Drop for Searcher {
    fn drop(&mut self) {
        // Others may still hold a `Changes`, so the channel stays open.
        self.send(Command::Close);
    }
}

fn run(file: PathBuf, shared: &Shared, commands: &Receiver<Command>, wake: &dyn Fn()) {
    priority::user_is_waiting();
    let mut worker = Worker::new(file);
    while let Ok(first) = commands.recv() {
        // All that is waiting, so that only the newest search is run.
        let batch = std::iter::once(first).chain(commands.try_iter());
        let Some(news) = worker.take(batch) else {
            break;
        };
        match worker.act(news) {
            Ok((vocabulary, found)) => {
                let new = vocabulary.is_some() || found.is_some();
                if let Some(vocabulary) = vocabulary {
                    *lock(&shared.vocabulary) = Arc::new(vocabulary);
                }
                if let Some(found) = found {
                    *lock(&shared.found) = Some(found);
                }
                *lock(&shared.failed) = None;
                if new {
                    wake();
                }
            }
            Err(error) => {
                eprintln!("could not read the library for searching: {error}");
                *lock(&shared.failed) = Some(error.to_string());
                wake();
            }
        }
        // After what was asked for has been answered.
        worker.prepare();
    }
}

/// What came in since the thread last looked.
#[derive(Default)]
struct News {
    listing: bool,
    search: bool,
    tags: bool,
    /// The user changed them.
    managed: bool,
    files: bool,
    pictures: Vec<PictureId>,
}

/// A file's place in a listing, and the picture in it.
type Shown = (u32, PictureId);

struct Worker {
    file: PathBuf,
    index: Option<(Library, Index)>,
    listing: Option<Arc<Listing>>,
    /// Where each file is in the listing.
    places: Option<Places>,
    /// Where each picture is in the listing, as far as that is worked out.
    found: HashMap<PictureId, Option<u32>>,
    /// Whether that is every picture.
    ready: bool,
    query: Option<Query>,
    /// What the search on screen last showed: its number, and the files.
    shown: Option<(u64, Arc<Listing>, Vec<Shown>)>,
}

impl Worker {
    fn new(file: PathBuf) -> Self {
        Self {
            file,
            index: None,
            listing: None,
            places: None,
            found: HashMap::new(),
            ready: false,
            query: None,
            shown: None,
        }
    }

    /// `None` if the thread is to stop.
    fn take(&mut self, commands: impl Iterator<Item = Command>) -> Option<News> {
        let mut news = News::default();
        for command in commands {
            match command {
                Command::Listing(listing) => {
                    self.listing = Some(listing);
                    self.places = None;
                    self.forget();
                    news.listing = true;
                }
                Command::Pictures(pictures) => news.pictures.extend(pictures),
                Command::Tags => news.tags = true,
                Command::Managed(pictures) => {
                    news.tags = true;
                    news.managed = true;
                    news.pictures.extend(pictures);
                }
                Command::Files => news.files = true,
                Command::Search(query) => {
                    news.search = query.is_some();
                    self.query = query;
                }
                Command::Close => return None,
            }
        }
        Some(news)
    }

    /// Brings the index up to date and searches. Returns the tags if they may
    /// have changed, and what was found if that may have.
    fn act(
        &mut self,
        mut news: News,
    ) -> crate::library::Result<(Option<Vocabulary>, Option<Found>)> {
        let Some(listing) = self.listing.clone() else {
            return Ok((None, None));
        };
        let changed = match &mut self.index {
            None => {
                let library = Library::open(&self.file)?;
                // The first search needs to know where each file is, which is
                // worked out at the same time, so that neither waits for it.
                let (index, places) = thread::scope(|scope| {
                    let places = scope.spawn(|| {
                        priority::user_is_waiting();
                        places(&listing)
                    });
                    let index = Index::build(&library);
                    let places = places.join().unwrap_or_else(|panic| resume_unwind(panic));
                    (index, places)
                });
                self.index = Some((library, index?));
                self.places = Some(places);
                // Before anything is said to be ready, so that the first
                // search is as quick as those after it.
                self.prepare();
                true
            }
            Some((library, index)) => {
                // Tags first: a deleted tag's number must be given up before a
                // new tag can have it.
                if news.tags {
                    index.refresh_tags(library)?;
                }
                if news.files {
                    index.refresh_files(library)?;
                }
                news.pictures.sort_unstable();
                news.pictures.dedup();
                if news.pictures.len() > MANY.max(index.len() / 5) {
                    // As after importing a library: reading it all again is
                    // much quicker than one picture at a time.
                    *index = Index::build(library)?;
                    news.files = true;
                } else if !news.pictures.is_empty() {
                    index.refresh(library, &news.pictures)?;
                }
                news.tags || news.files || !news.pictures.is_empty()
            }
        };
        if news.files {
            self.forget();
        } else {
            // Only these can have other files than before.
            for picture in &news.pictures {
                self.ready &= self.found.remove(picture).is_none();
            }
        }
        if news.managed {
            self.shown = None;
        }
        let vocabulary = match &self.index {
            Some((_, index)) if changed => Some(index.vocabulary()),
            _ => None,
        };
        let again = changed || news.listing || news.search;
        let found = match self.query.clone() {
            Some(query) if again => Some(self.search(query, listing)),
            _ => None,
        };
        Ok((vocabulary, found))
    }

    /// Forgets where every picture is in the listing.
    fn forget(&mut self) {
        self.found.clear();
        self.ready = false;
    }

    /// Works out where every picture is in the listing, so that the next
    /// search does not have to. Done when there is nothing else to do.
    fn prepare(&mut self) {
        let (Some((_, index)), Some(listing), false) = (&self.index, &self.listing, self.ready)
        else {
            return;
        };
        let places = self.places.get_or_insert_with(|| places(listing));
        for picture in index.pictures() {
            self.found
                .entry(picture)
                .or_insert_with(|| place(index, places, picture));
        }
        self.ready = true;
    }

    fn search(&mut self, query: Query, listing: Arc<Listing>) -> Found {
        let number = query.number;
        let Some((_, index)) = &self.index else {
            unreachable!("built before searching");
        };
        let results = index
            .search(&query.text, &Context::now(query.seed))
            .map(|pictures| {
                let places = self.places.get_or_insert_with(|| places(&listing));
                let mut shown: Vec<Shown> = pictures
                    .into_iter()
                    .filter_map(|picture| {
                        let place = *self
                            .found
                            .entry(picture)
                            .or_insert_with(|| place(index, places, picture));
                        Some((place?, picture))
                    })
                    .collect();
                // Unless an order is asked for, the grid keeps its own.
                if order_terms(&query.text).is_empty() {
                    shown.sort_unstable();
                }
                let mut stale = false;
                if let Some((last, before, kept)) = &self.shown
                    && *last == number
                {
                    (shown, stale) = keep(before, kept, places, shown);
                }
                let order: Vec<u32> = shown.iter().map(|&(place, _)| place).collect();
                let tags = index.common_tags(shown.iter().map(|&(_, picture)| picture));
                self.shown = Some((number, Arc::clone(&listing), shown));
                let files = order
                    .iter()
                    .map(|&place| listing.files[place as usize].clone())
                    .collect();
                Results {
                    order: order.into(),
                    files,
                    tags: tags.into(),
                    stale,
                }
            });
        Found {
            number,
            listing,
            results,
        }
    }
}

/// Where each file is in a listing, by its path as written. That is many times
/// quicker than comparing paths part by part, and the listing and the index
/// write them the same way.
type Places = HashMap<OsString, u32>;

fn places(listing: &Listing) -> Places {
    let files = listing.files.iter().enumerate();
    files
        .map(|(place, file)| (file.clone().into_os_string(), place as u32))
        .collect()
}

/// Where a picture is in the listing, if it is.
fn place(index: &Index, places: &Places, picture: PictureId) -> Option<u32> {
    index
        .files(picture)
        .find_map(|file| places.get(file.as_os_str()).copied())
}

/// What was shown, as far as its files are still there, followed by what is
/// found now and was not shown. Also whether that differs from what is found
/// now.
fn keep(
    before: &Listing,
    shown: &[Shown],
    places: &Places,
    found: Vec<Shown>,
) -> (Vec<Shown>, bool) {
    // A file edited in place is another picture now.
    let now: HashMap<u32, PictureId> = found.iter().copied().collect();
    let mut order: Vec<Shown> = shown
        .iter()
        .filter_map(|&(place, picture)| {
            let file: &Path = &before.files[place as usize];
            let place = places.get(file.as_os_str()).copied()?;
            Some((place, now.get(&place).copied().unwrap_or(picture)))
        })
        .collect();
    let kept: HashSet<u32> = order.iter().map(|&(place, _)| place).collect();
    let new = found.iter().filter(|(place, _)| !kept.contains(place));
    order.extend(new);
    let places = |shown: &[Shown]| shown.iter().map(|&(place, _)| place).collect::<Vec<_>>();
    let stale = places(&order) != places(&found);
    (order, stale)
}

#[cfg(test)]
mod tests;
