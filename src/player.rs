//! Reads and decodes preview frames off the UI thread, a few ahead of what is
//! on screen.
//!
//! A [`Stream`] is one GIF that is playing. Dropping it stops the work on it.
//! The threads take turns over the streams that have room for another frame.

use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use eframe::egui::{self, Color32, ColorImage};

use crate::cache::{Cache, Parked, Stamp};
use crate::loader::color_image;
use crate::preview;
use crate::thumbnail::Result;

/// How many decoded frames each stream holds.
const AHEAD: usize = 3;
/// The shortest a frame stays. No preview asks for less, but a damaged one
/// must not make the UI thread spin.
const SHORTEST: Duration = Duration::from_millis(10);

/// What changes from one frame to the next.
pub struct Frame {
    /// Where `picture` goes, inside the whole picture of the stream.
    pub at: [usize; 2],
    pub picture: ColorImage,
    /// How long the whole picture then stays.
    pub duration: Duration,
}

/// What is known about a preview once its first frame is ready.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Width and height of the whole picture, as handed out.
    pub size: [usize; 2],
    /// Frames in one loop.
    pub frames: u32,
}

pub enum Next {
    Frame(Frame),
    NotYet,
    /// There is no preview of this file, or it cannot be read.
    Unavailable,
}

struct Source {
    reader: preview::Reader<Parked>,
    /// Each pixel handed out is the average of a square this long.
    factor: usize,
    /// The whole picture at the size of the preview. Empty if `factor` is 1,
    /// when nothing needs it.
    canvas: Vec<Color32>,
}

#[derive(Default)]
struct State {
    source: Option<Source>,
    ready: VecDeque<Frame>,
    shape: Option<Shape>,
    /// Waiting for a thread, or being worked on by one.
    queued: bool,
    failed: bool,
}

struct Track {
    index: usize,
    /// The frame cap the preview was made with.
    fps: u8,
    /// The longest side the picture should at least have, if it is that large.
    size: u32,
    closed: AtomicBool,
    state: Mutex<State>,
}

impl Track {
    fn state(&self) -> MutexGuard<'_, State> {
        // The lock is never held while decoding, so the state stays usable.
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

struct Jobs {
    /// Streams with room for a frame, the longest waiting first.
    waiting: VecDeque<Arc<Track>>,
    closed: bool,
}

struct Shared {
    files: Arc<[PathBuf]>,
    cache: Option<Cache>,
    jobs: Mutex<Jobs>,
    work: Condvar,
}

impl Shared {
    fn jobs(&self) -> MutexGuard<'_, Jobs> {
        self.jobs
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn enqueue(&self, track: Arc<Track>) {
        self.jobs().waiting.push_back(track);
        self.work.notify_one();
    }
}

/// The threads that decode. They stop when this is dropped.
pub struct Player {
    shared: Arc<Shared>,
}

impl Player {
    /// `ctx` is redrawn when a stream that had run out has a frame again.
    pub fn start(files: Arc<[PathBuf]>, cache: Option<PathBuf>, ctx: egui::Context) -> Self {
        let shared = Arc::new(Shared {
            files,
            cache: cache.map(Cache::new),
            jobs: Mutex::new(Jobs {
                waiting: VecDeque::new(),
                closed: false,
            }),
            work: Condvar::new(),
        });
        let cores = thread::available_parallelism().map_or(4, usize::from);
        for number in 0..(cores / 2).clamp(2, 4) {
            let shared = Arc::clone(&shared);
            let ctx = ctx.clone();
            thread::Builder::new()
                .name(format!("playback {number}"))
                .spawn(move || run(&shared, &ctx))
                .expect("the system can start a thread");
        }
        Self { shared }
    }

