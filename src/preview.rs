//! Turns an animated GIF or WebP, or a video, into a small animation that is
//! cheap to play.
//!
//! A preview is as large as a thumbnail and changes no more often than the
//! frame cap it was made with. After the first, a frame holds only the rectangle
//! that changed. Each rectangle is stored as QOI, or as JPEG where that is less
//! than half the size, as it is for dithered and photographic pictures. Both
//! are written and read one frame at a time, so the length of a GIF does not
//! decide how much memory it takes.
//!
//! Layout, all numbers little endian: width and height (`u16`), number of
//! frames (`u32`), then for each frame its duration in milliseconds (`u32`),
//! its codec (`u8`), the rectangle as x, y, width and height (`u16`), the
//! length of the picture (`u32`) and the picture.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::RangeInclusive;
use std::path::Path;
use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat, RgbaImage};

use crate::moving;
use crate::thumbnail::{self, Gate, Result, SIZE};
use crate::video;

/// The most frames a second a preview shows, unless the user chooses another
/// cap.
pub const DEFAULT_FPS: u8 = 20;
/// The caps to choose from. GIFs cannot be faster than 50 frames a second.
pub const FPS: RangeInclusive<u8> = 1..=50;
const QUALITY: u8 = 90;

/// The most of a video a preview holds, from its start. The whole of a long one
/// would take minutes to make and much disk space.
const OF_A_VIDEO: Duration = Duration::from_secs(10);

const QOI: u8 = 0;
const JPEG: u8 = 1;

pub fn is_gif(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"))
}

/// Whether the file may be one that moves, going by its name. A WebP may turn
/// out to hold a single picture, and its preview then does too.
pub fn may_move(path: &Path) -> bool {
    is_gif(path)
        || path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("webp"))
        || video::is_video(path)
}

/// A frame as it is stored, without the duration that is only known once the
/// next one is.
struct Encoded {
    codec: u8,
    rect: [u16; 4],
    data: Vec<u8>,
}

/// Writes the preview of the file at `path` to `out`, showing at most `fps`
/// frames a second. Gives up with an error once `stop` says so.
///
/// A GIF that breaks off part of the way through gets a preview of what comes
/// before, which is what browsers show too.
pub fn make(
    path: &Path,
    memory: &Gate,
    fps: u8,
    stop: &dyn Fn() -> bool,
    out: &mut (impl Write + Seek),
) -> Result<()> {
    if video::is_video(path) {
        let _room = memory.enter(moving::DECODING_A_VIDEO);
        write(of_video(path, fps)?, fps, stop, out)
    } else {
        let frames = moving::frames(path)?;
        let [width, height] = frames.size;
        // The canvas, the frame being read, and the copy handed out.
        let _room = memory.enter(u64::from(width) * u64::from(height) * 4 * 3);
        write(frames, fps, stop, out)
    }
}

/// The start of a video, already no larger than a thumbnail and no faster than
/// the cap.
fn of_video(path: &Path, fps: u8) -> Result<impl Iterator<Item = Result<moving::Frame>>> {
    let info = video::probe(path)?;
    let fps = info.fps.min(f64::from(fps.max(1)));
    let wanted = video::Wanted {
        from: Duration::ZERO,
        length: Some(OF_A_VIDEO),
        size: video::within([info.width, info.height], SIZE),
        fps,
        threads: 2,
    };
    let mut frames = video::Frames::start(path, &info, wanted)?;
    // Whole milliseconds that add up to the true time.
    let at = move |number: u64| (number as f64 * 1000.0 / fps).round() as u64;
    let mut number = 0;
    Ok(std::iter::from_fn(move || {
        let picture = frames.next_frame().transpose()?;
        let delay = at(number + 1) - at(number);
        number += 1;
        Some(
            picture
                .map(|picture| moving::Frame { picture, delay })
                .map_err(Into::into),
        )
    }))
}

