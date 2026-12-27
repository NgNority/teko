//! Threads that make and read thumbnails, so that the UI thread never does.
//!
//! The thumbnails the grid wants to show come first. With nothing wanted, the
//! threads work through the whole folder, so that every file gets a thumbnail
//! in the cache.

use std::collections::HashSet;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage};
use image::DynamicImage;

use crate::cache::{Cache, Stamp};
use crate::thumbnail::{self, Gate};

/// How often the window is redrawn to show progress through the folder.
const PROGRESS_REPAINT: Duration = Duration::from_millis(250);

/// A picture the grid wants.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub index: usize,
    /// The longest side the picture should have, in pixels.
    pub size: u32,
}

/// The answer to a [`Request`].
pub struct Loaded {
    pub index: usize,
    pub size: u32,
    /// `None` if the file cannot be read as an image.
    pub picture: Option<ColorImage>,
}

/// How far the pass over the folder has got. Each file is counted once.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    pub total: usize,
    pub made: usize,
    /// Found in the cache, so not made again.
    pub reused: usize,
    pub failed: usize,
    /// From the start until every file had been counted.
    pub finished_after: Option<Duration>,
}

impl Progress {
    pub fn ready(&self) -> usize {
        self.made + self.reused + self.failed
    }
}

#[derive(Clone, Copy)]
enum Outcome {
    Made,
    Reused,
    Failed,
}

enum Job {
    /// Read or make a thumbnail and hand its pixels back.
    Show(Request),
    /// Make sure the cache has a thumbnail.
    Prepare(usize),
}

impl Job {
    fn index(&self) -> usize {
        match *self {
            Self::Show(request) => request.index,
            Self::Prepare(index) => index,
        }
    }
}

struct State {
    /// The most urgent first.
    wanted: Vec<Request>,
    /// Files that a thread is working on, or whose picture has not been
    /// collected yet.
    claimed: HashSet<usize>,
    done: Vec<Loaded>,
    /// The next file for the pass over the folder.
    next: usize,
    counted: Vec<bool>,
    progress: Progress,
    closed: bool,
}

struct Shared {
    files: Arc<[PathBuf]>,
    cache: Option<Cache>,
    memory: Gate,
    state: Mutex<State>,
    work: Condvar,
    started: Instant,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        // The lock is never held while decoding, so the state stays usable.
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

pub struct Loader {
    shared: Arc<Shared>,
}

impl Loader {
    /// Starts the threads. Without a cache folder, thumbnails are only made
    /// for what is shown. `ctx` is redrawn when there is something new.
    pub fn start(files: Arc<[PathBuf]>, cache: Option<PathBuf>, ctx: egui::Context) -> Self {
        let cores = thread::available_parallelism().map_or(4, usize::from);
        // Leave a core for drawing.
        Self::with_threads(files, cache, ctx, cores.saturating_sub(1).max(2))
    }

    fn with_threads(
        files: Arc<[PathBuf]>,
        cache: Option<PathBuf>,
        ctx: egui::Context,
        threads: usize,
    ) -> Self {
        let total = if cache.is_some() { files.len() } else { 0 };
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                wanted: Vec::new(),
                claimed: HashSet::new(),
                done: Vec::new(),
                next: 0,
                counted: vec![false; total],
                progress: Progress {
                    total,
                    ..Progress::default()
                },
                closed: false,
            }),
            cache: cache.map(Cache::new),
            files,
            memory: Gate::default(),
            work: Condvar::new(),
            started: Instant::now(),
        });
        for number in 0..threads {
            let shared = Arc::clone(&shared);
            let ctx = ctx.clone();
            // One thread never starts on the pass over the folder, so that
            // what is on screen does not wait behind a large original.
            let passes = number > 0 || threads == 1;
            thread::Builder::new()
                .name(format!("thumbnails {number}"))
                .spawn(move || run(&shared, &ctx, passes))
                .expect("the system can start a thread");
        }
        Self { shared }
    }

    /// Replaces what the grid wants, the most urgent first.
    pub fn want(&self, wanted: Vec<Request>) {
        let any = !wanted.is_empty();
        self.shared.state().wanted = wanted;
        if any {
            self.shared.work.notify_all();
        }
    }

    /// The pictures finished since the last call.
    pub fn collect(&self) -> Vec<Loaded> {
        let mut state = self.shared.state();
        let done = std::mem::take(&mut state.done);
        for loaded in &done {
            state.claimed.remove(&loaded.index);
        }
        done
    }

    pub fn progress(&self) -> Progress {
        self.shared.state().progress
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        // The threads finish what they are doing and stop. An entry is renamed
        // into place, so a process that exits first leaves no half of one.
        self.shared.state().closed = true;
        self.shared.work.notify_all();
    }
}