    /// Starts reading the preview of file `index` made with the frame cap
    /// `fps`, shrunk for cells that want pictures of `size`.
    pub fn open(&self, index: usize, fps: u8, size: u32) -> Stream {
        let track = Arc::new(Track {
            index,
            fps,
            size,
            closed: AtomicBool::new(false),
            state: Mutex::new(State {
                queued: true,
                ..State::default()
            }),
        });
        self.shared.enqueue(Arc::clone(&track));
        Stream {
            track,
            shared: Arc::clone(&self.shared),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let mut jobs = self.shared.jobs();
        jobs.closed = true;
        jobs.waiting.clear();
        drop(jobs);
        self.shared.work.notify_all();
    }
}

/// One GIF being played.
pub struct Stream {
    track: Arc<Track>,
    shared: Arc<Shared>,
}

impl Stream {
    /// `None` until the first frame is ready.
    pub fn shape(&self) -> Option<Shape> {
        self.track.state().shape
    }

    /// Takes the next frame. After the last comes the first again.
    pub fn next_frame(&self) -> Next {
        let mut state = self.track.state();
        let Some(frame) = state.ready.pop_front() else {
            return if state.failed {
                Next::Unavailable
            } else {
                Next::NotYet
            };
        };
        // A single frame is never read twice.
        let more = state.shape.is_some_and(|shape| shape.frames > 1);
        if more && !state.queued && !state.failed {
            state.queued = true;
            drop(state);
            self.shared.enqueue(Arc::clone(&self.track));
        }
        Next::Frame(frame)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.track.closed.store(true, Ordering::Relaxed);
        // Freed now, not when a thread next comes by.
        let mut state = self.track.state();
        state.ready = VecDeque::new();
        state.source = None;
    }
}

fn run(shared: &Shared, ctx: &egui::Context) {
    loop {
        let track = {
            let mut jobs = shared.jobs();
            loop {
                if jobs.closed {
                    return;
                }
                if let Some(track) = jobs.waiting.pop_front() {
                    break track;
                }
                jobs = shared
                    .work
                    .wait(jobs)
                    .unwrap_or_else(|poison| poison.into_inner());
            }
        };
        if track.closed.load(Ordering::Relaxed) {
            continue;
        }
        let source = track.state().source.take();
        // A decoder that panics on a damaged entry must not take the thread
        // with it.
        let result = panic::catch_unwind(AssertUnwindSafe(|| -> Result<_> {
            let mut source = match source {
                Some(source) => source,
                None => open(shared, &track)?,
            };
            let frame = source.next_frame()?;
            Ok((source, frame))
        }));

        let mut state = track.state();
        if track.closed.load(Ordering::Relaxed) {
            continue;
        }
        let mut again = false;
        let news = match result {
            Ok(Ok((source, frame))) => {
                let shape = source.shape();
                state.shape = Some(shape);
                state.ready.push_back(frame);
                state.source = Some(source);
                again = shape.frames > 1 && state.ready.len() < AHEAD;
                // The UI may be waiting for it.
                state.ready.len() == 1
            }
            _ => {
                state.failed = true;
                true
            }
        };
        state.queued = again;
        drop(state);
        if again {
            shared.enqueue(track);
        }
        if news {
            ctx.request_repaint();
        }
    }
}

fn open(shared: &Shared, track: &Track) -> Result<Source> {
    let path = &shared.files[track.index];
    let cache = shared.cache.as_ref().ok_or("no cache folder")?;
    let reader = cache
        .preview(path, Stamp::of(path)?, track.fps)
        .ok_or("no preview yet")?;
    Ok(Source::new(reader, track.size))
}

impl Source {
    fn new(reader: preview::Reader<Parked>, size: u32) -> Self {
        let long = reader.width.max(reader.height);
        // The smallest halving that does not go below the size asked for.
        let mut factor = 1;
        while long / (factor * 2) >= size {
            factor *= 2;
        }
        let pixels = if factor == 1 {
            0
        } else {
            (reader.width * reader.height) as usize
        };
        Self {
            factor: factor as usize,
            canvas: vec![Color32::TRANSPARENT; pixels],
            reader,
        }
    }

    fn shape(&self) -> Shape {
        let side = |side: u32| (side as usize).div_ceil(self.factor);
        Shape {
            size: [side(self.reader.width), side(self.reader.height)],
            frames: self.reader.frames,
        }
    }

