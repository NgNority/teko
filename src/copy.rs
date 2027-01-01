//! Copying pictures, to paste into another app. What is copied is the original
//! file: one or many, stills or GIFs. One still picture also goes as an image,
//! for apps that take only that, such as picture editors.
//!
//! Each copy is made on a thread of its own, so a large picture or a slow drive
//! never holds up the window. The last copy asked for is the one that counts.

use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use eframe::egui;
use image::metadata::Orientation;
use image::{ColorType, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use png::BitDepth;

use crate::full::LARGEST;
use crate::moving;
use crate::number::grouped;
use crate::priority;
use crate::video;

#[cfg(all(unix, not(target_os = "macos")))]
#[path = "copy/linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "copy/mac.rs"]
mod system;
#[cfg(windows)]
#[path = "copy/windows.rs"]
mod system;
#[cfg(windows)]
pub use system::owned_by;

/// What some files are, to call them by name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Pictures,
    Videos,
    /// Some of each.
    Both,
}

impl What {
    pub fn of<'a>(files: impl IntoIterator<Item = &'a PathBuf>) -> Self {
        let (mut pictures, mut videos) = (false, false);
        for file in files {
            if video::is_video(file) {
                videos = true;
            } else {
                pictures = true;
            }
            if pictures && videos {
                return Self::Both;
            }
        }
        if videos { Self::Videos } else { Self::Pictures }
    }

    /// The word for more than one of them.
    fn many(self) -> &'static str {
        match self {
            Self::Pictures => "pictures",
            Self::Videos => "videos",
            Self::Both => "files",
        }
    }
}

/// What the menu's line for it says, with this many files selected.
pub fn label(count: usize, what: What) -> String {
    match (count, what) {
        (1, What::Videos) => "Copy video".to_owned(),
        (1, _) => "Copy picture".to_owned(),
        (count, what) => format!("Copy {} {}", grouped(count), what.many()),
    }
}

/// What goes on the clipboard.
pub struct Contents {
    /// The files, in the order they were given. Never empty.
    pub files: Vec<PathBuf>,
    /// For one still picture, the picture itself.
    pub image: Option<Image>,
}

/// A still picture, the right way up and at its own size.
pub struct Image {
    pub png: Vec<u8>,
    /// Windows also wants it not compressed, as a bitmap.
    #[cfg(windows)]
    pub bitmap: Vec<u8>,
}

/// Somewhere to copy to: the system's clipboard, but for tests.
trait Clipboard: Send {
    fn put(&mut self, contents: &Contents) -> Result<(), String>;
}

pub struct Copier {
    /// Which copy was asked for last.
    latest: Arc<AtomicU64>,
    /// Kept while the app runs, because on Linux it is what hands out what was
    /// copied.
    clipboard: Arc<Mutex<dyn Clipboard>>,
    sender: Sender<String>,
    problems: Receiver<String>,
}

impl Default for Copier {
    fn default() -> Self {
        Self::onto(Arc::new(Mutex::new(system::Clipboard::default())))
    }
}

impl Copier {
    fn onto(clipboard: Arc<Mutex<dyn Clipboard>>) -> Self {
        let (sender, problems) = mpsc::channel();
        Self {
            latest: Arc::default(),
            clipboard,
            sender,
            problems,
        }
    }

    /// Copies `files`, in their order. What goes wrong comes out of `problems`
    /// later.
    pub fn copy(&self, files: Vec<PathBuf>, ctx: &egui::Context) {
        if files.is_empty() {
            return;
        }
        let mine = self.latest.fetch_add(1, Ordering::SeqCst) + 1;
        let latest = Arc::clone(&self.latest);
        let clipboard = Arc::clone(&self.clipboard);
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            priority::user_is_waiting();
            let wanted = || latest.load(Ordering::SeqCst) == mine;
            let Some((contents, mut problem)) = prepare(files, &wanted) else {
                return;
            };
            if let Some(contents) = contents {
                // A panic of an earlier copy leaves nothing half done here.
                let mut clipboard = clipboard
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                // Asked with the clipboard in hand, so an older copy never
                // lands on a newer one.
                if !wanted() {
                    return;
                }
                if let Err(error) = clipboard.put(&contents) {
                    problem = Some(format!("Could not copy ({error})"));
                }
            }
            if let Some(problem) = problem
                && wanted()
            {
                // Nobody is listening if the window has closed.
                let _ = sender.send(problem);
                ctx.request_repaint();
            }
        });
    }

    /// Drops a copy that is not done yet, because something else was copied
    /// since.
    pub fn cancel(&self) {
        self.latest.fetch_add(1, Ordering::SeqCst);
    }

    /// What could not be copied since the last call, to tell the user.
    pub fn problems(&self) -> impl Iterator<Item = String> + '_ {
        self.problems.try_iter()
    }
}

/// What to put on the clipboard for `files`, and what to say about those that
/// cannot be copied. `None` once `wanted` says that nobody is waiting.
fn prepare(
    files: Vec<PathBuf>,
    wanted: &dyn Fn() -> bool,
) -> Option<(Option<Contents>, Option<String>)> {
    let asked = files.len();
    let what = What::of(&files);
    let mut there = Vec::with_capacity(asked);
    let (mut gone, mut unreadable) = (0, 0);
    let mut first_problem = None;
    for file in files {
        if !wanted() {
            return None;
        }
        // Opened, as a file can be there and still not be readable.
        match File::open(&file) {
            Ok(_) => there.push(file),
            Err(error) => {
                if error.kind() == io::ErrorKind::NotFound {
                    gone += 1;
                } else {
                    unreadable += 1;
                }
                first_problem.get_or_insert((file, error));
            }
        }
    }
    let problem = first_problem.map(|(file, error)| {
        if asked > 1 {
            return some_are_missing(asked, what, gone, unreadable);
        }
        // Why first, as a long path may be cut off.
        if error.kind() == io::ErrorKind::NotFound {
            format!("The file is no longer there: {}", file.display())
        } else {
            format!("Could not copy the file ({error}): {}", file.display())
        }
    });
    if there.is_empty() {
        return Some((None, problem));
    }
    let image = match &there[..] {
        // One that cannot be decoded still goes as its file, and so does one
        // that a decoder panics on.
        [file] if asked == 1 => {
            panic::catch_unwind(AssertUnwindSafe(|| picture(file))).unwrap_or(None)
        }
        _ => None,
    };
    Some((
        Some(Contents {
            files: there,
            image,
        }),
        problem,
    ))
}

