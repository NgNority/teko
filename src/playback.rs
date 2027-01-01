//! The GIFs that move: which ones, when each changes, and where their pictures
//! are on the graphics card.
//!
//! Playing pictures share a few large textures, and a new frame only writes
//! the rectangle that changed.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, pos2, vec2};

use crate::loader::Progress;
use crate::player::{Frame, Next, Player, Stream};
use crate::preview::may_move;
use crate::thumbnails::{Shown, View};

/// Width and height of a shared texture.
const PAGE: usize = 1024;
/// A frame due this soon is shown now, rather than woken for.
const EARLY: Duration = Duration::from_millis(4);
/// Later than this and a frame counts as late. Two refreshes of a 60 Hz screen.
const LATE: Duration = Duration::from_millis(34);
/// Later than this and the GIF carries on from now instead of hurrying to
/// catch up, as after the window was hidden.
const STALLED: Duration = Duration::from_millis(250);
/// GIFs start in step with this, so that many change in the same redraw.
const STEP: Duration = Duration::from_millis(50);

/// A square of a page.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Slot {
    page: usize,
    at: [usize; 2],
}

struct Page {
    texture: TextureHandle,
    /// The length of the side of a slot.
    side: usize,
    free: Vec<[usize; 2]>,
}

impl Page {
    fn is_empty(&self) -> bool {
        self.free.len() == (PAGE / self.side).pow(2)
    }
}

/// The shared textures, each cut into squares of one size.
#[derive(Default)]
struct Atlas {
    pages: Vec<Option<Page>>,
}

impl Atlas {
    /// A free square that a picture of `size` fits.
    fn take(&mut self, ctx: &egui::Context, size: [usize; 2]) -> Slot {
        let side = size[0].max(size[1]).next_power_of_two().max(64);
        let found = self.pages.iter().position(|page| {
            page.as_ref()
                .is_some_and(|page| page.side == side && !page.free.is_empty())
        });
        let number = found.unwrap_or_else(|| {
            // Squares of other sizes that nothing uses are not worth keeping.
            for page in &mut self.pages {
                if page.as_ref().is_some_and(Page::is_empty) {
                    *page = None;
                }
            }
            let across = PAGE / side;
            let page = Page {
                texture: ctx.load_texture(
                    "playing GIFs",
                    ColorImage::filled([PAGE, PAGE], Color32::TRANSPARENT),
                    TextureOptions::LINEAR,
                ),
                side,
                free: (0..across * across)
                    .rev()
                    .map(|n| [n % across * side, n / across * side])
                    .collect(),
            };
            match self.pages.iter().position(Option::is_none) {
                Some(number) => {
                    self.pages[number] = Some(page);
                    number
                }
                None => {
                    self.pages.push(Some(page));
                    self.pages.len() - 1
                }
            }
        });
        let page = self.pages[number].as_mut().expect("just found or made");
        let at = page.free.pop().expect("has a free square");
        Slot { page: number, at }
    }

    fn give_back(&mut self, slot: Slot) {
        if let Some(page) = &mut self.pages[slot.page] {
            page.free.push(slot.at);
        }
    }

    fn write(&mut self, slot: Slot, frame: Frame) {
        if let Some(page) = &mut self.pages[slot.page] {
            let at = [slot.at[0] + frame.at[0], slot.at[1] + frame.at[1]];
            page.texture
                .set_partial(at, frame.picture, TextureOptions::LINEAR);
        }
    }

    fn shown(&self, slot: Slot, size: [usize; 2]) -> Option<Shown> {
        let page = self.pages[slot.page].as_ref()?;
        // Half a pixel in from each edge, so that smoothing never takes in the
        // neighbouring square.
        let min = pos2(slot.at[0] as f32 + 0.5, slot.at[1] as f32 + 0.5);
        let size = vec2(size[0] as f32, size[1] as f32);
        let uv = Rect::from_min_size(min, size - vec2(1.0, 1.0));
        Some(Shown {
            texture: page.texture.id(),
            uv: Rect::from_min_max(
                (uv.min.to_vec2() / PAGE as f32).to_pos2(),
                (uv.max.to_vec2() / PAGE as f32).to_pos2(),
            ),
            size,
        })
    }
}

