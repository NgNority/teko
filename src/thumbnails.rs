//! The pictures the grid draws: the thumbnails on the graphics card, with
//! which to load, a few uploads a frame, and which to drop, and in front of
//! them the GIFs that are playing.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use eframe::egui::{self, Rect, TextureHandle, TextureId, TextureOptions, pos2};

use crate::loader::{Loaded, Loader, Progress, Request};
use crate::playback::{Playback, Scene, Tick};
use crate::thumbnail::SIZE;

/// The most texture memory thumbnails may take.
const BUDGET: u64 = 192_000_000;
/// The most that is uploaded in one frame.
const UPLOAD_BYTES: u64 = 4_000_000;
const UPLOAD_COUNT: usize = 16;

/// A picture on the graphics card: all or part of a texture.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    pub texture: TextureId,
    pub uv: Rect,
    /// In pixels, for its proportions.
    pub size: egui::Vec2,
}

/// What the grid can draw for a file.
pub enum Picture {
    Ready(Shown),
    Loading,
    /// The file cannot be read as an image.
    Broken,
}

/// What is on screen, as last drawn. `visible` and `hovered` are places in the
/// grid.
#[derive(Clone, Debug)]
pub struct View {
    pub visible: Range<usize>,
    pub columns: usize,
    /// The size of a cell in pixels of the screen.
    pub cell_pixels: f32,
    /// The place under the pointer.
    pub hovered: Option<usize>,
    /// Which file is at each place, when the grid does not show all the files
    /// in their own order. A search does that.
    pub order: Option<Arc<[u32]>>,
}

impl View {
    /// The file at a place in the grid.
    pub fn file(&self, place: usize) -> usize {
        match &self.order {
            Some(order) => order[place] as usize,
            None => place,
        }
    }
}

struct Entry {
    texture: TextureHandle,
    /// What was asked for, which a small original does not reach.
    size: u32,
    /// The last frame in which the file was on screen or near it.
    used: u64,
}

pub struct Thumbnails {
    loader: Loader,
    playback: Playback,
    /// The frame cap the previews are being made with.
    preview_fps: u8,
    /// The GIFs last asked to have their previews made first.
    hurried: Vec<usize>,
    textures: HashMap<usize, Entry>,
    /// Loaded but not yet uploaded.
    waiting: HashMap<usize, Loaded>,
    broken: HashSet<usize>,
    frame: u64,
    /// Whether everything on screen has its picture, as far as it can.
    screen_ready: bool,
    /// Texture memory taken by `textures`.
    bytes: u64,
    budget: u64,
}

impl Thumbnails {
    pub fn start(
        files: Arc<[PathBuf]>,
        cache: Option<PathBuf>,
        preview_fps: u8,
        ctx: egui::Context,
    ) -> Self {
        let playback = Playback::new(Arc::clone(&files), cache.clone(), ctx.clone());
        let loader = Loader::start(files, cache, preview_fps, ctx);
        Self::new(loader, playback, preview_fps, BUDGET)
    }

    fn new(loader: Loader, playback: Playback, preview_fps: u8, budget: u64) -> Self {
        Self {
            loader,
            playback,
            preview_fps,
            hurried: Vec::new(),
            textures: HashMap::new(),
            waiting: HashMap::new(),
            broken: HashSet::new(),
            frame: 0,
            screen_ready: false,
            bytes: 0,
            budget,
        }
    }

    /// The list of files changed. `kept` says where each file that did not
    /// change is now, and what is loaded for it stays.
    pub fn relist(
        &mut self,
        files: Arc<[PathBuf]>,
        cache: Option<PathBuf>,
        kept: impl Fn(usize) -> Option<usize>,
        ctx: egui::Context,
    ) {
        let playback = Playback::new(Arc::clone(&files), cache.clone(), ctx.clone());
        let loader = Loader::start(files, cache, self.preview_fps, ctx);
        let old = (
            std::mem::replace(&mut self.loader, loader),
            std::mem::replace(&mut self.playback, playback),
        );
        // Stopping the old threads can mean waiting for them.
        thread::spawn(move || drop(old));
        self.textures = std::mem::take(&mut self.textures)
            .into_iter()
            .filter_map(|(index, entry)| Some((kept(index)?, entry)))
            .collect();
        self.bytes = self
            .textures
            .values()
            .map(|entry| texture_bytes(entry.texture.resolution()))
            .sum();
        self.broken = self
            .broken
            .iter()
            .filter_map(|&index| kept(index))
            .collect();
        self.waiting.clear();
        self.hurried.clear();
        self.screen_ready = false;
    }

    /// Whether every picture that was on screen at the last [`Self::update`]
    /// is there, or cannot be.
    pub fn screen_ready(&self) -> bool {
        self.screen_ready
    }