    fn next_frame(&mut self) -> Result<Frame> {
        let frame = match self.reader.next_frame()? {
            Some(frame) => frame,
            None => {
                self.reader.rewind()?;
                self.reader
                    .next_frame()?
                    .ok_or("a preview without frames")?
            }
        };
        // Otherwise every GIF on screen would keep a file open.
        self.reader.input_mut().close();
        let at = [frame.x as usize, frame.y as usize];
        let part = color_image(&frame.picture);
        let (at, picture) = if self.factor == 1 {
            (at, part)
        } else {
            self.shrink(at, &part)
        };
        Ok(Frame {
            at,
            picture,
            duration: frame.duration.max(SHORTEST),
        })
    }

    /// Puts `part` on the canvas at `at`, and returns the pixels of the small
    /// picture that this changes, with where they go.
    fn shrink(&mut self, at: [usize; 2], part: &ColorImage) -> ([usize; 2], ColorImage) {
        let [width, height] = [self.reader.width, self.reader.height].map(|side| side as usize);
        let [part_width, part_height] = part.resolution();
        for (row, pixels) in part.pixels().chunks_exact(part_width).enumerate() {
            let start = (at[1] + row) * width + at[0];
            self.canvas[start..start + part_width].copy_from_slice(pixels);
        }
        let factor = self.factor;
        let from = [at[0] / factor, at[1] / factor];
        let to = [
            (at[0] + part_width).div_ceil(factor),
            (at[1] + part_height).div_ceil(factor),
        ];
        let size = [to[0] - from[0], to[1] - from[1]];
        let mut small = Vec::with_capacity(size[0] * size[1]);
        for y in from[1]..to[1] {
            for x in from[0]..to[0] {
                // Colours are premultiplied by alpha, so each channel can be
                // averaged on its own.
                let mut sum = [0u32; 4];
                let mut count = 0;
                for row in y * factor..((y + 1) * factor).min(height) {
                    let start = row * width;
                    let end = ((x + 1) * factor).min(width);
                    for pixel in &self.canvas[start + x * factor..start + end] {
                        for (sum, channel) in sum.iter_mut().zip(pixel.to_array()) {
                            *sum += u32::from(channel);
                        }
                        count += 1;
                    }
                }
                let [r, g, b, a] = sum.map(|sum| ((sum + count / 2) / count) as u8);
                small.push(Color32::from_rgba_premultiplied(r, g, b, a));
            }
        }
        (from, ColorImage::new(size, small))
    }
}

#[cfg(test)]
pub mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::Instant;

    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::testing::TempDir;

    /// Writes a GIF with one frame of each colour, each shown for `delay`
    /// hundredths of a second.
    pub fn write_gif(path: &Path, size: [u16; 2], delay: u16, colours: &[u8]) {
        let palette = [0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255];
        let mut data = Vec::new();
        let [width, height] = size;
        let mut encoder = gif::Encoder::new(&mut data, width, height, &palette).unwrap();
        for &colour in colours {
            encoder
                .write_frame(&gif::Frame {
                    width,
                    height,
                    delay,
                    buffer: vec![colour; usize::from(width) * usize::from(height)].into(),
                    ..gif::Frame::default()
                })
                .unwrap();
        }
        drop(encoder);
        fs::write(path, data).unwrap();
    }

    /// Puts the preview of `original` into the cache folder.
    pub fn store_preview(folder: &Path, original: &Path, fps: u8) {
        let cache = Cache::new(folder.to_owned());
        let stamp = Stamp::of(original).unwrap();
        cache
            .store_preview(original, stamp, fps, |out| {
                preview::make(original, &Default::default(), fps, &|| false, out)
            })
            .unwrap();
    }

