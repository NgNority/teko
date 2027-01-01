//! Full-size pictures for the viewer, decoded on threads of their own so that
//! the UI thread never decodes.
//!
//! A still picture comes back whole, with smaller copies for showing it
//! smaller than it is. One that moves comes back as its size only, because it
//! is decoded a frame at a time as it plays. See [`crate::animation`], and for
//! videos [`crate::video::session`].

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;

use eframe::egui;
use fast_image_resize::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

use crate::thumbnail::{self, Result};
use crate::{moving, video};

/// The longest side of the smallest copy of a picture, which is shown while
/// the sharper parts are still on their way to the graphics card.
pub const SMALLEST: u32 = 1024;
/// The most memory one picture may take to decode. Larger ones are refused.
pub const LARGEST: u64 = 2 << 30;
/// The most a picture may take to be decoded before it is asked for, or kept
/// once another is on screen.
pub const AHEAD: u64 = 150_000_000;
/// Two, so that the picture on screen does not wait behind one decoded ahead.
const THREADS: usize = 2;

/// A decoded picture, the right way up, as 8 bit RGB or RGBA.
pub struct Still {
    /// The picture at its own size, and then ever smaller copies, down to one
    /// no longer than [`SMALLEST`].
    pub levels: Vec<DynamicImage>,
}

impl Still {
    /// Width and height of the picture.
    pub fn size(&self) -> [u32; 2] {
        [self.levels[0].width(), self.levels[0].height()]
    }

    /// Memory taken by the picture at its own size.
    pub fn bytes(&self) -> u64 {
        self.levels[0].as_bytes().len() as u64
    }

    /// The smallest copy that is at least `width` wide, or else the whole
    /// picture.
    pub fn level_for(&self, width: f32) -> usize {
        self.levels
            .iter()
            .rposition(|level| level.width() as f32 >= width * 0.999)
            .unwrap_or(0)
    }
}

pub enum Decoded {
    Still(Still),
    /// A GIF or a WebP that moves, with its width and height.
    Moving([u32; 2]),
    Video(video::Info),
    /// Too large to decode before it is asked for.
    Later,
    /// Why it cannot be shown.
    Failed(String),
}

#[derive(Clone, Copy, Debug)]
pub struct Request {
    pub index: usize,
    /// Nobody is looking at it yet.
    pub ahead: bool,
    /// The size in pixels of the space the picture will be fitted into.
    pub space: [u32; 2],
}

#[derive(Default)]
struct State {
    /// The most urgent first.
    wanted: Vec<Request>,
    /// Being decoded, or decoded and not collected.
    claimed: HashSet<usize>,
    done: Vec<(usize, Decoded)>,
    closed: bool,
}

struct Shared {
    files: Arc<[PathBuf]>,
    state: Mutex<State>,
    work: Condvar,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        // The lock is never held while decoding, so the state stays usable.
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// The threads that decode. They stop when this is dropped.
pub struct Decoders {
    shared: Arc<Shared>,
}

impl Decoders {
    /// `ctx` is redrawn when a picture is ready.
    pub fn start(files: Arc<[PathBuf]>, ctx: egui::Context) -> Self {
        let shared = Arc::new(Shared {
            files,
            state: Mutex::default(),
            work: Condvar::new(),
        });
        for number in 0..THREADS {
            let shared = Arc::clone(&shared);
            let ctx = ctx.clone();
            thread::Builder::new()
                .name(format!("full size {number}"))
                .spawn(move || run(&shared, &ctx))
                .expect("the system can start a thread");
        }
        Self { shared }
    }

    /// Replaces what is wanted, the most urgent first.
    pub fn want(&self, wanted: Vec<Request>) {
        let any = !wanted.is_empty();
        self.shared.state().wanted = wanted;
        if any {
            self.shared.work.notify_all();
        }
    }

    /// The pictures finished since the last call.
    pub fn collect(&self) -> Vec<(usize, Decoded)> {
        let mut state = self.shared.state();
        let done = std::mem::take(&mut state.done);
        for (index, _) in &done {
            state.claimed.remove(index);
        }
        done
    }
}

impl Drop for Decoders {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        state.closed = true;
        state.done.clear();
        drop(state);
        self.shared.work.notify_all();
    }
}