fn write(
    frames: impl Iterator<Item = Result<moving::Frame>>,
    fps: u8,
    stop: &dyn Fn() -> bool,
    out: &mut (impl Write + Seek),
) -> Result<()> {
    // The shortest time a frame of the preview stays, in milliseconds, except
    // for the last one of a loop. Rounded up, so that the cap holds.
    let shortest = 1000u64.div_ceil(fps.max(1).into());

    let start = out.stream_position()?;
    // Width, height and number of frames, filled in at the end.
    out.write_all(&[0; 8])?;

    // Time into the file at which the current source frame starts.
    let mut time = 0;
    // The frame not yet written, and when it starts.
    let mut held: Option<(u64, Encoded)> = None;
    let mut shown: Option<RgbaImage> = None;
    let mut count = 0u32;
    for frame in frames {
        if stop() {
            return Err("cancelled".into());
        }
        let frame = match frame {
            Ok(frame) => frame,
            Err(_) if held.is_some() => break,
            Err(error) => return Err(error),
        };
        let end = time + frame.delay;

        // The preview may change again `shortest` after it last did. A source
        // frame that is over by then is left out.
        let earliest = held.as_ref().map_or(0, |&(since, _)| since + shortest);
        if end > earliest {
            let picture = small(frame.picture)?;
            let rect = match &shown {
                None => Some([0, 0, picture.width(), picture.height()]),
                Some(before) => changed(before, &picture),
            };
            // If nothing changed, the held frame simply stays longer.
            if let Some(rect) = rect {
                let since = earliest.max(time);
                if let Some((before, frame)) = held.take() {
                    write_frame(out, since - before, &frame)?;
                }
                held = Some((since, encode(&picture, rect)?));
                count += 1;
                shown = Some(picture);
            }
        }
        time = end;
    }
    let (since, last) = held.ok_or("a file without frames")?;
    write_frame(out, time - since, &last)?;

    let shown = shown.ok_or("a file without frames")?;
    let end = out.stream_position()?;
    out.seek(SeekFrom::Start(start))?;
    out.write_all(&(shown.width() as u16).to_le_bytes())?;
    out.write_all(&(shown.height() as u16).to_le_bytes())?;
    out.write_all(&count.to_le_bytes())?;
    out.seek(SeekFrom::Start(end))?;
    Ok(())
}

fn small(picture: RgbaImage) -> Result<RgbaImage> {
    Ok(thumbnail::shrink(DynamicImage::ImageRgba8(picture), SIZE)?.into_rgba8())
}

/// The smallest rectangle holding every pixel that differs, as x, y, width and
/// height. `None` if the pictures are the same.
pub fn changed(before: &RgbaImage, after: &RgbaImage) -> Option<[u32; 4]> {
    let row = after.width() as usize * 4;
    let (mut left, mut top, mut right, mut bottom) = (row, usize::MAX, 0, 0);
    let rows = after.chunks_exact(row).zip(before.chunks_exact(row));
    for (y, (new, old)) in rows.enumerate() {
        let differs = |x: &usize| new[*x] != old[*x];
        if let Some(first) = (0..row).find(differs) {
            let last = (0..row).rfind(differs).unwrap_or(first);
            left = left.min(first);
            right = right.max(last);
            top = top.min(y);
            bottom = y + 1;
        }
    }
    if bottom == 0 {
        return None;
    }
    let (left, right) = (left as u32 / 4, right as u32 / 4 + 1);
    Some([left, top as u32, right - left, (bottom - top) as u32])
}

fn encode(picture: &RgbaImage, [x, y, width, height]: [u32; 4]) -> Result<Encoded> {
    let part = image::imageops::crop_imm(picture, x, y, width, height).to_image();
    let opaque = part.pixels().all(|pixel| pixel[3] == u8::MAX);
    let part = DynamicImage::ImageRgba8(part);
    let part = if opaque {
        DynamicImage::ImageRgb8(part.to_rgb8())
    } else {
        part
    };
    let mut data = io::Cursor::new(Vec::new());
    part.write_to(&mut data, ImageFormat::Qoi)?;
    let (mut codec, mut data) = (QOI, data.into_inner());
    // JPEG has no alpha.
    if opaque {
        let mut jpeg = Vec::new();
        part.write_with_encoder(JpegEncoder::new_with_quality(&mut jpeg, QUALITY))?;
        if jpeg.len() < data.len() / 2 {
            (codec, data) = (JPEG, jpeg);
        }
    }
    Ok(Encoded {
        codec,
        rect: [x as u16, y as u16, width as u16, height as u16],
        data,
    })
}