/// What to say when `gone` of `asked` files are not there and `unreadable` of
/// them cannot be read. The others are copied.
fn some_are_missing(asked: usize, what: What, gone: usize, unreadable: usize) -> String {
    let count = |count: usize, one: &str, more: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        count => Some(format!("{} {more}", grouped(count))),
    };
    let why: Vec<String> = [
        count(gone, "is no longer there", "are no longer there"),
        count(unreadable, "could not be read", "could not be read"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let why = why.join(" and ");
    let copied = asked - gone - unreadable;
    if copied == 0 {
        format!(
            "None of the {} {} was copied: {why}.",
            grouped(asked),
            what.many()
        )
    } else {
        format!(
            "Copied {} of {} {}: {why}.",
            grouped(copied),
            grouped(asked),
            what.many()
        )
    }
}

/// The picture in `file`, if it is a still one that can be decoded.
fn picture(file: &Path) -> Option<Image> {
    let mut start = Vec::new();
    File::open(file)
        .ok()?
        .take(16)
        .read_to_end(&mut start)
        .ok()?;
    // Go by the contents, because extensions are sometimes wrong. What moves
    // only goes as its file, or it would stop moving.
    let format = image::guess_format(&start).ok()?;
    if format == ImageFormat::Gif || (format == ImageFormat::WebP && moving::is_animated_webp(file))
    {
        return None;
    }
    let mut reader = ImageReader::with_format(BufReader::new(File::open(file).ok()?), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(LARGEST);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    if decoder.total_bytes() > LARGEST {
        return None;
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // A PNG that needs no turning goes as it is. Windows needs its pixels
    // anyway.
    if cfg!(not(windows)) && format == ImageFormat::Png && orientation == Orientation::NoTransforms
    {
        let png = fs::read(file).ok()?;
        return Some(Image {
            png,
            #[cfg(windows)]
            bitmap: Vec::new(),
        });
    }
    // Without it, the colours of some pictures would change.
    let profile = decoder.icc_profile().ok().flatten();
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    Some(Image {
        png: encode(&image, profile)?,
        // Takes the picture, so that it is not kept beside its bitmap.
        #[cfg(windows)]
        bitmap: system::bitmap(&image.into_rgba8()),
    })
}

/// `image` as a PNG, made for speed over size, as it only stays in memory.
///
/// It goes a row at a time into a buffer that is large enough from the start. A
/// Mac keeps what a large buffer leaves behind when it grows, and writing the
/// whole picture at once grows two of them: about 100 MB was lost with each
/// copy of a picture of 8,000 by 8,000.
fn encode(image: &DynamicImage, profile: Option<Vec<u8>>) -> Option<Vec<u8>> {
    let (color, depth) = match image.color() {
        ColorType::L8 => (png::ColorType::Grayscale, BitDepth::Eight),
        ColorType::La8 => (png::ColorType::GrayscaleAlpha, BitDepth::Eight),
        ColorType::Rgb8 => (png::ColorType::Rgb, BitDepth::Eight),
        ColorType::Rgba8 => (png::ColorType::Rgba, BitDepth::Eight),
        ColorType::L16 => (png::ColorType::Grayscale, BitDepth::Sixteen),
        ColorType::La16 => (png::ColorType::GrayscaleAlpha, BitDepth::Sixteen),
        ColorType::Rgb16 => (png::ColorType::Rgb, BitDepth::Sixteen),
        ColorType::Rgba16 => (png::ColorType::Rgba, BitDepth::Sixteen),
        _ => return None,
    };
    let mut out = Vec::new();
    // This compression takes at most half again the size of the pixels. What is
    // not written to takes no memory.
    let pixels = image.as_bytes().len();
    out.try_reserve_exact(pixels + pixels / 2 + (1 << 16))
        .ok()?;
    let mut info = png::Info::with_size(image.width(), image.height());
    info.icc_profile = profile.map(Cow::Owned);
    let mut encoder = png::Encoder::with_info(&mut out, info).ok()?;
    encoder.set_color(color);
    encoder.set_depth(depth);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(png::Filter::Adaptive);
    let mut writer = encoder.write_header().ok()?;
    let mut stream = writer.stream_writer_with_size(1 << 16).ok()?;
    let row = image.width() as usize * usize::from(image.color().bytes_per_pixel());
    let mut swapped = Vec::new();
    for line in image.as_bytes().chunks(row) {
        if depth == BitDepth::Sixteen {
            // A PNG has the larger byte first.
            let (pairs, _) = line.as_chunks::<2>();
            swapped.clear();
            swapped.extend(
                pairs
                    .iter()
                    .flat_map(|&pair| u16::from_ne_bytes(pair).to_be_bytes()),
            );
            stream.write_all(&swapped).ok()?;
        } else {
            stream.write_all(line).ok()?;
        }
    }
    stream.finish().ok()?;
    writer.finish().ok()?;
    Some(out)
}

#[cfg(test)]
mod tests;
