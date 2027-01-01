//! Turns one image file into a small still picture.
//!
//! Originals are only ever read.

use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::path::Path;
use std::sync::{Condvar, Mutex};

use fast_image_resize as fr;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage, RgbaImage};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::{DecoderOptions, JpegScale};

use crate::{moving, video};

/// Length of the longer side of a thumbnail, in pixels. Smaller originals are
/// not enlarged.
pub const SIZE: u32 = 256;

/// The most memory that originals being decoded at the same time may need, as
/// estimated from their dimensions. One image that needs more than this is
/// decoded on its own.
const DECODING_BUDGET: u64 = 256_000_000;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Makes the thumbnail of the file at `path`: the first frame if it moves, or
/// of a video one from near its start, turned the way its EXIF data says, as 8
/// bit RGB or RGBA.
pub fn make(path: &Path, memory: &Gate) -> Result<DynamicImage> {
    if video::is_video(path) {
        let _room = memory.enter(moving::DECODING_A_VIDEO);
        let frame = video::poster(path, SIZE)?;
        return finish(DynamicImage::ImageRgba8(frame), Orientation::NoTransforms);
    }
    let mut start = Vec::new();
    File::open(path)?.take(16).read_to_end(&mut start)?;
    // Go by the contents, because extensions are sometimes wrong.
    let format = image::guess_format(&start)?;

    if format == image::ImageFormat::Jpeg {
        let data = std::fs::read(path)?;
        if let Some(thumbnail) = small_jpeg(&data, memory) {
            return Ok(thumbnail);
        }
        return full(ImageReader::with_format(Cursor::new(data), format), memory);
    }
    let file = BufReader::new(File::open(path)?);
    full(ImageReader::with_format(file, format), memory)
}

/// Decodes the whole image and then shrinks it.
fn full(
    reader: ImageReader<impl std::io::BufRead + std::io::Seek>,
    memory: &Gate,
) -> Result<DynamicImage> {
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // Twice, for the copies made while converting and resizing.
    let _room = memory.enter(decoder.total_bytes().saturating_mul(2));
    let image = DynamicImage::from_decoder(decoder)?;
    finish(image, orientation)
}

/// Decodes a JPEG at a fraction of its size, which is quicker and takes much
/// less memory. `None` if it has to be decoded whole, or cannot be read this
/// way.
fn small_jpeg(data: &[u8], memory: &Gate) -> Option<DynamicImage> {
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(usize::from(u16::MAX))
        .set_max_height(usize::from(u16::MAX))
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(data), options);
    decoder.decode_headers().ok()?;
    // Other colour spaces, such as CMYK, are left to the full decoder.
    if !matches!(
        decoder.input_colorspace()?,
        ColorSpace::YCbCr | ColorSpace::RGB | ColorSpace::Luma
    ) {
        return None;
    }
    let info = decoder.info()?;
    let long = usize::from(info.width.max(info.height));
    // The smallest fraction that is still at least as large as the thumbnail.
    let scale = [
        JpegScale::Eighth,
        JpegScale::Quarter,
        JpegScale::ThreeEighths,
        JpegScale::Half,
        JpegScale::FiveEighths,
        JpegScale::ThreeQuarters,
        JpegScale::SevenEighths,
    ]
    .into_iter()
    .find(|scale| (long * scale.numerator()).div_ceil(scale.denominator()) >= SIZE as usize)?;
    let orientation = decoder
        .exif()
        .and_then(|exif| Orientation::from_exif_chunk(exif))
        .unwrap_or(Orientation::NoTransforms);

    // A progressive JPEG keeps its full size data while it is decoded.
    let _room = memory.enter(u64::from(info.width) * u64::from(info.height) * 4);
    let (width, height) = decoder.scaled_dimensions(scale)?;
    let mut pixels = vec![0; decoder.scaled_output_buffer_size(scale)?];
    decoder.decode_scaled_into(scale, &mut pixels).ok()?;
    let image = RgbImage::from_raw(width as u32, height as u32, pixels)?;
    finish(DynamicImage::ImageRgb8(image), orientation).ok()
}