    fn wait(stream: &Stream) -> Option<Frame> {
        let start = Instant::now();
        loop {
            match stream.next_frame() {
                Next::Frame(frame) => return Some(frame),
                Next::Unavailable => return None,
                Next::NotYet => {}
            }
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn player(dir: &TempDir, files: Vec<PathBuf>) -> Player {
        let cache = Some(dir.path().join("cache"));
        Player::start(files.into(), cache, egui::Context::default())
    }

    #[test]
    fn frames_loop_and_keep_their_timing() {
        let dir = TempDir::new("player");
        let path = dir.path().join("a.gif");
        write_gif(&path, [8, 4], 10, &[1, 2, 3]);
        store_preview(&dir.path().join("cache"), &path, 20);

        let player = player(&dir, vec![path]);
        let stream = player.open(0, 20, 64);
        let mut seen = Vec::new();
        for _ in 0..7 {
            let frame = wait(&stream).unwrap();
            assert_eq!(frame.duration, Duration::from_millis(100));
            assert_eq!((frame.at, frame.picture.resolution()), ([0, 0], [8, 4]));
            seen.push(frame.picture.pixels()[0]);
        }
        let [r, g, b] = [Color32::RED, Color32::GREEN, Color32::BLUE];
        assert_eq!(seen, [r, g, b, r, g, b, r]);
        assert_eq!(
            stream.shape(),
            Some(Shape {
                size: [8, 4],
                frames: 3
            })
        );
    }

    #[test]
    fn only_a_few_frames_are_decoded_ahead() {
        let dir = TempDir::new("player-ahead");
        let path = dir.path().join("a.gif");
        write_gif(&path, [8, 4], 10, &[1, 2, 3, 1, 2, 3, 1, 2]);
        store_preview(&dir.path().join("cache"), &path, 20);

        let player = player(&dir, vec![path]);
        let stream = player.open(0, 20, 64);
        let start = Instant::now();
        while stream.track.state().queued {
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(stream.track.state().ready.len(), AHEAD);
    }

    #[test]
    fn a_missing_preview_or_another_cap_is_unavailable() {
        let dir = TempDir::new("player-missing");
        let path = dir.path().join("a.gif");
        write_gif(&path, [8, 4], 10, &[1, 2]);
        let player = player(&dir, vec![path.clone()]);
        assert!(wait(&player.open(0, 20, 64)).is_none());
        store_preview(&dir.path().join("cache"), &path, 20);
        assert!(wait(&player.open(0, 20, 64)).is_some());
        assert!(wait(&player.open(0, 30, 64)).is_none());
    }

    #[test]
    fn small_cells_get_a_shrunk_picture() {
        let dir = TempDir::new("player-shrink");
        let path = dir.path().join("a.gif");
        write_gif(&path, [256, 130], 10, &[1, 2]);
        store_preview(&dir.path().join("cache"), &path, 20);
        let player = player(&dir, vec![path]);

        let stream = player.open(0, 20, 64);
        let first = wait(&stream).unwrap();
        // A quarter, with the last row of the picture only half covered.
        assert_eq!(stream.shape().unwrap().size, [64, 33]);
        assert_eq!(first.picture.resolution(), [64, 33]);
        assert!(first.picture.pixels().iter().all(|&p| p == Color32::RED));
        let second = wait(&stream).unwrap();
        assert!(second.picture.pixels().iter().all(|&p| p == Color32::GREEN));

        let stream = player.open(0, 20, 256);
        assert_eq!(wait(&stream).unwrap().picture.resolution(), [256, 130]);
    }

    #[test]
    fn a_changed_part_is_shrunk_with_its_surroundings() {
        let dir = TempDir::new("player-part");
        let path = dir.path().join("a.gif");
        write_gif(&path, [8, 8], 10, &[1, 2]);
        store_preview(&dir.path().join("cache"), &path, 20);
        let cache = Cache::new(dir.path().join("cache"));
        let reader = cache.preview(&path, Stamp::of(&path).unwrap(), 20).unwrap();
        // Four times smaller.
        let mut source = Source::new(reader, 2);
        assert_eq!(source.factor, 4);
        let clear = ColorImage::from_rgba_unmultiplied(
            [8, 8],
            RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 0])).as_raw(),
        );
        source.shrink([0, 0], &clear);
        // One red pixel makes a sixteenth of one small pixel red.
        let dot = ColorImage::new([1, 1], vec![Color32::RED]);
        let (at, small) = source.shrink([5, 2], &dot);
        assert_eq!((at, small.resolution()), ([1, 0], [1, 1]));
        assert_eq!(small.pixels()[0].to_array(), [16, 0, 0, 16]);
    }
}
