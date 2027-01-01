//! What the library records about a file's contents, found without decoding
//! the picture.

use std::fs::File;
use std::io::{self, Cursor};
use std::path::Path;
use std::time::Duration;

use image::metadata::Orientation;
use image::{ImageDecoder, ImageFormat, ImageReader};

use crate::library::{ContentHash, Kind, NewPicture};
use crate::{moving, video};

/// Describes the file at `path`, whose contents are `data`. One that cannot be
/// read as an image is still recorded, with no dimensions.
pub fn describe(path: &Path, data: &[u8]) -> NewPicture {
    let format = image::guess_format(data)
        .ok()
        .or_else(|| ImageFormat::from_path(path).ok());
    let kind = match format {
        Some(ImageFormat::Png) => Kind::Png,
        Some(ImageFormat::WebP) => Kind::Webp,
        Some(ImageFormat::Gif) => Kind::Gif,
        _ => Kind::Jpeg,
    };
    let [width, height] = dimensions(data).unwrap_or_default();
    let duration = match kind {
        Kind::Gif => gif_length(data),
        Kind::Webp => webp_length(data),
        Kind::Jpeg | Kind::Png | Kind::Mp4 | Kind::Webm => None,
    };
    NewPicture {
        hash: ContentHash::of(data),
        size: data.len() as u64,
        width,
        height,
        kind,
        duration,
        added: None,
    }
}

/// Describes a video. It is read a piece at a time, as it may be larger than
/// memory should hold. One that cannot be read as a video, or that cannot be
/// looked into because FFmpeg is missing, is still recorded, with no
/// dimensions.
pub fn describe_video(path: &Path) -> io::Result<NewPicture> {
    let size = File::open(path)?.metadata()?.len();
    let hash = ContentHash::of_file(path)?;
    // By its contents, as a name may be wrong.
    let mut start = [0; 4];
    io::Read::read(&mut File::open(path)?, &mut start)?;
    let kind = match start {
        [0x1A, 0x45, 0xDF, 0xA3] => Kind::Webm,
        _ => Kind::Mp4,
    };
    let info = video::probe(path)
        .inspect_err(|error| eprintln!("no details of {}: {error}", path.display()))
        .ok();
    Ok(NewPicture {
        hash,
        size,
        width: info.map_or(0, |info| info.width),
        height: info.map_or(0, |info| info.height),
        kind,
        duration: info.and_then(|info| info.duration),
        added: None,
    })
}

/// Width and height as the picture is shown, which is turned if its EXIF data
/// says so.
fn dimensions(data: &[u8]) -> Option<[u32; 2]> {
    let mut decoder = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    let turned = matches!(
        decoder.orientation().unwrap_or(Orientation::NoTransforms),
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    Some(if turned {
        [height, width]
    } else {
        [width, height]
    })
}

/// How long a frame shows for, in milliseconds, as browsers have it: one that
/// asks for almost no time gets a tenth of a second.
fn shown_for(milliseconds: u64) -> u64 {
    if milliseconds <= 10 {
        100
    } else {
        milliseconds
    }
}

/// The length of one loop, if there is more than one frame.
fn length(delays: impl Iterator<Item = u64>) -> Option<Duration> {
    let (frames, total) = delays.fold((0, 0), |(frames, total), delay| {
        (frames + 1, total + shown_for(delay))
    });
    (frames > 1).then(|| Duration::from_millis(total))
}

fn gif_length(data: &[u8]) -> Option<Duration> {
    let mut options = gif::DecodeOptions::new();
    options.skip_frame_decoding(true);
    let mut reader = options.read_info(Cursor::new(data)).ok()?;
    length(std::iter::from_fn(|| {
        // In hundredths of a second.
        let frame = reader.next_frame_info().ok()??;
        Some(u64::from(frame.delay) * 10)
    }))
}

fn webp_length(data: &[u8]) -> Option<Duration> {
    length(moving::webp_delays(data))
}

#[cfg(test)]
mod tests {
    use image::{DynamicImage, Rgb, RgbImage};

    use super::*;
    use crate::testing::with_orientation;

    fn encoded(format: ImageFormat) -> Vec<u8> {
        let picture = DynamicImage::ImageRgb8(RgbImage::from_pixel(8, 4, Rgb([1, 2, 3])));
        let mut data = Cursor::new(Vec::new());
        picture.write_to(&mut data, format).unwrap();
        data.into_inner()
    }

    fn gif(delays: &[u16]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut encoder = gif::Encoder::new(&mut data, 3, 2, &[0, 0, 0, 9, 9, 9]).unwrap();
        for &delay in delays {
            let frame = gif::Frame {
                width: 3,
                height: 2,
                delay,
                buffer: vec![1; 6].into(),
                ..gif::Frame::default()
            };
            encoder.write_frame(&frame).unwrap();
        }
        drop(encoder);
        data
    }

    #[test]
    fn reads_the_kind_and_the_dimensions_from_the_contents() {
        let described = |name: &str, data: &[u8]| {
            let picture = describe(Path::new(name), data);
            (picture.kind, picture.width, picture.height)
        };
        // Whatever the name says.
        let png = encoded(ImageFormat::Png);
        assert_eq!(described("a.jpg", &png), (Kind::Png, 8, 4));
        let jpeg = encoded(ImageFormat::Jpeg);
        assert_eq!(described("a.jpg", &jpeg), (Kind::Jpeg, 8, 4));
        // Turned a quarter.
        let turned = with_orientation(jpeg, 6);
        assert_eq!(described("a.jpg", &turned), (Kind::Jpeg, 4, 8));
        let webp = encoded(ImageFormat::WebP);
        assert_eq!(described("a.webp", &webp), (Kind::Webp, 8, 4));
        assert_eq!(described("a.webp", b"broken"), (Kind::Webp, 0, 0));
        let picture = describe(Path::new("a.png"), &png);
        assert_eq!(picture.hash, ContentHash::of(&png));
        assert_eq!((picture.size, picture.duration), (png.len() as u64, None));
    }

    #[test]
    fn a_gif_that_moves_has_a_length() {
        let length = |delays| describe(Path::new("a.gif"), &gif(delays)).duration;
        // One frame does not move.
        assert_eq!(length(&[50]), None);
        assert_eq!(length(&[20, 30]), Some(Duration::from_millis(500)));
        assert_eq!(length(&[0, 1, 2]), Some(Duration::from_millis(220)));
    }

    #[test]
    fn an_animated_webp_has_a_length() {
        let chunk = |name: &[u8], body: &[u8]| {
            let mut chunk = name.to_vec();
            chunk.extend((body.len() as u32).to_le_bytes());
            chunk.extend(body);
            chunk.extend(std::iter::repeat_n(0, body.len() % 2));
            chunk
        };
        let frame = |delay: u8| {
            let mut body = [0; 17];
            body[12] = delay;
            chunk(b"ANMF", &body)
        };
        let mut data = b"RIFF\0\0\0\0WEBP".to_vec();
        data.extend(chunk(b"VP8X", &[0; 10]));
        data.extend(frame(40));
        data.extend(frame(60));
        assert_eq!(webp_length(&data), Some(Duration::from_millis(100)));
        assert_eq!(webp_length(&data[..data.len() - 30]), None);
        assert_eq!(webp_length(&encoded(ImageFormat::WebP)), None);
    }
}