    pub fn picture(&self, index: usize) -> Picture {
        if let Some(shown) = self.playback.picture(index) {
            return Picture::Ready(shown);
        }
        match self.textures.get(&index) {
            Some(entry) => Picture::Ready(Shown {
                texture: entry.texture.id(),
                uv: Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                size: entry.texture.resolution_vec2(),
            }),
            None if self.broken.contains(&index) => Picture::Broken,
            None => Picture::Loading,
        }
    }

    pub fn progress(&self) -> Progress {
        self.loader.progress()
    }

    pub fn previews(&self) -> Progress {
        self.loader.previews()
    }

    pub fn set_preview_fps(&mut self, fps: u8) {
        self.preview_fps = fps;
        self.loader.set_preview_fps(fps);
    }

    /// Call once a frame with what is on screen. `count` is the number of
    /// files in the grid, and `moving` the most GIFs that move at once.
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        view: &View,
        count: usize,
        moving: usize,
    ) -> Tick {
        let tick = self.play(ctx, view, moving);
        self.frame += 1;
        let size = size_for(view.cell_pixels);
        // No thumbnail takes more than this, so what is kept for one view
        // always fits the budget.
        let most = (self.budget / texture_bytes([size as usize; 2])).max(1) as usize;
        let near: Vec<usize> = near(view, count, most)
            .into_iter()
            .map(|place| view.file(place))
            .collect();
        let near_set: HashSet<usize> = near.iter().copied().collect();

        for loaded in self.loader.collect() {
            self.waiting.insert(loaded.index, loaded);
        }
        // Whatever scrolled away while it was loading is not uploaded.
        self.waiting.retain(|index, _| near_set.contains(index));
        let changed = self.upload(ctx, &near);

        for index in &near {
            if let Some(entry) = self.textures.get_mut(index) {
                entry.used = self.frame;
            }
        }
        let first = view.visible.start;
        self.drop_over_budget(if first < count { view.file(first) } else { 0 });

        // Those on screen come first in `near`.
        self.screen_ready = near.iter().take(view.visible.len()).all(|index| {
            let loaded = self.textures.get(index);
            loaded.is_some_and(|entry| entry.size == size) || self.broken.contains(index)
        });

        let wanted = near
            .iter()
            .copied()
            .filter(|index| {
                self.textures
                    .get(index)
                    .is_none_or(|entry| entry.size != size)
                    && !self.broken.contains(index)
                    && !self.waiting.contains_key(index)
            })
            .map(|index| Request { index, size })
            .collect();
        self.loader.want(wanted);

        // The grid was drawn before the upload, so what arrived needs another
        // frame, as does what is still waiting.
        if changed || !self.waiting.is_empty() {
            ctx.request_repaint();
        }
        tick
    }

    /// Moves the GIFs on, and redraws when the next one is due.
    fn play(&mut self, ctx: &egui::Context, view: &View, most: usize) -> Tick {
        let scene = Scene {
            view,
            most,
            fps: self.preview_fps,
            size: size_for(view.cell_pixels),
            previews: self.loader.previews(),
        };
        let tick = self.playback.update(ctx, Instant::now(), &scene);
        if tick.without_preview != self.hurried {
            self.hurried.clone_from(&tick.without_preview);
            self.loader.want_previews(&self.hurried);
        }
        if tick.changed {
            ctx.request_repaint();
        } else if let Some(wait) = tick.wake {
            ctx.request_repaint_after(wait);
        }
        tick
    }

    /// Uploads the most urgent of the waiting pictures. Returns whether what
    /// the grid would draw has changed.
    fn upload(&mut self, ctx: &egui::Context, near: &[usize]) -> bool {
        let (mut count, mut bytes, mut changed) = (0, 0, false);
        for &index in near {
            if count == UPLOAD_COUNT || bytes >= UPLOAD_BYTES {
                break;
            }
            let Some(loaded) = self.waiting.remove(&index) else {
                continue;
            };
            changed = true;
            let Some(picture) = loaded.picture else {
                self.broken.insert(index);
                self.remove(index);
                continue;
            };
            let added = texture_bytes(picture.resolution());
            let texture = ctx.load_texture(
                format!("thumbnail {index}"),
                picture,
                TextureOptions::LINEAR,
            );
            self.remove(index);
            self.textures.insert(
                index,
                Entry {
                    texture,
                    size: loaded.size,
                    used: self.frame,
                },
            );
            self.bytes += added;
            count += 1;
            bytes += added;
        }
        changed
    }

    /// Frees the texture of a file, if it has one.
    fn remove(&mut self, index: usize) {
        if let Some(entry) = self.textures.remove(&index) {
            self.bytes -= texture_bytes(entry.texture.resolution());
        }
    }

    /// Drops the thumbnails seen longest ago, and of those the farthest from
    /// the file `from` first, until the rest fit the budget. Those near the
    /// screen now are kept.
    fn drop_over_budget(&mut self, from: usize) {
        if self.bytes <= self.budget {
            return;
        }
        let mut old: Vec<_> = self
            .textures
            .iter()
            .filter(|(_, entry)| entry.used < self.frame)
            .map(|(&index, entry)| (entry.used, Reverse(index.abs_diff(from)), index))
            .collect();
        old.sort_unstable();
        for (.., index) in old {
            if self.bytes <= self.budget {
                break;
            }
            self.remove(index);
        }
    }
}

