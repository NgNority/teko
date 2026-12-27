//! Drawing into a grid of pixels, which are colours for the still images and
//! palette indices for the GIFs.

use crate::rng::Rng;

pub struct Canvas<P> {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<P>,
}

/// The digits 0 to 9, five pixels wide and seven tall, one row per byte.
const DIGITS: [[u8; 7]; 10] = [
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
    [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
    [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
];

impl<P: Copy> Canvas<P> {
    pub fn new(width: u32, height: u32, fill: P) -> Self {
        Self {
            width,
            height,
            pixels: vec![fill; width as usize * height as usize],
        }
    }

    pub fn row_mut(&mut self, y: u32) -> &mut [P] {
        let width = self.width as usize;
        &mut self.pixels[y as usize * width..][..width]
    }

    /// Fills part of a row, from `left` up to `right`, clipped to the canvas.
    fn span(&mut self, y: i64, left: i64, right: i64, colour: P) {
        if y < 0 || y >= i64::from(self.height) {
            return;
        }
        let width = i64::from(self.width);
        let (left, right) = (left.clamp(0, width), right.clamp(0, width));
        if left < right {
            self.row_mut(y as u32)[left as usize..right as usize].fill(colour);
        }
    }

    pub fn rect(&mut self, x: i64, y: i64, width: i64, height: i64, colour: P) {
        for row in y.max(0)..(y + height).min(i64::from(self.height)) {
            self.span(row, x, x + width, colour);
        }
    }

    pub fn ellipse(&mut self, cx: i64, cy: i64, rx: i64, ry: i64, colour: P) {
        if rx <= 0 || ry <= 0 {
            return;
        }
        for dy in -ry..=ry {
            let half = ((rx * rx * (ry * ry - dy * dy)) as u64).isqrt() as i64 / ry;
            self.span(cy + dy, cx - half, cx + half + 1, colour);
        }
    }

    /// Writes `number` on a plate in the middle, as large as fits.
    pub fn number(&mut self, number: usize, ink: P, plate: P) {
        let digits = number.to_string();
        let columns = digits.len() as i64 * 6 - 1;
        let (width, height) = (i64::from(self.width), i64::from(self.height));
        let dot = (width * 7 / 10 / columns).min(height / 2 / 7).max(1);
        let left = (width - columns * dot) / 2;
        let top = (height - 7 * dot) / 2;
        self.rect(left - dot, top - dot, (columns + 2) * dot, 9 * dot, plate);
        for (place, digit) in digits.bytes().enumerate() {
            for (row, bits) in DIGITS[usize::from(digit - b'0')].iter().enumerate() {
                for column in 0..5 {
                    if bits & (0x10 >> column) != 0 {
                        let x = left + (place as i64 * 6 + column) * dot;
                        self.rect(x, top + row as i64 * dot, dot, dot, ink);
                    }
                }
            }
        }
    }
}

/// A width and height in a common aspect ratio with the given longer side.
pub fn dimensions(rng: &mut Rng, long: u32, shrink: u32) -> (u32, u32) {
    let (a, b) = rng.pick(&[(1, 1), (2, 3), (3, 2), (3, 4), (4, 3), (9, 16), (16, 9)]);
    let long = (long / shrink).max(16);
    let longer = u32::max(a, b);
    ((long * a / longer).max(16), (long * b / longer).max(16))
}
