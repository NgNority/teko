//! The frames of a GIF or a WebP, one at a time, with how long each stays.
//!
//! Videos are read by [`crate::video`].

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, Limits, RgbaImage};

use crate::thumbnail::Result;

/// What a video is counted as taking in memory while FFmpeg decodes it, which
/// limits how many are decoded at once.
pub const DECODING_A_VIDEO: u64 = 64_000_000;

pub struct Frame {
    /// The whole picture.
    pub picture: RgbaImage,
    /// How long it stays, in milliseconds.
    pub delay: u64,
}

pub struct Frames {
    /// Width and height.
    pub size: [u32; 2],
    frames: Box<dyn Iterator<Item = Result<Frame>>>,
}

impl Iterator for Frames {
    type Item = Result<Frame>;

    fn next(&mut self) -> Option<Self::Item> {
        self.frames.next()
    }
}

/// Opens the file at `path`, going by its contents. A WebP that holds a single
/// picture gives that one.
pub fn frames(path: &Path) -> Result<Frames> {
    let file = BufReader::new(File::open(path)?);
    if is_webp(path)? {
        let mut decoder = WebPDecoder::new(file)?;
        decoder.set_limits(Limits::default())?;
        let (width, height) = decoder.dimensions();
        let frames: Box<dyn Iterator<Item = _>> = if decoder.has_animation() {
            Box::new(decoder.into_frames().map(timed))
        } else {
            let picture = DynamicImage::from_decoder(decoder)?.into_rgba8();
            Box::new(std::iter::once(Ok(Frame {
                picture,
                delay: 100,
            })))
        };
        return Ok(Frames {
            size: [width, height],
            frames,
        });
    }
    let mut decoder = GifDecoder::new(file)?;
    // Refuses sizes that only a damaged or hostile file would have.
    decoder.set_limits(Limits::default())?;
    let (width, height) = decoder.dimensions();
    Ok(Frames {
        size: [width, height],
        frames: Box::new(decoder.into_frames().map(timed)),
    })
}

fn timed(frame: image::ImageResult<image::Frame>) -> Result<Frame> {
    let frame = frame?;
    let (numerator, denominator) = frame.delay().numer_denom_ms();
    let mut delay = u64::from(numerator / denominator.max(1));
    // Browsers show frames this short for a tenth of a second, and animations
    // are made to look right in browsers.
    if delay <= 10 {
        delay = 100;
    }
    Ok(Frame {
        picture: frame.into_buffer(),
        delay,
    })
}

fn is_webp(path: &Path) -> Result<bool> {
    let mut start = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(File::open(path)?, 16), &mut start)?;
    Ok(start.get(..4) == Some(b"RIFF") && start.get(8..12) == Some(b"WEBP"))
}

/// Whether the file is a WebP that moves.
pub fn is_animated_webp(path: &Path) -> bool {
    let open = || -> Result<bool> {
        Ok(is_webp(path)? && WebPDecoder::new(BufReader::new(File::open(path)?))?.has_animation())
    };
    open().unwrap_or(false)
}

/// How long each frame of an animated WebP shows for, in milliseconds, as the
/// file says. Read from the file's chunks, so that nothing is decoded: each
/// `ANMF` one is a frame. None for one that does not move.
pub fn webp_delays(data: &[u8]) -> impl Iterator<Item = u64> {
    let webp = data.get(..4) == Some(b"RIFF") && data.get(8..12) == Some(b"WEBP");
    let mut rest = if webp { &data[12..] } else { &[] };
    std::iter::from_fn(move || {
        loop {
            let (name, after) = rest.split_at_checked(4)?;
            let (size, after) = after.split_at_checked(4)?;
            let size = u32::from_le_bytes(size.try_into().ok()?) as usize;
            let chunk = after.get(..size)?;
            // Chunks start on even offsets.
            rest = after.get(size + size % 2..).unwrap_or_default();
            if name == b"ANMF" {
                let delay = chunk.get(12..15)?;
                return Some(u64::from(u32::from_le_bytes([
                    delay[0], delay[1], delay[2], 0,
                ])));
            }
        }
    })
}