/// Waits for the next job. `None` once the loader has been dropped.
fn next_job(shared: &Shared, passes: bool) -> Option<Job> {
    let mut state = shared.state();
    loop {
        if state.closed {
            return None;
        }
        let State {
            wanted,
            claimed,
            next,
            counted,
            ..
        } = &mut *state;
        if let Some(position) = wanted
            .iter()
            .position(|request| !claimed.contains(&request.index))
        {
            let request = wanted.remove(position);
            claimed.insert(request.index);
            return Some(Job::Show(request));
        }
        if passes {
            while *next < counted.len() {
                let index = *next;
                *next += 1;
                if !counted[index] && claimed.insert(index) {
                    return Some(Job::Prepare(index));
                }
            }
        }
        state = shared
            .work
            .wait(state)
            .unwrap_or_else(|poison| poison.into_inner());
    }
}

fn run(shared: &Shared, ctx: &egui::Context, passes: bool) {
    while let Some(job) = next_job(shared, passes) {
        let index = job.index();
        // A decoder that panics on a damaged file must not take the thread
        // with it.
        let result = panic::catch_unwind(AssertUnwindSafe(|| match job {
            Job::Show(request) => {
                let (outcome, thumbnail) = load(shared, index);
                let picture = thumbnail
                    .and_then(|thumbnail| thumbnail::shrink(thumbnail, request.size).ok())
                    .map(|thumbnail| color_image(&thumbnail));
                (outcome, Some(picture))
            }
            Job::Prepare(_) => (prepare(shared, index), None),
        }));
        let (outcome, picture) = result.unwrap_or_else(|_| {
            let picture = matches!(job, Job::Show(_)).then_some(None);
            (Outcome::Failed, picture)
        });

        let mut state = shared.state();
        count(&mut state, shared.started, index, outcome);
        match (job, picture) {
            (Job::Show(request), Some(picture)) => {
                state.done.push(Loaded {
                    index,
                    size: request.size,
                    picture,
                });
                drop(state);
                ctx.request_repaint();
            }
            _ => {
                state.claimed.remove(&index);
                let finished = state.progress.ready() == state.progress.total;
                // The file may be wanted by now.
                let wanted = !state.wanted.is_empty();
                drop(state);
                if wanted {
                    shared.work.notify_all();
                }
                if finished {
                    ctx.request_repaint();
                } else {
                    ctx.request_repaint_after(PROGRESS_REPAINT);
                }
            }
        }
    }
}

fn count(state: &mut State, started: Instant, index: usize, outcome: Outcome) {
    let Some(counted) = state.counted.get_mut(index) else {
        return;
    };
    if std::mem::replace(counted, true) {
        return;
    }
    let progress = &mut state.progress;
    match outcome {
        Outcome::Made => progress.made += 1,
        Outcome::Reused => progress.reused += 1,
        Outcome::Failed => progress.failed += 1,
    }
    if progress.ready() == progress.total {
        progress.finished_after = Some(started.elapsed());
    }
}

/// The thumbnail of a file, from the cache if it can be.
fn load(shared: &Shared, index: usize) -> (Outcome, Option<DynamicImage>) {
    let path = &shared.files[index];
    // Taken before the file is read, so that a change during the read is
    // noticed the next time.
    let Ok(stamp) = Stamp::of(path) else {
        return (Outcome::Failed, None);
    };
    if let Some(cache) = &shared.cache
        && let Some(thumbnail) = cache.load(path, stamp)
    {
        return (Outcome::Reused, Some(thumbnail));
    }
    match make_and_store(shared, index, stamp) {
        Some(thumbnail) => (Outcome::Made, Some(thumbnail)),
        None => (Outcome::Failed, None),
    }
}

fn prepare(shared: &Shared, index: usize) -> Outcome {
    let path = &shared.files[index];
    let Ok(stamp) = Stamp::of(path) else {
        return Outcome::Failed;
    };
    if let Some(cache) = &shared.cache
        && cache.holds(path, stamp)
    {
        return Outcome::Reused;
    }
    match make_and_store(shared, index, stamp) {
        Some(_) => Outcome::Made,
        None => Outcome::Failed,
    }
}