fn write_frame(out: &mut impl Write, duration: u64, frame: &Encoded) -> io::Result<()> {
    let duration = u32::try_from(duration).unwrap_or(u32::MAX);
    out.write_all(&duration.to_le_bytes())?;
    out.write_all(&[frame.codec])?;
    for side in frame.rect {
        out.write_all(&side.to_le_bytes())?;
    }
    out.write_all(&(frame.data.len() as u32).to_le_bytes())?;
    out.write_all(&frame.data)
}

/// One step of a preview: the part of the picture that changes, and for how
/// long the picture then stays.
pub struct Frame {
    pub duration: Duration,
    pub x: u32,
    pub y: u32,
    /// 8 bit RGB or RGBA. It replaces what is there, alpha included.
    pub picture: DynamicImage,
}

/// Reads a preview one frame at a time. The first frame covers the whole
/// picture, so playing loops by rewinding.
pub struct Reader<R> {
    input: R,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    read: u32,
    /// Where the first frame is.
    first: u64,
}

impl<R: Read + Seek> Reader<R> {
    /// `input` must be at the start of a preview.
    pub fn new(mut input: R) -> Result<Self> {
        let width = u32::from(u16::from_le_bytes(array(&mut input)?));
        let height = u32::from(u16::from_le_bytes(array(&mut input)?));
        let frames = u32::from_le_bytes(array(&mut input)?);
        if width == 0 || height == 0 || width > SIZE || height > SIZE || frames == 0 {
            return Err("not a preview".into());
        }
        let first = input.stream_position()?;
        Ok(Self {
            input,
            width,
            height,
            frames,
            read: 0,
            first,
        })
    }

    /// The next frame, or `None` after the last one.
    pub fn next_frame(&mut self) -> Result<Option<Frame>> {
        if self.read == self.frames {
            return Ok(None);
        }
        let duration = u32::from_le_bytes(array(&mut self.input)?);
        let [codec] = array(&mut self.input)?;
        let mut rect = [0; 4];
        for side in &mut rect {
            *side = u32::from(u16::from_le_bytes(array(&mut self.input)?));
        }
        let [x, y, width, height] = rect;
        let length = u32::from_le_bytes(array(&mut self.input)?);
        // The most that either codec can need, so that a damaged entry cannot
        // ask for gigabytes.
        if x + width > self.width || y + height > self.height || length > SIZE * SIZE * 5 {
            return Err("a damaged preview".into());
        }
        let mut data = vec![0; length as usize];
        self.input.read_exact(&mut data)?;
        let format = match codec {
            QOI => ImageFormat::Qoi,
            JPEG => ImageFormat::Jpeg,
            _ => return Err("an unknown codec".into()),
        };
        let picture = image::load_from_memory_with_format(&data, format)?;
        if (picture.width(), picture.height()) != (width, height) {
            return Err("a damaged preview".into());
        }
        self.read += 1;
        Ok(Some(Frame {
            duration: Duration::from_millis(duration.into()),
            x,
            y,
            picture,
        }))
    }

    pub fn input_mut(&mut self) -> &mut R {
        &mut self.input
    }

    /// Starts again at the first frame.
    pub fn rewind(&mut self) -> io::Result<()> {
        self.input.seek(SeekFrom::Start(self.first))?;
        self.read = 0;
        Ok(())
    }
}

