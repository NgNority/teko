//! Threads that make and read thumbnails and GIF previews, so that the UI
//! thread never does.
//!
//! The thumbnails the grid wants to show come first, then the previews of the
//! GIFs that have been on screen. With neither, the threads work through the
//! whole folder, so that every file gets a thumbnail in the cache, and after
//! that every GIF a preview.

use std::collections::{HashSet, VecDeque};
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage};
use image::DynamicImage;

use crate::cache::{Cache, Stamp};
use crate::preview;
use crate::thumbnail::{self, Gate};

/// How often the window is redrawn to show progress through the folder.
const PROGRESS_REPAINT: Duration = Duration::from_millis(250);
/// The longest that closing waits for previews being made to stop.
const CLOSING: Duration = Duration::from_secs(2);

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

/// How far the work through the folder has got, for thumbnails or for
/// previews. Each file is counted once.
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

    fn add(&mut self, outcome: Outcome, started: Instant) {
        match outcome {
            Outcome::Made => self.made += 1,
            Outcome::Reused => self.reused += 1,
            Outcome::Failed => self.failed += 1,
        }
        if self.ready() == self.total {
            self.finished_after = Some(started.elapsed());
        }
    }
}

#[derive(Clone, Copy)]
enum Outcome {
    Made,
    Reused,
    Failed,
}

#[derive(Clone, Copy)]
struct Animate {
    index: usize,
    /// The frame cap to make the preview with.
    fps: u8,
    /// Which choice of cap this is for. See [`State::generation`].
    generation: u64,
}

enum Job {
    /// Read or make a thumbnail and hand its pixels back.
    Show(Request),
    /// Make sure the cache has a thumbnail.
    Prepare(usize),
    /// Make sure the cache has a preview of a GIF. This does not claim the
    /// file, so that its thumbnail is not kept waiting.
    Animate(Animate),
}

