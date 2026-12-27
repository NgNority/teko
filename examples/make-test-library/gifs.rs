//! The animated GIFs. Each shows its number, a bouncing ball and a bar that
//! fills once per loop, so that wrong playback can be seen.
//!
//! They differ in how frames are stored, which a preview has to get right.

use std::borrow::Cow;

use gif::{DisposalMethod, Encoder, Frame, Repeat};

use crate::draw::{self, Canvas};
use crate::rng::Rng;
use crate::{Options, Result};

/// Palette index 0 is transparent in every GIF.
pub const CLEAR: u8 = 0;
const BLACK: u8 = 1;
const WHITE: u8 = 2;
const BALL: u8 = 3;
const BAR: u8 = 4;
/// The background colours follow the fixed ones.
const BACKGROUND: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Every frame is a whole opaque picture.
    Full,
    /// Frames hold only the pixels that changed since the one before.
    Changes,
    /// A transparent background, cleared after every frame.
    Transparent,
    /// Frames are drawn over the first one and then undone.
    Overlay,
}

pub struct Gif {
    pub width: u32,
    pub height: u32,
    pub kind: Kind,
    /// How long each frame shows, in hundredths of a second.
    pub delays: Vec<u16>,
    palette: Vec<u8>,
    number: usize,
    stripe: u32,
    radius: i64,
    start: (i64, i64),
    speed: (i64, i64),
}

impl Gif {
    pub fn new(options: Options, number: usize) -> Self {
        let mut rng = Rng::for_file(options.seed, 2, number);

        // One GIF in ten is long, and one in twenty is large.
        let long_side = if number % 20 == 7 {
            rng.range(1000, 1400)
        } else if rng.below(4) == 0 {
            rng.range(500, 800)
        } else {
            rng.range(200, 500)
        };
        let frames = if number % 10 == 5 {
            rng.range(200, 400)
        } else if rng.below(4) == 0 {
            rng.range(30, 90)
        } else {
            rng.range(4, 30)
        };
        let (width, height) = draw::dimensions(&mut rng, long_side, options.shrink);

        // Most GIFs keep one frame time; the rest change it from frame to frame.
        let varied = rng.below(10) < 3;
        let steady = rng.pick(&[2, 3, 4, 5, 8, 10, 20, 50]);
        let delays = (0..frames)
            .map(|_| {
                if varied {
                    rng.range(2, 30) as u16
                } else {
                    steady
                }
            })
            .collect();

        let kind = [Kind::Overlay, Kind::Full, Kind::Changes, Kind::Transparent][number % 4];

        let mut palette = vec![0, 0, 0, 0, 0, 0, 255, 255, 255, 230, 50, 60, 40, 200, 120];
        for _ in BACKGROUND..16 {
            let [r, g, b, ..] = rng.next().to_le_bytes();
            palette.extend([r, g, b]);
        }

        let radius = i64::from(width.min(height) / 8).max(2);
        let start = (i64::from(rng.below(width)), i64::from(rng.below(height)));
        let speed = (
            i64::from(rng.range(width / 40 + 1, width / 12 + 1)),
            i64::from(rng.range(height / 40 + 1, height / 12 + 1)),
        );

        Self {
            width,
            height,
            kind,
            delays,
            palette,
            number,
            stripe: (width.min(height) / 6).max(1),
            radius,
            start,
            speed,
        }
    }

    /// What should be on screen during frame `frame`.
    pub fn picture(&self, frame: usize) -> Canvas<u8> {
        let mut canvas = self.background();
        // An overlay GIF's first frame is the bare background it returns to.
        if self.kind == Kind::Overlay && frame == 0 {
            return canvas;
        }
        let (width, height) = (i64::from(self.width), i64::from(self.height));
        let step = frame as i64;
        let x = bounce(self.start.0 + step * self.speed.0, width - 1);
        let y = bounce(self.start.1 + step * self.speed.1, height - 1);
        canvas.ellipse(x, y, self.radius, self.radius, BLACK);
        let inner = self.radius * 3 / 4;
        canvas.ellipse(x, y, inner, inner, BALL);

        let thickness = (height / 20).max(2);
        let filled = width * (step + 1) / self.delays.len() as i64;
        canvas.rect(0, height - thickness, filled, thickness, BAR);
        canvas
    }