struct OnScreen {
    slot: Slot,
    size: [usize; 2],
    /// When the next frame replaces this one.
    due: Instant,
}

struct Playing {
    stream: Stream,
    /// Previews that were ready when the stream was opened.
    ready: usize,
    /// `None` until the first frame has arrived.
    shown: Option<OnScreen>,
}

/// What one call of [`Playback::update`] did and found.
#[derive(Debug, Default)]
pub struct Tick {
    /// GIFs moving on screen.
    pub moving: usize,
    /// Frames shown, and how many of them were late.
    pub frames: u32,
    pub late: u32,
    /// What the grid would draw has changed, other than by new frames in
    /// place.
    pub changed: bool,
    /// How long until the next frame is due.
    pub wake: Option<Duration>,
    /// Every GIF that should move does, or never will.
    pub settled: bool,
    /// GIFs that should move and have no preview.
    pub without_preview: Vec<usize>,
}

/// What is on screen and what has been chosen.
pub struct Scene<'a> {
    pub view: &'a View,
    /// The most GIFs that move, besides the one under the pointer.
    pub most: usize,
    /// The frame cap of previews.
    pub fps: u8,
    /// The size of picture the cells want.
    pub size: u32,
    /// How far the making of previews has got.
    pub previews: Progress,
}

pub struct Playback {
    files: Arc<[PathBuf]>,
    player: Player,
    atlas: Atlas,
    playing: HashMap<usize, Playing>,
    /// GIFs whose preview is a single picture, which the thumbnail shows.
    still: HashSet<usize>,
    /// GIFs without a preview, with how many previews were ready then. Tried
    /// again when more are.
    missing: HashMap<usize, usize>,
    /// The frame cap and picture size of what is playing.
    made_for: (u8, u32),
    epoch: Instant,
}

impl Playback {
    pub fn new(files: Arc<[PathBuf]>, cache: Option<PathBuf>, ctx: egui::Context) -> Self {
        Self {
            player: Player::start(cache, ctx),
            files,
            atlas: Atlas::default(),
            playing: HashMap::new(),
            still: HashSet::new(),
            missing: HashMap::new(),
            made_for: (0, 0),
            epoch: Instant::now(),
        }
    }

    /// The list of files changed. `kept` says where each file that did not
    /// change is now, and it goes on playing from where it was.
    pub fn relist(&mut self, files: Arc<[PathBuf]>, kept: impl Fn(usize) -> Option<usize>) {
        self.files = files;
        for (index, playing) in std::mem::take(&mut self.playing) {
            if let Some(index) = kept(index) {
                self.playing.insert(index, playing);
            } else if let Some(shown) = playing.shown {
                self.atlas.give_back(shown.slot);
            }
        }
        self.still = self.still.iter().filter_map(|&index| kept(index)).collect();
        self.missing = std::mem::take(&mut self.missing)
            .into_iter()
            .filter_map(|(index, ready)| Some((kept(index)?, ready)))
            .collect();
    }

    /// The moving picture of a file, if it is playing.
    pub fn picture(&self, index: usize) -> Option<Shown> {
        let shown = self.playing.get(&index)?.shown.as_ref()?;
        self.atlas.shown(shown.slot, shown.size)
    }

