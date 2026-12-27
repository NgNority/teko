//! A large picture on the graphics card: only the squares of it that are on
//! screen, and only a few more each frame, so that no frame has to upload all
//! of a very large image.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, pos2, vec2};

use crate::full::Still;
use crate::loader::color_image;

/// The length of the side of a square, in pixels of the picture.
const TILE: u32 = 512;
/// The time one frame may spend uploading. At least one square is uploaded
/// however long it takes.
const UPLOAD_TIME: Duration = Duration::from_millis(4);
/// The most texture memory squares that are not on screen are kept in.
const BUDGET: u64 = 192_000_000;

/// The copy of the picture, and the column and row in it.
type Key = (usize, u32, u32);

struct Tile {
    texture: TextureHandle,
    /// The last frame in which it was on screen.
    used: u64,
}

/// The textures of one picture.
#[derive(Default)]
pub struct Tiles {
    /// The smallest copy, whole.
    backdrop: Option<TextureHandle>,
    tiles: HashMap<Key, Tile>,
    frame: u64,
    bytes: u64,
}

impl Tiles {
    /// Draws `still` to fill `whole`, of which only what is inside the clip
    /// rectangle of `painter` shows. Returns whether some of it is still to
    /// come, so that another frame is needed.
    pub fn draw(
        &mut self,
        ctx: &egui::Context,
        painter: &egui::Painter,
        still: &Still,
        whole: Rect,
    ) -> bool {
        let smallest = still.levels.len() - 1;
        let backdrop = self
            .backdrop
            .get_or_insert_with(|| {
                let image = color_image(&still.levels[smallest]);
                ctx.load_texture("full size, small", image, TextureOptions::LINEAR)
            })
            .id();
        self.frame += 1;
        let number = still.level_for(whole.width() * ctx.pixels_per_point());
        let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        if number == smallest {
            painter.image(backdrop, whole, all, Color32::WHITE);
            self.drop_unused();
            return false;
        }

        let level = &still.levels[number];
        let size = vec2(level.width() as f32, level.height() as f32);
        // Points on screen per pixel of this copy.
        let scale = whole.size() / size;
        let seen = whole.intersect(painter.clip_rect());
        if !seen.is_positive() {
            return false;
        }
        let first = (seen.min - whole.min) / scale / TILE as f32;
        let last = (seen.max - whole.min) / scale / TILE as f32;
        let columns =
            first.x.max(0.0) as u32..(last.x.ceil() as u32).min(level.width().div_ceil(TILE));
        let rows =
            first.y.max(0.0) as u32..(last.y.ceil() as u32).min(level.height().div_ceil(TILE));

        let started = Instant::now();
        let mut uploaded = false;
        let mut missing = false;
        for row in rows {
            for column in columns.clone() {
                let (x, y) = (column * TILE, row * TILE);
                let (width, height) = (TILE.min(level.width() - x), TILE.min(level.height() - y));
                let part = Rect::from_min_size(
                    pos2(x as f32, y as f32),
                    vec2(width as f32, height as f32),
                );
                let on_screen = Rect::from_min_max(
                    whole.min + part.min.to_vec2() * scale,
                    whole.min + part.max.to_vec2() * scale,
                );
                let key = (number, column, row);
                if !self.tiles.contains_key(&key) && (!uploaded || started.elapsed() < UPLOAD_TIME)
                {
                    let tile = self.load(ctx, level, [x, y, width, height]);
                    self.tiles.insert(key, tile);
                    uploaded = true;
                }
                match self.tiles.get_mut(&key) {
                    Some(tile) => {
                        tile.used = self.frame;
                        let [w, h] = tile.texture.resolution().map(|side| side as f32);
                        // Leaves out the border taken from the neighbours.
                        let left = if x > 0 { 1.0 } else { 0.0 };
                        let top = if y > 0 { 1.0 } else { 0.0 };
                        let uv = Rect::from_min_size(
                            pos2(left / w, top / h),
                            vec2(width as f32 / w, height as f32 / h),
                        );
                        painter.image(tile.texture.id(), on_screen, uv, Color32::WHITE);
                    }
                    None => {
                        let uv = Rect::from_min_max(
                            (part.min.to_vec2() / size).to_pos2(),
                            (part.max.to_vec2() / size).to_pos2(),
                        );
                        painter.image(backdrop, on_screen, uv, Color32::WHITE);
                        missing = true;
                    }
                }
            }
        }
        self.drop_unused();
        missing
    }