    fn background(&self) -> Canvas<u8> {
        let mut canvas = Canvas::new(self.width, self.height, CLEAR);
        if self.kind != Kind::Transparent {
            for y in 0..self.height {
                for (x, pixel) in canvas.row_mut(y).iter_mut().enumerate() {
                    let band = (x as u32 + y) / self.stripe;
                    *pixel = BACKGROUND + (band % u32::from(16 - BACKGROUND)) as u8;
                }
            }
        }
        canvas.number(self.number, BLACK, WHITE);
        canvas
    }

    fn write(&self) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        let (width, height) = (self.width as u16, self.height as u16);
        let mut encoder = Encoder::new(&mut data, width, height, &self.palette)?;
        encoder.set_repeat(Repeat::Infinite)?;

        // The picture that the next frame is drawn on top of.
        let mut under: Option<Canvas<u8>> = None;
        for (index, &delay) in self.delays.iter().enumerate() {
            let picture = self.picture(index);
            let mut frame = match (self.kind, &under) {
                (Kind::Changes | Kind::Overlay, Some(under)) => changed(under, &picture),
                _ => Frame {
                    width,
                    height,
                    buffer: Cow::Borrowed(&picture.pixels[..]),
                    ..Frame::default()
                },
            };
            frame.delay = delay;
            frame.transparent = Some(CLEAR);
            frame.dispose = match self.kind {
                Kind::Transparent => DisposalMethod::Background,
                Kind::Overlay if index > 0 => DisposalMethod::Previous,
                _ => DisposalMethod::Keep,
            };
            encoder.write_frame(&frame)?;
            drop(frame);

            match self.kind {
                Kind::Changes => under = Some(picture),
                Kind::Overlay if index == 0 => under = Some(picture),
                _ => {}
            }
        }
        drop(encoder);
        Ok(data)
    }
}

/// The smallest frame that turns `under` into `picture`.
fn changed(under: &Canvas<u8>, picture: &Canvas<u8>) -> Frame<'static> {
    let width = picture.width as usize;
    let (mut left, mut top, mut right, mut bottom) = (width, usize::MAX, 0, 0);
    let rows = picture.pixels.chunks(width).zip(under.pixels.chunks(width));
    for (y, (new, old)) in rows.enumerate() {
        let differs = |x: &usize| new[*x] != old[*x];
        if let Some(first) = (0..width).find(differs) {
            let last = (0..width).rfind(differs).unwrap_or(first);
            left = left.min(first);
            right = right.max(last + 1);
            top = top.min(y);
            bottom = y + 1;
        }
    }
    // A frame cannot be empty, so an unchanged picture stores one clear pixel.
    if right == 0 {
        (left, top, right, bottom) = (0, 0, 1, 1);
    }

    let mut buffer = Vec::with_capacity((right - left) * (bottom - top));
    for y in top..bottom {
        for index in y * width + left..y * width + right {
            let pixel = picture.pixels[index];
            buffer.push(if pixel == under.pixels[index] {
                CLEAR
            } else {
                pixel
            });
        }
    }
    Frame {
        left: left as u16,
        top: top as u16,
        width: (right - left) as u16,
        height: (bottom - top) as u16,
        buffer: Cow::Owned(buffer),
        ..Frame::default()
    }
}

/// Folds a steadily growing position back and forth between 0 and `max`.
fn bounce(position: i64, max: i64) -> i64 {
    let max = max.max(1);
    let folded = position % (2 * max);
    if folded > max {
        2 * max - folded
    } else {
        folded
    }
}

/// The file name and contents of GIF `number`, counting from 1.
pub fn encode(options: Options, number: usize) -> Result<(String, Vec<u8>)> {
    let data = Gif::new(options, number).write()?;
    Ok((format!("gif-{number:04}.gif"), data))
}