/// Shrinks a decoded original and turns it the right way up.
fn finish(image: DynamicImage, orientation: Orientation) -> Result<DynamicImage> {
    let image = if image.color().has_alpha() {
        DynamicImage::ImageRgba8(image.into_rgba8())
    } else {
        DynamicImage::ImageRgb8(image.into_rgb8())
    };
    let mut image = shrink(image, SIZE)?;
    // Turning the small picture is cheaper than turning the original.
    image.apply_orientation(orientation);
    // Many PNGs have an alpha channel that hides nothing, and an opaque
    // thumbnail is much smaller on disk.
    if let DynamicImage::ImageRgba8(rgba) = &image
        && rgba.pixels().all(|pixel| pixel[3] == u8::MAX)
    {
        image = DynamicImage::ImageRgb8(image.to_rgb8());
    }
    Ok(image)
}

/// Scales an 8 bit RGB or RGBA image down until its longer side is `size`.
pub fn shrink(image: DynamicImage, size: u32) -> Result<DynamicImage> {
    let (width, height) = (image.width(), image.height());
    let long = width.max(height);
    if long <= size {
        return Ok(image);
    }
    let scaled = |side: u32| {
        let side = (u64::from(side) * u64::from(size) + u64::from(long) / 2) / u64::from(long);
        (side as u32).max(1)
    };
    let to = [scaled(width), scaled(height)];
    let image = match image {
        DynamicImage::ImageRgb8(_) | DynamicImage::ImageRgba8(_) => image,
        other => DynamicImage::ImageRgba8(other.into_rgba8()),
    };
    resize(&image, to, fr::FilterType::CatmullRom)
}

/// Scales an 8 bit RGB or RGBA image to `to`, which neither side of may be 0.
pub fn resize(image: &DynamicImage, to: [u32; 2], filter: fr::FilterType) -> Result<DynamicImage> {
    let [to_width, to_height] = to;
    let options = fr::ResizeOptions::new().resize_alg(fr::ResizeAlg::Convolution(filter));
    // The resizer weights colours by alpha, so that the colour of transparent
    // pixels does not bleed into the edges.
    let resize = |pixels: &[u8], kind: fr::PixelType| -> Result<Vec<u8>> {
        let source = fr::images::ImageRef::new(image.width(), image.height(), pixels, kind)?;
        let mut target = fr::images::Image::new(to_width, to_height, kind);
        fr::Resizer::new().resize(&source, &mut target, &options)?;
        Ok(target.into_vec())
    };
    let resized = match image {
        DynamicImage::ImageRgb8(rgb) => {
            let pixels = resize(rgb.as_raw(), fr::PixelType::U8x3)?;
            RgbImage::from_raw(to_width, to_height, pixels).map(DynamicImage::ImageRgb8)
        }
        DynamicImage::ImageRgba8(rgba) => {
            let pixels = resize(rgba.as_raw(), fr::PixelType::U8x4)?;
            RgbaImage::from_raw(to_width, to_height, pixels).map(DynamicImage::ImageRgba8)
        }
        _ => return Err("only 8 bit RGB and RGBA can be resized".into()),
    };
    Ok(resized.ok_or("the resized image has the wrong length")?)
}

/// Holds back decoding while the originals already being decoded use up
/// [`DECODING_BUDGET`].
#[derive(Default)]
pub struct Gate {
    used: Mutex<u64>,
    freed: Condvar,
}

/// Room taken in a [`Gate`], given back when dropped.
pub struct Room<'a> {
    gate: &'a Gate,
    bytes: u64,
}

impl Gate {
    pub fn enter(&self, bytes: u64) -> Room<'_> {
        let mut used = self
            .used
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        while *used > 0 && used.saturating_add(bytes) > DECODING_BUDGET {
            used = self
                .freed
                .wait(used)
                .unwrap_or_else(|poison| poison.into_inner());
        }
        *used = used.saturating_add(bytes);
        Room { gate: self, bytes }
    }
}