fn run(shared: &Shared, ctx: &egui::Context) {
    loop {
        let request = {
            let mut state = shared.state();
            loop {
                if state.closed {
                    return;
                }
                let next = state
                    .wanted
                    .iter()
                    .position(|request| !state.claimed.contains(&request.index));
                if let Some(position) = next {
                    let request = state.wanted.remove(position);
                    state.claimed.insert(request.index);
                    break request;
                }
                state = shared
                    .work
                    .wait(state)
                    .unwrap_or_else(|poison| poison.into_inner());
            }
        };
        let path = &shared.files[request.index];
        // A decoder that panics on a damaged file must not take the thread
        // with it.
        let decoded = panic::catch_unwind(AssertUnwindSafe(|| decode(path, request)))
            .unwrap_or_else(|_| Err("the file is damaged".into()))
            .unwrap_or_else(|error| Decoded::Failed(error.to_string()));
        let mut state = shared.state();
        if state.closed {
            return;
        }
        state.done.push((request.index, decoded));
        drop(state);
        ctx.request_repaint();
    }
}

fn decode(path: &Path, request: Request) -> Result<Decoded> {
    if video::is_video(path) {
        return Ok(Decoded::Video(video::probe(path)?));
    }
    let mut start = Vec::new();
    File::open(path)?.take(16).read_to_end(&mut start)?;
    // Go by the contents, because extensions are sometimes wrong.
    let format = image::guess_format(&start)?;

    let mut reader = ImageReader::with_format(BufReader::new(File::open(path)?), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(LARGEST);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    if format == ImageFormat::Gif || (format == ImageFormat::WebP && moving::is_animated_webp(path))
    {
        let (width, height) = decoder.dimensions();
        return Ok(Decoded::Moving([width, height]));
    }
    let bytes = decoder.total_bytes();
    if request.ahead && bytes > AHEAD {
        return Ok(Decoded::Later);
    }
    if bytes > LARGEST {
        return Err("the image is too large".into());
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = plain(DynamicImage::from_decoder(decoder)?);
    image.apply_orientation(orientation);
    Ok(Decoded::Still(copies(image, request.space)?))
}

/// The same picture as 8 bit RGB, or RGBA if any of it shows through.
fn plain(image: DynamicImage) -> DynamicImage {
    if !image.color().has_alpha() {
        return match image {
            DynamicImage::ImageRgb8(_) => image,
            other => DynamicImage::ImageRgb8(other.into_rgb8()),
        };
    }
    let rgba = image.into_rgba8();
    if rgba.pixels().all(|pixel| pixel[3] == u8::MAX) {
        DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba).into_rgb8())
    } else {
        DynamicImage::ImageRgba8(rgba)
    }
}