    /// Call once a frame, after the grid is drawn. Writes the frames that are
    /// due, then starts and stops GIFs to match the screen.
    pub fn update(&mut self, ctx: &egui::Context, now: Instant, scene: &Scene<'_>) -> Tick {
        let mut tick = Tick::default();
        if self.made_for != (scene.fps, scene.size) {
            self.made_for = (scene.fps, scene.size);
            tick.changed |= !self.playing.is_empty();
            for (_, playing) in self.playing.drain() {
                if let Some(shown) = playing.shown {
                    self.atlas.give_back(shown.slot);
                }
            }
            self.still.clear();
            self.missing.clear();
        }
        // Frames first, so that a square given up below is not written to
        // again while this frame of the window still shows its old picture.
        self.advance(ctx, now, &mut tick);
        let chosen = self.choose(scene, &mut tick);
        self.playing.retain(|index, playing| {
            let keep = chosen.contains(index);
            if !keep && let Some(shown) = &playing.shown {
                self.atlas.give_back(shown.slot);
                tick.changed = true;
            }
            keep
        });
        for index in chosen {
            self.playing.entry(index).or_insert_with(|| Playing {
                stream: self.player.open(&self.files[index], scene.fps, scene.size),
                ready: scene.previews.ready(),
                shown: None,
            });
        }

        let shown = self.playing.values().filter_map(|p| p.shown.as_ref());
        tick.moving = shown.clone().count();
        tick.wake = shown
            .filter_map(|shown| shown.due.checked_duration_since(now))
            .filter(|&wait| wait > EARLY)
            .min();
        tick.settled = tick.moving == self.playing.len()
            && (tick.without_preview.is_empty() || scene.previews.ready() == scene.previews.total);
        tick
    }

    fn advance(&mut self, ctx: &egui::Context, now: Instant, tick: &mut Tick) {
        let mut over = Vec::new();
        for (&index, playing) in &mut self.playing {
            let Some(shown) = &mut playing.shown else {
                match playing.stream.next_frame() {
                    Next::Frame(frame) => {
                        let shape = playing.stream.shape().expect("has had a frame");
                        if shape.frames == 1 {
                            self.still.insert(index);
                            over.push(index);
                            continue;
                        }
                        let slot = self.atlas.take(ctx, shape.size);
                        let steps = (now + frame.duration - self.epoch)
                            .as_nanos()
                            .div_ceil(STEP.as_nanos());
                        playing.shown = Some(OnScreen {
                            slot,
                            size: shape.size,
                            due: self.epoch + STEP * steps as u32,
                        });
                        self.atlas.write(slot, frame);
                        tick.changed = true;
                    }
                    Next::NotYet => {}
                    Next::Unavailable => {
                        self.missing.insert(index, playing.ready);
                        over.push(index);
                    }
                }
                continue;
            };
            while shown.due <= now + EARLY {
                match playing.stream.next_frame() {
                    Next::Frame(frame) => {
                        let behind = now.saturating_duration_since(shown.due);
                        tick.frames += 1;
                        tick.late += u32::from(behind > LATE);
                        if behind > STALLED {
                            shown.due = now;
                        }
                        shown.due += frame.duration;
                        self.atlas.write(shown.slot, frame);
                    }
                    // Its thread redraws the window when there is one.
                    Next::NotYet => break,
                    Next::Unavailable => {
                        self.missing.insert(index, playing.ready);
                        over.push(index);
                        break;
                    }
                }
            }
        }
        for index in over {
            if let Some(shown) = self.playing.remove(&index).and_then(|p| p.shown) {
                self.atlas.give_back(shown.slot);
                tick.changed = true;
            }
        }
    }