impl Job {
    fn index(&self) -> usize {
        match *self {
            Self::Show(request) => request.index,
            Self::Prepare(index) | Self::Animate(Animate { index, .. }) => index,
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
    /// The frame cap of previews.
    fps: u8,
    /// Counts the changes of the cap, so that work for an old one is dropped.
    generation: u64,
    /// GIFs whose preview no thread has started on.
    unanimated: HashSet<usize>,
    /// GIFs waiting to play on screen, whose previews come before all others.
    urgent: VecDeque<usize>,
    /// GIFs that have been on screen, the latest first.
    soon: VecDeque<usize>,
    /// All GIFs, in the order of the folder.
    later: VecDeque<usize>,
    /// Previews being made.
    animating: usize,
    previews: Progress,
    /// When the work on previews began.
    previews_started: Instant,
    closed: bool,
}

struct Shared {
    files: Arc<[PathBuf]>,
    cache: Option<Cache>,
    memory: Gate,
    state: Mutex<State>,
    work: Condvar,
    /// All GIFs, in the order of the folder.
    gifs: Vec<usize>,
    /// Changes to tell previews being made to stop: when the cap changes, and
    /// on closing.
    stop: AtomicU64,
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
    pub fn start(
        files: Arc<[PathBuf]>,
        cache: Option<PathBuf>,
        fps: u8,
        ctx: egui::Context,
    ) -> Self {
        let cores = thread::available_parallelism().map_or(4, usize::from);
        // Leave a core for drawing.
        Self::with_threads(files, cache, fps, ctx, cores.saturating_sub(1).max(2))
    }

    fn with_threads(
        files: Arc<[PathBuf]>,
        cache: Option<PathBuf>,
        fps: u8,
        ctx: egui::Context,
        threads: usize,
    ) -> Self {
        let total = if cache.is_some() { files.len() } else { 0 };
        let gifs: Vec<usize> = (0..total)
            .filter(|&index| preview::may_move(&files[index]))
            .collect();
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
                fps,
                generation: 0,
                unanimated: gifs.iter().copied().collect(),
                urgent: VecDeque::new(),
                soon: VecDeque::new(),
                previews: Progress {
                    total: gifs.len(),
                    ..Progress::default()
                },
                later: gifs.iter().copied().collect(),
                previews_started: Instant::now(),
                animating: 0,
                closed: false,
            }),
            cache: cache.map(Cache::new),
            files,
            memory: Gate::default(),
            work: Condvar::new(),
            gifs,
            stop: AtomicU64::new(0),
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

    /// Replaces the GIFs on screen that cannot play for want of a preview.
    pub fn want_previews(&self, indices: &[usize]) {
        self.shared.state().urgent = indices.iter().copied().collect();
        if !indices.is_empty() {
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

    pub fn previews(&self) -> Progress {
        self.shared.state().previews
    }

    /// Changes the frame cap of previews. Those made with another are made
    /// again.
    pub fn set_preview_fps(&self, fps: u8) {
        let mut state = self.shared.state();
        if state.fps == fps {
            return;
        }
        state.fps = fps;
        state.generation += 1;
        self.shared.stop.fetch_add(1, Ordering::Relaxed);
        state.unanimated = self.shared.gifs.iter().copied().collect();
        state.later = self.shared.gifs.iter().copied().collect();
        state.soon.clear();
        state.previews = Progress {
            total: self.shared.gifs.len(),
            ..Progress::default()
        };
        state.previews_started = Instant::now();
        drop(state);
        self.shared.work.notify_all();
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        // The threads finish what they are doing and stop. An entry is renamed
        // into place, so a process that exits first leaves no half of one.
        let mut state = self.shared.state();
        state.closed = true;
        self.shared.stop.fetch_add(1, Ordering::Relaxed);
        self.shared.work.notify_all();
        // A preview takes long enough to make that closing the app would often
        // leave half of one behind, so wait for them to stop and tidy up.
        let _ = self
            .shared
            .work
            .wait_timeout_while(state, CLOSING, |state| state.animating > 0);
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
            unanimated,
            urgent,
            soon,
            later,
            animating,
            fps,
            generation,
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
            let mut animate = |index| {
                *animating += 1;
                Job::Animate(Animate {
                    index,
                    fps: *fps,
                    generation: *generation,
                })
            };
            let next_urgent = first_of(urgent, unanimated);
            if let Some(index) = next_urgent.or_else(|| first_of(soon, unanimated)) {
                return Some(animate(index));
            }
            while *next < counted.len() {
                let index = *next;
                *next += 1;
                if !counted[index] && claimed.insert(index) {
                    return Some(Job::Prepare(index));
                }
            }
            if let Some(index) = first_of(later, unanimated) {
                return Some(animate(index));
            }
        }
        state = shared
            .work
            .wait(state)
            .unwrap_or_else(|poison| poison.into_inner());
    }
}

/// Takes from `queue` the first GIF that still waits for its preview.
fn first_of(queue: &mut VecDeque<usize>, unanimated: &mut HashSet<usize>) -> Option<usize> {
    std::iter::from_fn(|| queue.pop_front()).find(|index| unanimated.remove(index))
}

fn run(shared: &Shared, ctx: &egui::Context, passes: bool) {
    while let Some(job) = next_job(shared, passes) {
        let index = job.index();
        if let Job::Animate(job) = job {
            run_preview(shared, ctx, job);
            continue;
        }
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
            Job::Animate(_) => unreachable!("handled above"),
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
                if state.unanimated.contains(&index) {
                    state.soon.push_front(index);
                    shared.work.notify_all();
                }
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
    if !std::mem::replace(counted, true) {
        state.progress.add(outcome, started);
    }
}

fn run_preview(shared: &Shared, ctx: &egui::Context, job: Animate) {
    let outcome =
        panic::catch_unwind(AssertUnwindSafe(|| animate(shared, job))).unwrap_or(Outcome::Failed);
    let mut state = shared.state();
    state.animating -= 1;
    if !state.closed && state.generation == job.generation {
        let started = state.previews_started;
        state.previews.add(outcome, started);
    }
    let finished = state.previews.ready() == state.previews.total;
    drop(state);
    // Closing waits for this.
    shared.work.notify_all();
    if finished {
        ctx.request_repaint();
    } else {
        ctx.request_repaint_after(PROGRESS_REPAINT);
    }
}

fn animate(shared: &Shared, job: Animate) -> Outcome {
    let path = &shared.files[job.index];
    let (Some(cache), Ok(stamp)) = (&shared.cache, Stamp::of(path)) else {
        return Outcome::Failed;
    };
    if cache.holds_preview(path, stamp, job.fps) {
        return Outcome::Reused;
    }
    // The count of stops goes up once for each change of the cap.
    let stop = || shared.stop.load(Ordering::Relaxed) != job.generation;
    let made = cache.store_preview(path, stamp, job.fps, |out| {
        preview::make(path, &shared.memory, job.fps, &stop, out)
    });
    match made {
        Ok(()) => Outcome::Made,
        Err(error) => {
            if !stop() {
                eprintln!("no preview of {}: {error}", path.display());
            }
            Outcome::Failed
        }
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

/// Converted off the UI thread because it is work for every pixel.
pub fn color_image(image: &DynamicImage) -> ColorImage {
    let size = [image.width() as usize, image.height() as usize];
    match image {
        DynamicImage::ImageRgb8(rgb) => ColorImage::from_rgb(size, rgb.as_raw()),
        other => ColorImage::from_rgba_unmultiplied(size, other.to_rgba8().as_raw()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use image::codecs::gif::GifEncoder;
    use image::{Frame, Rgb, RgbImage, Rgba, RgbaImage};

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
        Loader::with_threads(Arc::clone(files), cache, 20, egui::Context::default(), 3)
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
        let loader = Loader::with_threads(files, None, 20, egui::Context::default(), 2);
        loader.want(vec![Request {
            index: 1,
            size: 256,
        }]);
        let loaded = wait_for(|| loader.collect().pop());
        assert_eq!(loaded.picture.unwrap().resolution(), [256, 128]);
        assert_eq!(loader.progress(), Progress::default());
    }

    #[test]
    fn every_gif_gets_a_preview_once() {
        let dir = TempDir::new("previews");
        let mut files = library(&dir, 2).to_vec();
        for name in ["a.gif", "b.GIF", "broken.gif"] {
            let path = dir.path().join(name);
            let mut data = Vec::new();
            if name != "broken.gif" {
                let mut encoder = GifEncoder::new(&mut data);
                for red in [0, 200] {
                    let picture = RgbaImage::from_pixel(32, 16, Rgba([red, 0, 0, 255]));
                    encoder.encode_frame(Frame::new(picture)).unwrap();
                }
            }
            fs::write(&path, data).unwrap();
            files.push(path);
        }
        let files: Arc<[PathBuf]> = files.into();
        let previews = |loader: &Loader| {
            wait_for(|| Some(loader.previews()).filter(|p| p.finished_after.is_some()))
        };

        let loader = start(&dir, &files);
        // One on screen, which is made ahead of the folder.
        loader.want(vec![Request { index: 3, size: 64 }]);
        assert_eq!(counts(previews(&loader)), [2, 0, 1]);
        assert_eq!(counts(finished(&loader)), [4, 0, 1]);
        drop(loader);

        assert_eq!(counts(previews(&start(&dir, &files))), [0, 2, 1]);

        // Thumbnails kept from before there were previews do not stop them
        // from being made.
        let cache = Cache::new(dir.path().join("cache"));
        let stamp = Stamp::of(&files[2]).unwrap();
        let entry = cache
            .preview(&files[2], stamp, 20)
            .map(|reader| reader.frames);
        assert_eq!(entry, Some(2));
        for folder in fs::read_dir(dir.path().join("cache")).unwrap() {
            for file in fs::read_dir(folder.unwrap().path()).unwrap() {
                let path = file.unwrap().path();
                if path.extension().is_some() {
                    fs::remove_file(path).unwrap();
                }
            }
        }
        let loader = start(&dir, &files);
        assert_eq!(counts(previews(&loader)), [2, 0, 1]);
        assert_eq!(counts(finished(&loader)), [0, 4, 1]);

        // Another cap makes them all again, without opening the folder again.
        loader.set_preview_fps(5);
        assert_eq!(counts(previews(&loader)), [2, 0, 1]);
        assert!(cache.preview(&files[2], stamp, 5).is_some());
        assert!(cache.preview(&files[2], stamp, 20).is_none());
        drop(loader);
        // The next start with the same cap reuses them.
        let loader = Loader::with_threads(
            Arc::clone(&files),
            Some(dir.path().join("cache")),
            5,
            egui::Context::default(),
            3,
        );
        assert_eq!(counts(previews(&loader)), [0, 2, 1]);
    }

    #[test]
    fn closing_part_way_through_a_preview_leaves_nothing_behind() {
        let dir = TempDir::new("closing");
        let path = dir.path().join("long.gif");
        let palette: Vec<u8> = (0..=255).flat_map(|i| [i, 255 - i, 0]).collect();
        let file = fs::File::create(&path).unwrap();
        let mut encoder = gif::Encoder::new(file, 256, 256, &palette).unwrap();
        // Long enough that it cannot be done before it is stopped.
        for number in 0..200u32 {
            let pixels: Vec<u8> = (0..256 * 256).map(|i| (i + number) as u8).collect();
            encoder
                .write_frame(&gif::Frame {
                    width: 256,
                    height: 256,
                    delay: 10,
                    buffer: pixels.into(),
                    ..gif::Frame::default()
                })
                .unwrap();
        }
        drop(encoder);
        let files: Arc<[PathBuf]> = vec![path].into();
        let files_left = || {
            let mut left = Vec::new();
            for folder in fs::read_dir(dir.path().join("cache")).into_iter().flatten() {
                for file in fs::read_dir(folder.unwrap().path()).unwrap() {
                    left.push(file.unwrap().path());
                }
            }
            left
        };

        let loader = start(&dir, &files);
        let part = |path: &PathBuf| path.extension().is_some_and(|e| e == "part");
        wait_for(|| files_left().iter().any(part).then_some(()));
        drop(loader);
        // Only the thumbnail, which has no extension.
        let left = files_left();
        assert!(
            left.iter().all(|path| path.extension().is_none()),
            "{left:?}"
        );
    }
}