/// `image` and the smaller copies of it that showing it in `space` needs.
fn copies(image: DynamicImage, space: [u32; 2]) -> Result<Still> {
    let mut levels = vec![image];
    // Halves, so that zooming out never skips more than every other pixel.
    loop {
        let last = &levels[levels.len() - 1];
        if last.width().max(last.height()) <= SMALLEST {
            break;
        }
        let half = [last.width().div_ceil(2), last.height().div_ceil(2)];
        let half = thumbnail::resize(last, half, FilterType::Box)?;
        levels.push(half);
    }
    // And one exactly as large as it is shown when fitted to the window, which
    // looks better than leaving that last step to the graphics card.
    let [width, height] = [levels[0].width(), levels[0].height()];
    let scale = (space[0] as f64 / width as f64).min(space[1] as f64 / height as f64);
    if scale < 1.0 {
        let side = |side: u32| ((side as f64 * scale).round() as u32).max(1);
        let fitted = [side(width), side(height)];
        // After every copy that is wider.
        let at = levels.partition_point(|level| level.width() > fitted[0]);
        if levels.get(at).is_none_or(|level| level.width() < fitted[0]) {
            let fitted = thumbnail::resize(&levels[at - 1], fitted, FilterType::CatmullRom)?;
            levels.insert(at, fitted);
        }
    }
    Ok(Still { levels })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    use super::*;
    use crate::testing::{TempDir, with_orientation};

    fn widths(still: &Still) -> Vec<u32> {
        still.levels.iter().map(DynamicImage::width).collect()
    }

    fn wait(decoders: &Decoders, count: usize) -> Vec<(usize, Decoded)> {
        let start = Instant::now();
        let mut done = Vec::new();
        while done.len() < count {
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            done.extend(decoders.collect());
            thread::sleep(Duration::from_millis(2));
        }
        done.sort_by_key(|&(index, _)| index);
        done
    }

    #[test]
    fn keeps_halves_and_a_copy_that_fits() {
        let image = DynamicImage::ImageRgb8(RgbImage::new(5000, 2500));
        let still = copies(image, [1600, 1600]).unwrap();
        assert_eq!(widths(&still), [5000, 2500, 1600, 1250, 625]);
        assert_eq!(still.level_for(5000.0 * 4.0), 0);
        assert_eq!(still.level_for(1600.0), 2);
        assert_eq!(still.level_for(1700.0), 1);
        assert_eq!(still.level_for(10.0), 4);

        // One that fits already is not enlarged.
        let small = DynamicImage::ImageRgb8(RgbImage::new(100, 40));
        assert_eq!(widths(&copies(small, [1600, 900]).unwrap()), [100]);
    }

    #[test]
    fn decodes_what_is_wanted_off_the_ui_thread() {
        let dir = TempDir::new("full");
        let save = |name: &str, image: DynamicImage| {
            let path = dir.path().join(name);
            image.save(&path).unwrap();
            path
        };
        let solid = RgbaImage::from_pixel(8, 4, Rgba([1, 2, 3, 255]));
        let clear = RgbaImage::from_pixel(8, 4, Rgba([1, 2, 3, 9]));
        let files: Arc<[PathBuf]> = [
            save("a.png", solid.into()),
            save("b.png", clear.into()),
            // A GIF however it is named.
            save("c.gif", RgbImage::from_pixel(6, 2, Rgb([9, 9, 9])).into()),
            dir.path().join("missing.png"),
        ]
        .into();
        std::fs::rename(&files[2], dir.path().join("c.png")).unwrap();
        let mut files = files.to_vec();
        files[2] = dir.path().join("c.png");

        let decoders = Decoders::start(files.into(), egui::Context::default());
        let space = [100, 100];
        decoders.want(
            (0..4)
                .map(|index| Request {
                    index,
                    ahead: false,
                    space,
                })
                .collect(),
        );
        let done = wait(&decoders, 4);
        let Decoded::Still(opaque) = &done[0].1 else {
            panic!("not a still")
        };
        assert_eq!(opaque.size(), [8, 4]);
        assert!(!opaque.levels[0].color().has_alpha());
        let Decoded::Still(clear) = &done[1].1 else {
            panic!("not a still")
        };
        assert!(clear.levels[0].color().has_alpha());
        assert!(matches!(done[2].1, Decoded::Moving([6, 2])));
        assert!(matches!(done[3].1, Decoded::Failed(_)));
    }

    #[test]
    fn turns_a_picture_the_way_its_exif_data_says() {
        let dir = TempDir::new("turned");
        let path = dir.path().join("a.jpg");
        let mut data = std::io::Cursor::new(Vec::new());
        RgbImage::new(16, 8)
            .write_to(&mut data, ImageFormat::Jpeg)
            .unwrap();
        std::fs::write(&path, with_orientation(data.into_inner(), 6)).unwrap();
        let decoders = Decoders::start([path].into(), egui::Context::default());
        decoders.want(vec![Request {
            index: 0,
            ahead: false,
            space: [100, 100],
        }]);
        let Decoded::Still(still) = &wait(&decoders, 1)[0].1 else {
            panic!("not a still")
        };
        assert_eq!(still.size(), [8, 16]);
    }
}