fn array<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The frames of a preview as they look on screen, with their durations in
/// milliseconds.
#[cfg(test)]
pub fn play(reader: &mut Reader<impl Read + Seek>) -> Vec<(u64, RgbaImage)> {
    let mut canvas = RgbaImage::new(reader.width, reader.height);
    let mut shown = Vec::new();
    while let Some(frame) = reader.next_frame().unwrap() {
        image::imageops::replace(
            &mut canvas,
            &frame.picture.to_rgba8(),
            frame.x.into(),
            frame.y.into(),
        );
        shown.push((frame.duration.as_millis() as u64, canvas.clone()));
    }
    shown
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use gif::{DisposalMethod, Encoder};

    use super::*;
    use crate::testing::TempDir;

    const CLEAR: u8 = 0;
    const RED: u8 = 1;
    const GREEN: u8 = 2;
    const BLUE: u8 = 3;
    const PALETTE: [u8; 12] = [0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255];

    /// A frame of one colour, `left` pixels in. The delay is in hundredths of
    /// a second.
    struct Source {
        left: u16,
        width: u16,
        colour: u8,
        delay: u16,
        dispose: DisposalMethod,
    }

    fn whole(colour: u8, delay: u16) -> Source {
        Source {
            left: 0,
            width: 8,
            colour,
            delay,
            dispose: DisposalMethod::Keep,
        }
    }

    /// An 8 by 2 GIF.
    fn gif(frames: &[Source]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut encoder = Encoder::new(&mut data, 8, 2, &PALETTE).unwrap();
        for source in frames {
            let pixels = vec![source.colour; usize::from(source.width) * 2];
            encoder
                .write_frame(&gif::Frame {
                    left: source.left,
                    width: source.width,
                    height: 2,
                    delay: source.delay,
                    dispose: source.dispose,
                    transparent: Some(CLEAR),
                    buffer: pixels.into(),
                    ..gif::Frame::default()
                })
                .unwrap();
        }
        drop(encoder);
        data
    }

    fn preview(label: &str, data: &[u8]) -> Result<Reader<Cursor<Vec<u8>>>> {
        capped(label, data, DEFAULT_FPS)
    }

    fn capped(label: &str, data: &[u8], fps: u8) -> Result<Reader<Cursor<Vec<u8>>>> {
        let dir = TempDir::new(label);
        let path = dir.path().join("a.gif");
        std::fs::write(&path, data).unwrap();
        let mut out = Cursor::new(Vec::new());
        make(&path, &Gate::default(), fps, &|| false, &mut out)?;
        out.set_position(0);
        Reader::new(out)
    }

    /// The colour of every second column, as one letter each.
    fn colours(picture: &RgbaImage) -> String {
        (0..picture.width())
            .step_by(2)
            .map(|x| match picture.get_pixel(x, 0).0 {
                [_, _, _, 0] => '.',
                [r, g, b, _] if r > g && r > b => 'r',
                [r, g, b, _] if g > r && g > b => 'g',
                _ => 'b',
            })
            .collect()
    }

    fn played(label: &str, frames: &[Source]) -> Vec<(u64, String)> {
        let mut reader = preview(label, &gif(frames)).unwrap();
        play(&mut reader)
            .iter()
            .map(|(duration, picture)| (*duration, colours(picture)))
            .collect()
    }

    fn durations(label: &str, delays: &[u16]) -> Vec<u64> {
        // Each frame differs from the one before, so none are merged.
        let frames: Vec<_> = delays
            .iter()
            .enumerate()
            .map(|(number, &delay)| whole([RED, GREEN, BLUE][number % 3], delay))
            .collect();
        played(label, &frames).iter().map(|frame| frame.0).collect()
    }

    #[test]
    fn slow_gifs_keep_their_own_timing() {
        assert_eq!(durations("slow", &[5, 30, 7, 200]), [50, 300, 70, 2000]);
    }

    #[test]
    fn delays_too_short_for_browsers_become_a_tenth_of_a_second() {
        assert_eq!(durations("short", &[0, 1, 5]), [100, 100, 50]);
    }

    #[test]
    fn fast_gifs_are_capped_without_changing_their_speed() {
        // 50 frames a second for one second.
        let fast = durations("fast", &[2; 50]);
        assert!(
            fast[..fast.len() - 1].iter().all(|&ms| ms >= 50),
            "{fast:?}"
        );
        assert!(fast.len() <= 20, "{fast:?}");
        assert_eq!(fast.iter().sum::<u64>(), 1000);

        // 25 frames a second: one in five is left out.
        let film = durations("film", &[4; 25]);
        assert_eq!(film.len(), 20);
        assert_eq!(film.iter().sum::<u64>(), 1000);
    }

    #[test]
    fn the_cap_can_be_chosen() {
        // 50 frames a second for one second.
        let frames: Vec<_> = (0..50)
            .map(|number| whole([RED, GREEN, BLUE][number % 3], 2))
            .collect();
        let data = gif(&frames);
        for (fps, count) in [(1, 1), (10, 10), (25, 25), (50, 50)] {
            let mut reader = capped("cap", &data, fps).unwrap();
            let shown = play(&mut reader);
            assert_eq!(shown.len(), count, "{fps}");
            assert_eq!(shown.iter().map(|frame| frame.0).sum::<u64>(), 1000);
        }
    }

    #[test]
    fn a_long_frame_among_short_ones_is_not_lost() {
        let frames = [
            whole(RED, 2),
            whole(GREEN, 2),
            whole(BLUE, 100),
            whole(RED, 10),
        ];
        assert_eq!(
            played("long", &frames),
            [
                (50, "rrrr".to_owned()),
                (990, "bbbb".to_owned()),
                (100, "rrrr".to_owned()),
            ]
        );
    }

    #[test]
    fn frames_that_change_nothing_only_add_time() {
        let frames = [whole(RED, 10), whole(RED, 10), whole(GREEN, 10)];
        assert_eq!(
            played("same", &frames),
            [(200, "rrrr".to_owned()), (100, "gggg".to_owned())]
        );
    }

    #[test]
    fn each_disposal_method_is_followed() {
        let part = |left, colour, dispose| Source {
            left,
            width: 2,
            colour,
            delay: 10,
            dispose,
        };
        let frames = [
            whole(RED, 10),
            // Stays.
            part(0, GREEN, DisposalMethod::Keep),
            // Cleared to transparent afterwards.
            part(2, BLUE, DisposalMethod::Background),
            // Undone afterwards.
            part(4, GREEN, DisposalMethod::Previous),
            // Changes nothing itself, so shows what the others left behind.
            part(6, CLEAR, DisposalMethod::Keep),
        ];
        let shown: Vec<_> = played("dispose", &frames)
            .into_iter()
            .map(|frame| frame.1)
            .collect();
        assert_eq!(shown, ["rrrr", "grrr", "gbrr", "g.gr", "g.rr"]);
    }

    #[test]
    fn large_gifs_are_shrunk_and_play_again_after_rewinding() {
        let mut data = Vec::new();
        let mut encoder = Encoder::new(&mut data, 600, 300, &PALETTE).unwrap();
        for colour in [RED, BLUE] {
            encoder
                .write_frame(&gif::Frame {
                    width: 600,
                    height: 300,
                    delay: 10,
                    buffer: vec![colour; 600 * 300].into(),
                    ..gif::Frame::default()
                })
                .unwrap();
        }
        drop(encoder);

        let mut reader = preview("large", &data).unwrap();
        assert_eq!((reader.width, reader.height, reader.frames), (256, 128, 2));
        let first = play(&mut reader);
        reader.rewind().unwrap();
        assert_eq!(play(&mut reader), first);
        assert_eq!(colours(&first[1].1), "b".repeat(128));
    }

    #[test]
    fn noisy_frames_are_stored_as_jpeg_and_flat_ones_as_qoi() {
        let noise = RgbaImage::from_fn(64, 64, |x, y| {
            let n = (x * 7919 + y * 104_729 + x * y * 31) % 251;
            image::Rgba([120 + (n % 23) as u8, 90 + (n % 31) as u8, 60, 255])
        });
        let flat = RgbaImage::from_pixel(64, 64, image::Rgba([10, 20, 30, 255]));
        assert_eq!(encode(&noise, [0, 0, 64, 64]).unwrap().codec, JPEG);
        assert_eq!(encode(&flat, [0, 0, 64, 64]).unwrap().codec, QOI);
    }

    #[test]
    fn a_cut_off_gif_keeps_its_first_frames() {
        let data = gif(&[whole(RED, 10), whole(GREEN, 10)]);
        let cut = &data[..data.len() - 6];
        let mut reader = preview("cut", cut).unwrap();
        assert_eq!(colours(&play(&mut reader)[0].1), "rrrr");

        assert!(preview("empty", b"GIF89a").is_err());
        assert!(preview("not-a-gif", b"not an image").is_err());
    }
}