impl Drop for Room<'_> {
    fn drop(&mut self) {
        let mut used = self
            .gate
            .used
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *used = used.saturating_sub(self.bytes);
        self.gate.freed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use image::codecs::gif::GifEncoder;
    use image::{Frame, ImageFormat, Rgb, Rgba};

    use super::*;
    use crate::testing::{TempDir, with_orientation};

    fn thumbnail(dir: &TempDir, name: &str, data: &[u8]) -> Result<DynamicImage> {
        let path = dir.path().join(name);
        std::fs::write(&path, data).unwrap();
        make(&path, &Gate::default())
    }

    fn encoded(image: impl Into<DynamicImage>, format: ImageFormat) -> Vec<u8> {
        let mut data = Cursor::new(Vec::new());
        image.into().write_to(&mut data, format).unwrap();
        data.into_inner()
    }

    /// A red left half and a blue right half.
    fn two_colours(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, _| {
            Rgb(if x < width / 2 {
                [220, 30, 30]
            } else {
                [30, 30, 220]
            })
        })
    }

    fn is_red(image: &DynamicImage, x: u32, y: u32) -> bool {
        let [r, _, b] = image.to_rgb8().get_pixel(x, y).0;
        r > 150 && b < 100
    }

    #[test]
    fn the_longer_side_becomes_the_thumbnail_size() {
        let dir = TempDir::new("sizes");
        for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP] {
            for (size, expected) in [
                // Decoded at a fraction of its size if a JPEG.
                ((2000, 1000), (256, 128)),
                ((600, 1200), (128, 256)),
                // Too small for a fraction.
                ((270, 90), (256, 85)),
                // Never enlarged.
                ((100, 40), (100, 40)),
                ((4000, 1), (256, 1)),
            ] {
                let data = encoded(two_colours(size.0, size.1), format);
                let made = thumbnail(&dir, "image", &data).unwrap();
                assert_eq!((made.width(), made.height()), expected, "{format:?}");
                assert!(!made.color().has_alpha());
                assert!(is_red(&made, 0, 0));
                assert!(!is_red(&made, made.width() - 1, 0));
            }
        }
    }

    /// A JPEG with EXIF data that says how to turn it.
    fn oriented_jpeg(image: RgbImage, orientation: u8) -> Vec<u8> {
        with_orientation(encoded(image, ImageFormat::Jpeg), orientation)
    }

    #[test]
    fn photos_are_turned_the_way_their_exif_data_says() {
        let dir = TempDir::new("orientation");
        // Both decoders: one original large enough for a fraction, one not.
        for (width, height) in [(1024, 512), (200, 100)] {
            // 6 is a quarter turn clockwise, so left becomes top.
            let data = oriented_jpeg(two_colours(width, height), 6);
            let made = thumbnail(&dir, "photo.jpg", &data).unwrap();
            assert!(made.height() == 2 * made.width(), "{width}");
            assert!(is_red(&made, 0, 0));
            assert!(!is_red(&made, 0, made.height() - 1));
        }
    }

    #[test]
    fn only_alpha_that_hides_something_is_kept() {
        let dir = TempDir::new("alpha");
        let mut image = RgbaImage::from_pixel(512, 512, Rgba([0, 200, 0, 255]));
        let opaque = thumbnail(&dir, "a.png", &encoded(image.clone(), ImageFormat::Png)).unwrap();
        assert!(!opaque.color().has_alpha());

        for x in 0..256 {
            for y in 0..512 {
                // Red, but invisible.
                image.put_pixel(x, y, Rgba([255, 0, 0, 0]));
            }
        }
        let made = thumbnail(&dir, "b.png", &encoded(image, ImageFormat::Png)).unwrap();
        let made = made.as_rgba8().unwrap();
        assert_eq!(made.get_pixel(10, 10)[3], 0);
        // The invisible colour must not tint the edge.
        for x in 120..136 {
            let [r, g, _, a] = made.get_pixel(x, 10).0;
            assert!(a == 0 || (r < 10 && g > 190), "{x}: {r} {g} {a}");
        }
    }

    #[test]
    fn a_gif_shows_its_first_frame() {
        let dir = TempDir::new("gif");
        let mut data = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut data);
            for colour in [[220, 30, 30, 255], [30, 30, 220, 255]] {
                let frame = Frame::new(RgbaImage::from_pixel(32, 32, Rgba(colour)));
                encoder.encode_frame(frame).unwrap();
            }
        }
        let made = thumbnail(&dir, "a.gif", &data).unwrap();
        assert!(is_red(&made, 16, 16));
    }

    #[test]
    fn a_file_is_read_by_its_contents_and_broken_ones_are_errors() {
        let dir = TempDir::new("contents");
        let png = encoded(two_colours(64, 64), ImageFormat::Png);
        assert!(thumbnail(&dir, "really-a-png.jpg", &png).is_ok());

        let jpeg = encoded(two_colours(1000, 1000), ImageFormat::Jpeg);
        for data in [&b""[..], b"not an image", &png[..40], &jpeg[..10]] {
            assert!(thumbnail(&dir, "broken.jpg", data).is_err());
        }
    }
}