    /// The GIFs that should be playing: the first ones on screen, up to the
    /// limit, and the one under the pointer.
    fn choose(&self, scene: &Scene<'_>, tick: &mut Tick) -> HashSet<usize> {
        let ready = scene.previews.ready();
        let mut chosen = HashSet::new();
        let view = scene.view;
        let visible = view.visible.clone().map(|at| (view.file(at), false));
        let hovered = view.hovered.map(|at| (view.file(at), true));
        for (index, hovered) in visible.chain(hovered) {
            let room = hovered || chosen.len() < scene.most;
            if !room || !self.files.get(index).is_some_and(|path| may_move(path)) {
                continue;
            }
            if self.still.contains(&index) || chosen.contains(&index) {
                continue;
            }
            // One that has no preview leaves its place to the next.
            if self.missing.get(&index) == Some(&ready) {
                tick.without_preview.push(index);
                continue;
            }
            chosen.insert(index);
        }
        // No more than could move.
        tick.without_preview.truncate(scene.most.max(1));
        chosen
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;
    use crate::player::tests::{store_preview, write_gif};
    use crate::testing::TempDir;

    struct Test {
        _dir: TempDir,
        ctx: egui::Context,
        playback: Playback,
        now: Instant,
        view: View,
        most: usize,
        fps: u8,
        ready: usize,
    }

    impl Test {
        /// `frames` colours to each GIF, each shown for a tenth of a second.
        fn new(label: &str, gifs: usize, frames: &[u8]) -> Self {
            let dir = TempDir::new(label);
            let cache = dir.path().join("cache");
            let files: Vec<PathBuf> = (0..gifs)
                .map(|i| {
                    let path = dir.path().join(format!("{i:02}.gif"));
                    write_gif(&path, [16, 8], 10, frames);
                    store_preview(&cache, &path, 20);
                    path
                })
                .collect();
            let ctx = egui::Context::default();
            Self {
                playback: Playback::new(files.into(), Some(cache), ctx.clone()),
                _dir: dir,
                ctx,
                now: Instant::now(),
                view: View {
                    visible: 0..gifs,
                    columns: 4,
                    cell_pixels: 64.0,
                    hovered: None,
                    order: None,
                },
                most: 100,
                fps: 20,
                ready: gifs,
            }
        }

        fn update(&mut self) -> Tick {
            let scene = Scene {
                view: &self.view,
                most: self.most,
                fps: self.fps,
                size: 64,
                previews: Progress {
                    total: self.ready,
                    made: self.ready,
                    ..Progress::default()
                },
            };
            let tick = self.playback.update(&self.ctx, self.now, &scene);
            // There is no GPU to give the textures to.
            self.ctx.tex_manager().write().take_delta().clear();
            tick
        }

        /// Updates without letting time pass until all that should move does.
        fn settle(&mut self) -> Tick {
            let start = Instant::now();
            loop {
                let tick = self.update();
                if tick.settled {
                    return tick;
                }
                assert!(start.elapsed() < Duration::from_secs(60), "timed out");
                thread::sleep(Duration::from_millis(1));
            }
        }

        /// Lets the threads fill every queue.
        fn rest(&self) {
            thread::sleep(Duration::from_millis(200));
        }

        fn moving(&self) -> Vec<usize> {
            (0..8)
                .filter(|&i| self.playback.picture(i).is_some())
                .collect()
        }
    }

    #[test]
    fn up_to_the_limit_move_and_the_one_under_the_pointer() {
        let mut test = Test::new("limit", 6, &[1, 2]);
        test.most = 2;
        assert_eq!(test.settle().moving, 2);
        assert_eq!(test.moving(), [0, 1]);

        test.view.hovered = Some(4);
        assert_eq!(test.settle().moving, 3);
        assert_eq!(test.moving(), [0, 1, 4]);
        test.view.hovered = None;
        assert!(test.update().changed);
        assert_eq!(test.moving(), [0, 1]);

        test.most = 0;
        assert_eq!(test.settle().moving, 0);
        test.view.hovered = Some(5);
        test.settle();
        assert_eq!(test.moving(), [5]);
    }

    #[test]
    fn gifs_that_leave_the_screen_stop() {
        let mut test = Test::new("leave", 6, &[1, 2]);
        test.view.visible = 0..3;
        test.settle();
        test.view.visible = 3..6;
        test.settle();
        assert_eq!(test.moving(), [3, 4, 5]);
        assert_eq!(test.playback.playing.len(), 3);
        test.view.visible = 0..0;
        let tick = test.update();
        assert!(test.playback.playing.is_empty());
        assert_eq!((tick.moving, tick.wake), (0, None));
    }

    #[test]
    fn frames_change_when_they_are_due_and_the_window_sleeps_until_then() {
        let mut test = Test::new("due", 1, &[1, 2, 3]);
        test.settle();
        test.rest();
        let tick = test.update();
        assert_eq!(tick.frames, 0);
        // The first change is in step, so up to 50 ms after the frame is over.
        let wake = tick.wake.unwrap();
        assert!(wake >= Duration::from_millis(100) && wake <= Duration::from_millis(150));

        test.now += wake;
        let tick = test.update();
        assert_eq!((tick.frames, tick.late), (1, 0));
        assert_eq!(tick.wake, Some(Duration::from_millis(100)));

        // Late, but not so late that it gives up on its timing.
        test.rest();
        test.now += Duration::from_millis(160);
        let tick = test.update();
        assert_eq!((tick.frames, tick.late), (1, 1));
        assert_eq!(tick.wake, Some(Duration::from_millis(40)));

        // After a long stop it goes on from now.
        test.rest();
        test.now += Duration::from_secs(60);
        let tick = test.update();
        assert_eq!(tick.frames, 1);
        assert_eq!(tick.wake, Some(Duration::from_millis(100)));
    }

    #[test]
    fn a_single_picture_does_not_take_a_place() {
        let mut test = Test::new("single", 1, &[1]);
        let tick = test.settle();
        // The first call only opens the stream.
        let start = Instant::now();
        while test.playback.still.is_empty() {
            test.update();
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
        }
        assert_eq!((tick.moving, test.update().wake), (0, None));
        assert!(test.playback.playing.is_empty());
    }

    #[test]
    fn a_gif_without_a_preview_waits_for_one() {
        let mut test = Test::new("waiting", 2, &[1, 2]);
        test.most = 1;
        // Previews with another cap than the one asked for.
        test.fps = 30;
        test.ready = 0;
        let start = Instant::now();
        loop {
            let tick = test.update();
            if tick.without_preview == [0] && tick.moving == 0 {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            thread::sleep(Duration::from_millis(1));
        }
        let folder = test._dir.path().join("cache");
        store_preview(&folder, &test._dir.path().join("00.gif"), 30);
        test.ready = 1;
        let start = Instant::now();
        while test.moving() != [0] {
            test.update();
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn squares_are_shared_and_used_again() {
        let ctx = egui::Context::default();
        let mut atlas = Atlas::default();
        let slots: Vec<_> = (0..17).map(|_| atlas.take(&ctx, [256, 100])).collect();
        assert!(slots[..16].iter().all(|slot| slot.page == slots[0].page));
        assert_ne!(slots[16].page, slots[0].page);
        atlas.give_back(slots[3]);
        assert_eq!(atlas.take(&ctx, [200, 256]), slots[3]);
        // Another size gets its own page, and empty ones make way for it.
        for slot in slots {
            atlas.give_back(slot);
        }
        let small = atlas.take(&ctx, [60, 30]);
        assert_eq!(atlas.pages.iter().flatten().count(), 1);
        assert_eq!(atlas.pages[small.page].as_ref().unwrap().side, 64);
        let shown = atlas.shown(small, [60, 30]).unwrap();
        assert_eq!(shown.size, vec2(60.0, 30.0));
        assert_eq!(shown.uv.width() * PAGE as f32, 59.0);
        ctx.tex_manager().write().take_delta().clear();
    }

    #[test]
    fn gifs_that_are_still_listed_go_on_playing() {
        let mut test = Test::new("relist", 3, &[1, 2]);
        test.settle();
        let before = test.playback.picture(1).unwrap();
        // The first went, and another came between the other two.
        let mut files: Vec<PathBuf> = test.playback.files.to_vec();
        files.remove(0);
        files.insert(1, test._dir.path().join("new.png"));
        test.playback
            .relist(files.into(), |old| [None, Some(0), Some(2)][old]);
        // At once, with the same picture, from the same place on the card.
        assert_eq!(test.moving(), [0, 2]);
        let after = test.playback.picture(0).unwrap();
        assert_eq!((after.texture, after.uv), (before.texture, before.uv));
        test.view.visible = 0..3;
        assert_eq!(test.settle().moving, 2);
    }
}
