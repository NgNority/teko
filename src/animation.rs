//! One GIF playing at its full size, decoded a frame at a time on a thread of
//! its own.

use std::fs::File;
use std::io::BufReader;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::thread;
use std::time::Duration;

use eframe::egui::{self, ColorImage};
use fast_image_resize::FilterType;
use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, DynamicImage, RgbaImage};

use crate::loader::color_image;
use crate::preview::changed;
use crate::thumbnail::{self, Result};

/// How many decoded frames wait to be shown.
const AHEAD: usize = 2;
/// The longest side of the texture a GIF plays in. Larger ones are shrunk.
pub const LARGEST_SIDE: u32 = 4096;

pub struct Frame {
    /// What differs from the frame before, and where it goes. The first frame
    /// is the whole picture. `None` if nothing differs.
    pub part: Option<([usize; 2], ColorImage)>,
    /// How long the picture then stays.
    pub duration: Duration,
}

pub enum Next {
    Frame(Frame),
    NotYet,
    /// The file has no further frames to give: it holds a single one, or it
    /// cannot be read.
    Over,
}

/// Dropping this stops the decoding.
pub struct Animation {
    frames: Receiver<Frame>,
    /// Set when a frame was asked for and none was there.
    starved: Arc<AtomicBool>,
}

impl Animation {
    /// `ctx` is redrawn when a frame arrives that was waited for.
    pub fn start(path: PathBuf, ctx: egui::Context) -> Self {
        let (sender, frames) = mpsc::sync_channel(AHEAD);
        let starved = Arc::new(AtomicBool::new(false));
        let waiting = Arc::clone(&starved);
        thread::Builder::new()
            .name("animation".to_owned())
            .spawn(move || {
                let wake = || {
                    if waiting.swap(false, Ordering::SeqCst) {
                        ctx.request_repaint();
                    }
                };
                // A decoder that panics on a damaged file ends the animation
                // and nothing else.
                let _ = panic::catch_unwind(AssertUnwindSafe(|| decode(&path, &sender, &wake)));
                drop(sender);
                wake();
            })
            .expect("the system can start a thread");
        Self { frames, starved }
    }

    pub fn next_frame(&self) -> Next {
        let mut next = self.frames.try_recv();
        if matches!(next, Err(TryRecvError::Empty)) {
            self.starved.store(true, Ordering::SeqCst);
            // One may have arrived before the thread could see that.
            next = self.frames.try_recv();
        }
        match next {
            Ok(frame) => Next::Frame(frame),
            Err(TryRecvError::Empty) => Next::NotYet,
            Err(TryRecvError::Disconnected) => Next::Over,
        }
    }
}

/// Sends the frames of the file, again and again, until nobody takes them.
fn decode(path: &Path, frames: &SyncSender<Frame>, wake: &impl Fn()) -> Result<()> {
    // What the receiver has on screen.
    let mut shown: Option<RgbaImage> = None;
    loop {
        let decoder = GifDecoder::new(BufReader::new(File::open(path)?))?;
        let mut count = 0u64;
        for frame in decoder.into_frames() {
            // A file cut short plays as far as it goes.
            let frame = match frame {
                Ok(frame) => frame,
                Err(_) if count > 0 => break,
                Err(error) => return Err(error.into()),
            };
            count += 1;
            let (numerator, denominator) = frame.delay().numer_denom_ms();
            let mut delay = u64::from(numerator / denominator.max(1));
            // Browsers show frames this short for a tenth of a second, and
            // GIFs are made to look right in browsers.
            if delay <= 10 {
                delay = 100;
            }
            let picture = DynamicImage::ImageRgba8(frame.into_buffer());
            let picture = fit(picture)?.into_rgba8();
            let rect = match &shown {
                Some(before) => changed(before, &picture),
                None => Some([0, 0, picture.width(), picture.height()]),
            };
            let part = rect.map(|[x, y, width, height]| {
                let part = image::imageops::crop_imm(&picture, x, y, width, height).to_image();
                let part = color_image(&DynamicImage::ImageRgba8(part));
                ([x as usize, y as usize], part)
            });
            shown = Some(picture);
            let frame = Frame {
                part,
                duration: Duration::from_millis(delay),
            };
            if frames.send(frame).is_err() {
                return Ok(());
            }
            wake();
        }
        // A still picture is not decoded over and over.
        if count < 2 {
            return Ok(());
        }
    }
}

/// Shrinks a frame that is too large for a texture.
fn fit(picture: DynamicImage) -> Result<DynamicImage> {
    let long = picture.width().max(picture.height());
    if long <= LARGEST_SIDE {
        return Ok(picture);
    }
    let side =
        |side: u32| (u64::from(side) * u64::from(LARGEST_SIDE) / u64::from(long)).max(1) as u32;
    let to = [side(picture.width()), side(picture.height())];
    thumbnail::resize(&picture, to, FilterType::Box)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use eframe::egui::Color32;

    use super::*;
    use crate::player::tests::write_gif;
    use crate::testing::TempDir;

    fn wait(animation: &Animation) -> Option<Frame> {
        let start = Instant::now();
        loop {
            match animation.next_frame() {
                Next::Frame(frame) => return Some(frame),
                Next::Over => return None,
                Next::NotYet => {
                    assert!(start.elapsed() < Duration::from_secs(60), "timed out");
                    thread::sleep(Duration::from_millis(2));
                }
            }
        }
    }

    fn colour(frame: &Frame) -> Color32 {
        frame.part.as_ref().unwrap().1.pixels()[0]
    }

    #[test]
    fn plays_at_full_size_and_its_own_speed_and_goes_round() {
        let dir = TempDir::new("animation");
        let path = dir.path().join("a.gif");
        write_gif(&path, [640, 480], 3, &[1, 2]);
        let animation = Animation::start(path, egui::Context::default());

        let first = wait(&animation).unwrap();
        assert_eq!(first.duration, Duration::from_millis(30));
        assert_eq!(first.part.as_ref().unwrap().1.resolution(), [640, 480]);
        assert_eq!(colour(&first), Color32::from_rgb(255, 0, 0));
        assert_eq!(
            colour(&wait(&animation).unwrap()),
            Color32::from_rgb(0, 255, 0)
        );
        assert_eq!(
            colour(&wait(&animation).unwrap()),
            Color32::from_rgb(255, 0, 0)
        );
    }

    #[test]
    fn a_single_frame_is_given_once() {
        let dir = TempDir::new("animation-still");
        let path = dir.path().join("a.gif");
        write_gif(&path, [4, 4], 3, &[1]);
        let animation = Animation::start(path, egui::Context::default());
        assert!(wait(&animation).is_some());
        assert!(wait(&animation).is_none());

        let missing = Animation::start(dir.path().join("no.gif"), egui::Context::default());
        assert!(wait(&missing).is_none());
    }
}
