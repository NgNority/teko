//! The JPEG and PNG images: a gradient, some outlined shapes, grain and a number.

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};

use crate::draw::{self, Canvas};
use crate::rng::Rng;
use crate::{Options, Result};

/// The file name and contents of image `number`, counting from 1.
pub fn encode(options: Options, number: usize) -> Result<(String, Vec<u8>)> {
    let mut rng = Rng::for_file(options.seed, 1, number);

    // Mostly ordinary sizes, with a few around 4000 px.
    let long = match rng.below(100) {
        0..45 => rng.range(600, 1200),
        45..85 => rng.range(1200, 2200),
        85..97 => rng.range(2200, 3200),
        _ => rng.range(3800, 4200),
    };
    let (width, height) = draw::dimensions(&mut rng, long, options.shrink);
    let png = rng.below(4) == 0;
    // Some PNGs are cut-outs on a transparent background.
    let transparent = png && rng.below(5) == 0;

    let canvas = picture(&mut rng, width, height, number, transparent);

    let mut data = Vec::new();
    let colour = if transparent {
        ExtendedColorType::Rgba8
    } else {
        ExtendedColorType::Rgb8
    };
    let bytes: Vec<u8> = if transparent {
        canvas.pixels.concat()
    } else {
        canvas
            .pixels
            .iter()
            .flat_map(|&[r, g, b, _]| [r, g, b])
            .collect()
    };
    if png {
        PngEncoder::new(&mut data).write_image(&bytes, width, height, colour)?;
    } else {
        JpegEncoder::new_with_quality(&mut data, 90).write_image(&bytes, width, height, colour)?;
    }

    let extension = if png { "png" } else { "jpg" };
    Ok((format!("img-{number:05}.{extension}"), data))
}

fn random_colour(rng: &mut Rng) -> [u8; 4] {
    let [r, g, b, ..] = rng.next().to_le_bytes();
    [r, g, b, 255]
}

fn picture(
    rng: &mut Rng,
    width: u32,
    height: u32,
    number: usize,
    transparent: bool,
) -> Canvas<[u8; 4]> {
    let mut canvas = Canvas::new(width, height, [0; 4]);

    if !transparent {
        let (top, bottom) = (random_colour(rng), random_colour(rng));
        for y in 0..height {
            let mix = |c: usize| {
                let (a, b) = (u32::from(top[c]), u32::from(bottom[c]));
                ((a * (height - y) + b * y) / height) as u8
            };
            let colour = [mix(0), mix(1), mix(2), 255];
            canvas.row_mut(y).fill(colour);
        }
    }

    let (w, h) = (i64::from(width), i64::from(height));
    let short = width.min(height);
    let line = i64::from((width.max(height) / 300).max(1));
    for _ in 0..rng.range(12, 30) {
        let cx = i64::from(rng.below(width));
        let cy = i64::from(rng.below(height));
        let rx = i64::from(rng.range(short / 20 + 1, short / 4 + 1));
        let ry = i64::from(rng.range(short / 20 + 1, short / 4 + 1));
        let fill = random_colour(rng);
        let outline = [25, 20, 35, 255];
        if rng.below(3) == 0 {
            canvas.rect(cx - rx, cy - ry, 2 * rx, 2 * ry, outline);
            canvas.rect(
                cx - rx + line,
                cy - ry + line,
                2 * (rx - line),
                2 * (ry - line),
                fill,
            );
        } else {
            canvas.ellipse(cx, cy, rx, ry, outline);
            canvas.ellipse(cx, cy, rx - line, ry - line, fill);
        }
    }

    // Grain, so that the files are not unrealistically small and quick to
    // decode. It goes on a third of the width in stripes to limit PNG size.
    let mut noise = rng.next() | 1;
    let stripe = (w.min(h) / 12).max(1);
    for (index, pixel) in canvas.pixels.iter_mut().enumerate() {
        let (x, y) = (index as i64 % w, index as i64 / w);
        noise ^= noise << 13;
        noise ^= noise >> 7;
        noise ^= noise << 17;
        if ((x + y) / stripe) % 3 == 0 && pixel[3] != 0 {
            let grain = (noise % 9) as i16 - 4;
            for channel in &mut pixel[..3] {
                *channel = (i16::from(*channel) + grain).clamp(0, 255) as u8;
            }
        }
    }

    canvas.number(number, [0, 0, 0, 255], [255, 255, 255, 255]);
    canvas
}