fn make_and_store(shared: &Shared, index: usize, stamp: Stamp) -> Option<DynamicImage> {
    let path = &shared.files[index];
    let thumbnail = match thumbnail::make(path, &shared.memory) {
        Ok(thumbnail) => thumbnail,
        Err(error) => {
            eprintln!("no thumbnail for {}: {error}", path.display());
            return None;
        }
    };
    if let Some(cache) = &shared.cache
        && let Err(error) = cache.store(path, stamp, &thumbnail)
    {
        // It can still be shown, and will be made again next time.
        eprintln!(
            "could not cache the thumbnail of {}: {error}",
            path.display()
        );
    }
    Some(thumbnail)
}

/// Converted here because it is work for every pixel.
fn color_image(image: &DynamicImage) -> ColorImage {
    let size = [image.width() as usize, image.height() as usize];
    match image {
        DynamicImage::ImageRgb8(rgb) => ColorImage::from_rgb(size, rgb.as_raw()),
        other => ColorImage::from_rgba_unmultiplied(size, other.to_rgba8().as_raw()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use image::{Rgb, RgbImage};

    use super::*;
    use crate::testing::TempDir;

    fn library(dir: &TempDir, count: usize) -> Arc<[PathBuf]> {
        (0..count)
            .map(|i| {
                let path = dir.path().join(format!("{i:02}.png"));
                RgbImage::from_pixel(600, 300, Rgb([i as u8 * 20, 0, 0]))
                    .save(&path)
                    .unwrap();
                path
            })
            .collect()
    }

    fn start(dir: &TempDir, files: &Arc<[PathBuf]>) -> Loader {
        let cache = Some(dir.path().join("cache"));
        Loader::with_threads(Arc::clone(files), cache, egui::Context::default(), 3)
    }

    fn wait_for<T>(mut ready: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(value) = ready() {
                return value;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn finished(loader: &Loader) -> Progress {
        wait_for(|| Some(loader.progress()).filter(|p| p.finished_after.is_some()))
    }

    fn counts(progress: Progress) -> [usize; 3] {
        [progress.made, progress.reused, progress.failed]
    }

    #[test]
    fn every_file_gets_a_thumbnail_once() {
        let dir = TempDir::new("loader");
        let files = library(&dir, 8);
        let originals: Vec<_> = files.iter().map(|path| fs::read(path).unwrap()).collect();

        assert_eq!(counts(finished(&start(&dir, &files))), [8, 0, 0]);
        // Opened again, nothing is made.
        assert_eq!(counts(finished(&start(&dir, &files))), [0, 8, 0]);

        // Only the file that changed is made again.
        RgbImage::from_pixel(300, 600, Rgb([0, 9, 0]))
            .save(&files[3])
            .unwrap();
        assert_eq!(counts(finished(&start(&dir, &files))), [1, 7, 0]);

        for (number, (path, original)) in files.iter().zip(originals).enumerate() {
            assert!(number == 3 || fs::read(path).unwrap() == original);
        }
    }

    #[test]
    fn wanted_pictures_come_back_at_the_size_asked_for() {
        let dir = TempDir::new("wanted");
        let files = library(&dir, 4);
        fs::write(&files[2], b"broken").unwrap();
        let loader = start(&dir, &files);
        loader.want(vec![
            Request { index: 3, size: 64 },
            Request {
                index: 2,
                size: 256,
            },
        ]);
        let mut loaded = Vec::new();
        wait_for(|| {
            loaded.extend(loader.collect());
            (loaded.len() == 2).then_some(())
        });
        loaded.sort_by_key(|loaded| loaded.index);
        assert!(loaded[0].picture.is_none());
        assert_eq!(loaded[1].picture.as_ref().unwrap().resolution(), [64, 32]);
        assert_eq!(counts(finished(&loader)), [3, 0, 1]);
    }

    #[test]
    fn without_a_cache_only_what_is_wanted_is_made() {
        let dir = TempDir::new("no-cache");
        let files = library(&dir, 3);
        let loader = Loader::with_threads(files, None, egui::Context::default(), 2);
        loader.want(vec![Request {
            index: 1,
            size: 256,
        }]);
        let loaded = wait_for(|| loader.collect().pop());
        assert_eq!(loaded.picture.unwrap().resolution(), [256, 128]);
        assert_eq!(loader.progress(), Progress::default());
    }
}
