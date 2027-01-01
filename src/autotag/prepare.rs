//! Turns a picture file into what a tagger takes: a small square for each frame
//! looked at, in red, green and blue.

use std::fs::File;
use std::io::{BufReader, Read};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbImage, RgbaImage};

use super::Model;
use super::model::Input;
use crate::thumbnail::{self, Gate};
use crate::{moving, video};

/// The most frames of an animation that are looked at.
const FRAMES: usize = 4;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// A picture as one tagger takes it.
pub struct Prepared {
    /// The width and height of each frame.
    pub(super) side: u32,
    /// Red, green and blue of every pixel of every frame.
    pub(super) pixels: Vec<u8>,
}

impl Prepared {
    pub(super) fn frame_length(side: u32) -> usize {
        side as usize * side as usize * 3
    }

    pub(super) fn frames(&self) -> std::slice::ChunksExact<'_, u8> {
        self.pixels.chunks_exact(Self::frame_length(self.side))
    }
}

impl Model {
    /// Reads the picture at `path` and shrinks it to what this tagger takes:
    /// turned the way its EXIF data says, on white where it is see-through, and
    /// for an animation or a video up to 4 frames spread over its length.
    /// `memory` holds it
    /// back while other originals take up much memory.
    ///
    /// An error is about the file: the tagger can go on with the next.
    pub fn prepare(&self, path: &Path, memory: &Gate) -> std::result::Result<Prepared, String> {
        // A decoder that panics on a damaged file fails that picture alone.
        panic::catch_unwind(AssertUnwindSafe(|| prepare(&self.input, path, memory)))
            .map_err(|_| "the picture could not be decoded".to_owned())?
            .map_err(|error| error.to_string())
    }
}

fn prepare(input: &Input, path: &Path, memory: &Gate) -> Result<Prepared> {
    let mut picture = Prepared {
        side: input.side,
        pixels: Vec::new(),
    };
    if video::is_video(path) {
        of_video(input, path, memory, &mut picture)?;
        return Ok(picture);
    }
    let mut start = Vec::new();
    File::open(path)?.take(16).read_to_end(&mut start)?;
    // Go by the contents, because extensions are sometimes wrong.
    let format = image::guess_format(&start)?;
    if format == ImageFormat::Gif || format == ImageFormat::WebP {
        let count = match format {
            ImageFormat::Gif => count_frames(path)?,
            _ => count_webp_frames(path)?,
        };
        if count > 1 {
            animation(input, path, &spread(count), memory, &mut picture)?;
            return Ok(picture);
        }
    }

    let file = BufReader::new(File::open(path)?);
    let mut decoder = ImageReader::with_format(file, format).into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // Twice, for the copy made while converting.
    let _room = memory.enter(decoder.total_bytes().saturating_mul(2));
    let image = DynamicImage::from_decoder(decoder)?;
    fit(input, over_white(image), orientation, &mut picture.pixels)?;
    Ok(picture)
}

/// How many frames a GIF has, without decoding them. One cut short has those
/// that are whole.
fn count_frames(path: &Path) -> Result<usize> {
    let mut options = gif::DecodeOptions::new();
    options.skip_frame_decoding(true);
    let mut reader = options.read_info(BufReader::new(File::open(path)?))?;
    let mut count = 0;
    while let Ok(Some(_)) = reader.next_frame_info() {
        count += 1;
    }
    Ok(count)
}

/// How many frames a WebP has, without decoding them. 0 if it does not move.
fn count_webp_frames(path: &Path) -> Result<usize> {
    Ok(moving::webp_delays(&std::fs::read(path)?).count())
}

/// Adds frames spread over the length of a video to `picture`.
fn of_video(input: &Input, path: &Path, memory: &Gate, picture: &mut Prepared) -> Result<()> {
    let info = video::probe(path)?;
    let _room = memory.enter(moving::DECODING_A_VIDEO);
    // Twice what the tagger takes, so that shrinking to that stays smooth.
    let longest = input.side.saturating_mul(2);
    let length = info.duration.unwrap_or_default();
    for part in 0..FRAMES as u32 {
        // The middle of each of as many equal parts.
        let at = length * (2 * part + 1) / (2 * FRAMES as u32);
        let frame = match video::frame_at(path, &info, at, longest) {
            Ok(frame) => frame,
            Err(_) if !picture.pixels.is_empty() => break,
            Err(error) => return Err(error),
        };
        let image = over_white(DynamicImage::ImageRgba8(frame));
        fit(input, image, Orientation::NoTransforms, &mut picture.pixels)?;
    }
    Ok(())
}