fn texture_bytes([width, height]: [usize; 2]) -> u64 {
    (width * height * 4) as u64
}

/// The size of picture to load for cells of `pixels`. Small cells get smaller
/// copies, so that many more of them fit the budget and they do not shimmer.
fn size_for(pixels: f32) -> u32 {
    [SIZE / 4, SIZE / 2]
        .into_iter()
        .find(|&size| pixels <= size as f32)
        .unwrap_or(SIZE)
}

/// The places whose files to have loaded, the most urgent first: those on
/// screen, then those up to a screen below and above, the closest first. No more
/// than `most`.
fn near(view: &View, count: usize, most: usize) -> Vec<usize> {
    let visible = view.visible.start.min(count)..view.visible.end.min(count);
    let screen = visible.len().max(view.columns);
    let mut near: Vec<usize> = visible.clone().take(most).collect();
    let mut after = visible.end..(visible.end + screen).min(count);
    let mut before = (visible.start.saturating_sub(screen)..visible.start).rev();
    while near.len() < most {
        let below = after.next();
        let above = before.next();
        if below.is_none() && above.is_none() {
            break;
        }
        near.extend(below);
        near.extend(above);
    }
    near.truncate(most);
    near
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use image::{Rgb, RgbImage};

    use super::*;
    use crate::testing::TempDir;

    fn view(visible: Range<usize>, cell_pixels: f32) -> View {
        View {
            visible,
            columns: 4,
            cell_pixels,
            hovered: None,
            order: None,
        }
    }

    #[test]
    fn what_is_on_screen_comes_first() {
        assert_eq!(
            near(&view(8..16, 256.0), 100, 100),
            [
                8, 9, 10, 11, 12, 13, 14, 15, 16, 7, 17, 6, 18, 5, 19, 4, 20, 3, 21, 2, 22, 1, 23,
                0
            ]
        );
        assert_eq!(near(&view(0..2, 256.0), 3, 100), [0, 1, 2]);
        assert_eq!(near(&view(8..16, 256.0), 100, 3), [8, 9, 10]);
        assert_eq!(near(&view(0..0, 256.0), 0, 100), Vec::<usize>::new());
    }

    #[test]
    fn small_cells_get_small_pictures() {
        assert_eq!(size_for(32.0), 64);
        assert_eq!(size_for(64.0), 64);
        assert_eq!(size_for(65.0), 128);
        assert_eq!(size_for(128.0), 128);
        assert_eq!(size_for(129.0), 256);
        assert_eq!(size_for(640.0), 256);
    }

    #[test]
    fn textures_stay_within_the_budget_as_the_view_moves() {
        let dir = TempDir::new("textures");
        let files: Arc<[PathBuf]> = (0..40)
            .map(|i| {
                let path = dir.path().join(format!("{i:02}.png"));
                RgbImage::from_pixel(256, 256, Rgb([0, i as u8, 0]))
                    .save(&path)
                    .unwrap();
                path
            })
            .collect();
        let ctx = egui::Context::default();
        let one = texture_bytes([64, 64]);
        // Room for ten thumbnails of the smallest size.
        let loader = Loader::start(Arc::clone(&files), None, 20, ctx.clone());
        let playback = Playback::new(Arc::clone(&files), None, ctx.clone());
        let mut thumbnails = Thumbnails::new(loader, playback, 20, 10 * one);

        let mut show = |visible: Range<usize>| {
            let view = view(visible.clone(), 64.0);
            // All that should be loaded for this view, not only the screen.
            let near = near(&view, files.len(), 10);
            let start = Instant::now();
            loop {
                thumbnails.update(&ctx, &view, files.len(), 0);
                assert!(thumbnails.bytes <= 10 * one);
                if near
                    .iter()
                    .all(|&i| matches!(thumbnails.picture(i), Picture::Ready(_)))
                {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(60), "timed out");
                thread::sleep(Duration::from_millis(2));
            }
            (0..files.len())
                .filter(|&i| matches!(thumbnails.picture(i), Picture::Ready(_)))
                .collect::<Vec<_>>()
        };
        assert!(show(0..4).contains(&0));
        let far = show(30..34);
        // The first screen was far away and had to make room.
        assert!(far.len() <= 10 && !far.contains(&0), "{far:?}");
    }
}