    /// Uploads the square at x, y of `width` by `height`, with a border of one
    /// pixel from its neighbours so that smoothing leaves no seam between them.
    fn load(
        &mut self,
        ctx: &egui::Context,
        level: &image::DynamicImage,
        [x, y, width, height]: [u32; 4],
    ) -> Tile {
        let (left, top) = (x.saturating_sub(1), y.saturating_sub(1));
        let right = (x + width + 1).min(level.width());
        let bottom = (y + height + 1).min(level.height());
        let image = cut(level, [left, top, right - left, bottom - top]);
        self.bytes += bytes(image.resolution());
        let texture = ctx.load_texture("full size", image, TextureOptions::LINEAR);
        Tile {
            texture,
            used: self.frame,
        }
    }

    /// Drops squares that are off screen while there are too many.
    fn drop_unused(&mut self) {
        if self.bytes <= BUDGET {
            return;
        }
        let frame = self.frame;
        self.tiles.retain(|_, tile| {
            let keep = tile.used == frame || self.bytes <= BUDGET;
            if !keep {
                self.bytes -= bytes(tile.texture.resolution());
            }
            keep
        });
    }
}

fn bytes([width, height]: [usize; 2]) -> u64 {
    (width * height * 4) as u64
}

/// Part of a picture, ready for the graphics card.
fn cut(image: &image::DynamicImage, [x, y, width, height]: [u32; 4]) -> ColorImage {
    let size = [width as usize, height as usize];
    let across = image.width() as usize;
    let rows = (y as usize..(y + height) as usize).map(|row| row * across + x as usize);
    let mut pixels = Vec::with_capacity(size[0] * size[1]);
    if let Some(rgb) = image.as_rgb8() {
        for start in rows {
            let part = &rgb.as_raw()[start * 3..(start + size[0]) * 3];
            let (part, _) = part.as_chunks::<3>();
            pixels.extend(part.iter().map(|&[r, g, b]| Color32::from_rgb(r, g, b)));
        }
    } else if let Some(rgba) = image.as_rgba8() {
        for start in rows {
            let part = &rgba.as_raw()[start * 4..(start + size[0]) * 4];
            let (part, _) = part.as_chunks::<4>();
            pixels.extend(
                part.iter()
                    .map(|&[r, g, b, a]| Color32::from_rgba_unmultiplied(r, g, b, a)),
            );
        }
    }
    ColorImage::new(size, pixels)
}

#[cfg(test)]
mod tests {
    use image::{DynamicImage, Rgb, RgbImage};

    use super::*;

    #[test]
    fn a_square_is_cut_from_the_right_place() {
        let image =
            DynamicImage::ImageRgb8(RgbImage::from_fn(8, 6, |x, y| Rgb([x as u8, y as u8, 0])));
        let part = cut(&image, [3, 2, 4, 2]);
        assert_eq!(part.resolution(), [4, 2]);
        assert_eq!(part.pixels()[0], Color32::from_rgb(3, 2, 0));
        assert_eq!(part.pixels()[7], Color32::from_rgb(6, 3, 0));
    }

    /// Draws once into a window of 800 by 600 and returns whether more is to
    /// come.
    fn draw(ctx: &egui::Context, tiles: &mut Tiles, still: &Still, whole: Rect) -> bool {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        };
        let mut missing = false;
        let mut output = ctx.run_ui(input, |ui| {
            missing = tiles.draw(ui.ctx(), ui.painter(), still, whole);
        });
        output.textures_delta.clear();
        missing
    }

    #[test]
    fn a_large_picture_is_uploaded_over_frames_and_only_where_seen() {
        let level = |side| DynamicImage::ImageRgb8(RgbImage::new(side, side));
        let still = Still {
            levels: vec![level(8192), level(1024)],
        };
        let ctx = egui::Context::default();
        let mut tiles = Tiles::default();
        // At its own size, scrolled to the middle.
        let whole = Rect::from_min_size(pos2(-3000.0, -3000.0), vec2(8192.0, 8192.0));
        let mut frames = 0;
        while draw(&ctx, &mut tiles, &still, whole) {
            frames += 1;
            assert!(frames < 100, "never finished");
        }
        // Columns 5 to 7 and rows 5 to 7, and not the other 247.
        assert_eq!(tiles.tiles.len(), 9);

        // Fitted to the window, the small copy is enough.
        let whole = Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 600.0));
        let mut fitted = Tiles::default();
        assert!(!draw(&ctx, &mut fitted, &still, whole));
        assert!(fitted.tiles.is_empty());
    }
}