/// Which of `count` frames to look at: the first, the last and some between,
/// evenly apart.
fn spread(count: usize) -> Vec<usize> {
    let looked_at = count.min(FRAMES);
    let steps = looked_at.saturating_sub(1).max(1);
    (0..looked_at)
        .map(|i| (i * (count - 1) + steps / 2) / steps)
        .collect()
}

/// Adds the frames numbered in `wanted`, in order, to `picture`.
fn animation(
    input: &Input,
    path: &Path,
    wanted: &[usize],
    memory: &Gate,
    picture: &mut Prepared,
) -> Result<()> {
    let frames = moving::frames(path)?;
    let [width, height] = frames.size;
    // The frame being built, the one before, and the copy made of it.
    let _room = memory.enter(u64::from(width) * u64::from(height) * 4 * 3);
    let mut wanted = wanted.iter().copied().peekable();
    for (number, frame) in frames.enumerate() {
        let frame = match frame {
            Ok(frame) => frame,
            // A file cut short is looked at as far as it goes.
            Err(_) if !picture.pixels.is_empty() => break,
            Err(error) => return Err(error),
        };
        if wanted.peek() == Some(&number) {
            wanted.next();
            let image = over_white(DynamicImage::ImageRgba8(frame.picture));
            fit(input, image, Orientation::NoTransforms, &mut picture.pixels)?;
        }
        if wanted.peek().is_none() {
            break;
        }
    }
    if picture.pixels.is_empty() {
        return Err("the animation has no frames".into());
    }
    Ok(())
}

/// The picture in red, green and blue, with white showing where it is
/// see-through.
fn over_white(image: DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let image: RgbaImage = image.into_rgba8();
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0;
        let over = |colour: u8| {
            let a = u32::from(a);
            ((u32::from(colour) * a + 255 * (255 - a) + 127) / 255) as u8
        };
        image::Rgb([over(r), over(g), over(b)])
    })
}

/// Makes the picture the tagger's square, turns it, and adds it to `pixels`.
fn fit(
    input: &Input,
    image: RgbImage,
    orientation: Orientation,
    pixels: &mut Vec<u8>,
) -> Result<()> {
    let side = input.side;
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Err("the picture is empty".into());
    }
    let to = match input.pad {
        None => [side, side],
        Some(_) => {
            let long = u64::from(width.max(height));
            let scaled =
                |s: u32| (((u64::from(s) * u64::from(side)) + long / 2) / long).max(1) as u32;
            [scaled(width), scaled(height)]
        }
    };
    let mut small = thumbnail::resize(&DynamicImage::ImageRgb8(image), to, input.filter)?;
    // Turning the small picture is cheaper than turning the original.
    small.apply_orientation(orientation);
    let small = small.into_rgb8();
    let Some(colour) = input.pad else {
        pixels.extend_from_slice(small.as_raw());
        return Ok(());
    };
    let start = pixels.len();
    for _ in 0..side as usize * side as usize {
        pixels.extend_from_slice(&colour);
    }
    let square = &mut pixels[start..];
    let (width, height) = small.dimensions();
    let left = ((side - width) / 2) as usize;
    let top = ((side - height) / 2) as usize;
    let row_length = width as usize * 3;
    for (y, row) in small.as_raw().chunks_exact(row_length).enumerate() {
        let at = ((top + y) * side as usize + left) * 3;
        square[at..at + row_length].copy_from_slice(row);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use fast_image_resize::FilterType;
    use image::codecs::gif::GifEncoder;
    use image::{Frame, Rgb, Rgba};

    use super::*;
    use crate::testing::{TempDir, with_orientation};

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const GREY: [u8; 3] = [128, 128, 128];

    fn input(pad: Option<[u8; 3]>) -> Input {
        Input {
            side: 8,
            bgr: false,
            mean: [0.0; 3],
            std: [1.0; 3],
            filter: FilterType::Bilinear,
            pad,
        }
    }

    fn prepared(pad: Option<[u8; 3]>, data: &[u8]) -> Prepared {
        let dir = TempDir::new(&format!("prepare-{}", blake3::hash(data).to_hex()));
        let path = dir.path().join("picture");
        std::fs::write(&path, data).unwrap();
        prepare(&input(pad), &path, &Gate::default()).unwrap()
    }

    fn pixel(picture: &Prepared, frame: usize, x: usize, y: usize) -> [u8; 3] {
        let frame = picture.frames().nth(frame).unwrap();
        frame[(y * 8 + x) * 3..][..3].try_into().unwrap()
    }

    fn encoded(image: impl Into<DynamicImage>, format: ImageFormat) -> Vec<u8> {
        let mut data = Cursor::new(Vec::new());
        image.into().write_to(&mut data, format).unwrap();
        data.into_inner()
    }

    #[test]
    fn a_picture_keeps_its_shape_on_a_square_or_is_stretched() {
        let wide = encoded(RgbImage::from_pixel(32, 16, Rgb(RED)), ImageFormat::Png);
        let padded = prepared(Some(GREY), &wide);
        assert_eq!(padded.pixels.len(), 8 * 8 * 3);
        assert_eq!(pixel(&padded, 0, 0, 0), GREY);
        assert_eq!(pixel(&padded, 0, 0, 2), RED);
        assert_eq!(pixel(&padded, 0, 7, 5), RED);
        assert_eq!(pixel(&padded, 0, 7, 6), GREY);

        let stretched = prepared(None, &wide);
        assert_eq!(pixel(&stretched, 0, 0, 0), RED);
        assert_eq!(pixel(&stretched, 0, 7, 7), RED);

        // A picture smaller than the square is enlarged to it.
        let tiny = encoded(RgbImage::from_pixel(2, 2, Rgb(BLUE)), ImageFormat::Png);
        assert_eq!(pixel(&prepared(Some(GREY), &tiny), 0, 0, 0), BLUE);
    }

    #[test]
    fn see_through_parts_are_white() {
        let image = RgbaImage::from_pixel(8, 8, Rgba([200, 0, 0, 0]));
        let picture = prepared(Some(GREY), &encoded(image, ImageFormat::Png));
        assert_eq!(pixel(&picture, 0, 4, 4), [255; 3]);
    }

    #[test]
    fn a_photo_is_turned_as_its_exif_data_says() {
        // A red left half. A quarter turn clockwise puts it on top.
        let image = RgbImage::from_fn(64, 32, |x, _| Rgb(if x < 32 { RED } else { BLUE }));
        let jpeg = with_orientation(encoded(image, ImageFormat::Jpeg), 6);
        let picture = prepared(Some(GREY), &jpeg);
        assert_eq!(pixel(&picture, 0, 0, 0), GREY);
        let [r, _, b] = pixel(&picture, 0, 4, 0);
        assert!(r > 200 && b < 60);
        let [r, _, b] = pixel(&picture, 0, 4, 7);
        assert!(b > 200 && r < 60);
    }

    #[test]
    fn frames_are_spread_over_an_animation() {
        assert_eq!(spread(1), [0]);
        assert_eq!(spread(3), [0, 1, 2]);
        assert_eq!(spread(4), [0, 1, 2, 3]);
        assert_eq!(spread(10), [0, 3, 6, 9]);
        assert_eq!(spread(100), [0, 33, 66, 99]);

        let mut data = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut data);
            for i in 0..10u8 {
                let colour = Rgba([i * 25, 0, 0, 255]);
                let frame = Frame::new(RgbaImage::from_pixel(8, 8, colour));
                encoder.encode_frame(frame).unwrap();
            }
        }
        let picture = prepared(None, &data);
        let reds: Vec<u8> = (0..picture.frames().count())
            .map(|frame| pixel(&picture, frame, 0, 0)[0])
            .collect();
        assert_eq!(reds, [0, 75, 150, 225]);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error() {
        let dir = TempDir::new("prepare-broken");
        let path = dir.path().join("picture.png");
        for data in [&b""[..], b"not an image", b"GIF89a"] {
            std::fs::write(&path, data).unwrap();
            assert!(prepare(&input(None), &path, &Gate::default()).is_err());
        }
        let missing = dir.path().join("gone.png");
        assert!(prepare(&input(None), &missing, &Gate::default()).is_err());
    }
}
