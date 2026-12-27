//! One file shown large, in place of the grid.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, Event, Key, MouseWheelUnit, PointerButton, Pos2, Rect, Sense, TextureHandle,
    TextureOptions, Vec2, pos2, vec2,
};

use crate::animation::{Animation, Next};
use crate::full::{AHEAD, Decoded, Decoders, Request};
use crate::thumbnails::Shown;
use crate::tiles::Tiles;

/// The most a picture can be enlarged.
const LARGEST_SCALE: f32 = 16.0;
/// How much one notch of a mouse wheel, or one press of + or -, zooms.
const ZOOM_STEP: f32 = 1.25;
/// A frame due this soon is shown now, rather than woken for.
const EARLY: Duration = Duration::from_millis(4);
/// Later than this and a GIF carries on from now instead of hurrying to catch
/// up.
const STALLED: Duration = Duration::from_millis(250);
/// What the viewer does something with.
const KEYS: [Key; 12] = [
    Key::Escape,
    Key::ArrowLeft,
    Key::ArrowUp,
    Key::ArrowRight,
    Key::ArrowDown,
    Key::F,
    Key::Num0,
    Key::Num1,
    Key::Plus,
    Key::Equals,
    Key::Minus,
    Key::Enter,
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Zoom {
    /// As large as the space allows.
    Fit,
    /// Pixels of the screen per pixel of the picture. 1 is actual size.
    Scale(f32),
}

/// Where the picture is in its space. Both are measured in pixels of the
/// screen, except `centre`, which is in pixels of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placing {
    zoom: Zoom,
    /// The point of the picture in the middle of the space.
    centre: Vec2,
}

impl Default for Placing {
    fn default() -> Self {
        Self {
            zoom: Zoom::Fit,
            centre: Vec2::ZERO,
        }
    }
}

impl Placing {
    fn fit(picture: Vec2, space: Vec2) -> f32 {
        (space.x / picture.x).min(space.y / picture.y)
    }

    fn scale(&self, picture: Vec2, space: Vec2) -> f32 {
        match self.zoom {
            Zoom::Fit => Self::fit(picture, space),
            Zoom::Scale(scale) => scale,
        }
    }

    /// Keeps the picture from being dragged away. A side shorter than the
    /// space is in the middle of it.
    fn settle(&mut self, picture: Vec2, space: Vec2) {
        let scale = self.scale(picture, space);
        let side = |centre: f32, picture: f32, space: f32| {
            let half = space / 2.0 / scale;
            if picture <= 2.0 * half {
                picture / 2.0
            } else {
                centre.clamp(half, picture - half)
            }
        };
        self.centre = vec2(
            side(self.centre.x, picture.x, space.x),
            side(self.centre.y, picture.y, space.y),
        );
    }

    /// Zooms to `zoom`, keeping what is under `at` where it is. `at` is
    /// measured from the middle of the space.
    fn zoom_to(&mut self, zoom: Zoom, at: Vec2, picture: Vec2, space: Vec2) {
        let point = self.centre + at / self.scale(picture, space);
        self.zoom = zoom;
        self.centre = point - at / self.scale(picture, space);
        self.settle(picture, space);
    }

    fn zoom_by(&mut self, factor: f32, at: Vec2, picture: Vec2, space: Vec2) {
        let fit = Self::fit(picture, space);
        // No smaller than fitted, or than actual size for a small picture.
        let smallest = fit.min(1.0);
        let scale = (self.scale(picture, space) * factor).clamp(smallest, LARGEST_SCALE.max(fit));
        // Fitted again follows the window as it is resized.
        let zoom = if (scale / fit - 1.0).abs() < 0.001 {
            Zoom::Fit
        } else {
            Zoom::Scale(scale)
        };
        self.zoom_to(zoom, at, picture, space);
    }

    /// Where the whole picture is drawn, from the top left of the space.
    fn rect(&self, picture: Vec2, space: Vec2) -> Rect {
        let scale = self.scale(picture, space);
        // On whole pixels, so that actual size is sharp.
        let min = (space / 2.0 - self.centre * scale).round();
        Rect::from_min_size(min.to_pos2(), picture * scale)
    }
}

struct Playing {
    animation: Animation,
    texture: Option<TextureHandle>,
    /// When the next frame replaces this one.
    due: Instant,
}

pub struct Viewer {
    files: Arc<[PathBuf]>,
    index: usize,
    /// The file it was opened on.
    opened: usize,
    placing: Placing,
    decoders: Decoders,
    /// The file on screen and those either side of it.
    decoded: HashMap<usize, Decoded>,
    tiles: Tiles,
    playing: Option<Playing>,
    /// The size of the space in pixels, when last drawn.
    space: Vec2,
    /// The scale the picture was last drawn at.
    scale: f32,
    /// How long the last frame asked to sleep until the next GIF frame.
    pub sleep: Option<Duration>,
}

impl Viewer {
    pub fn open(files: Arc<[PathBuf]>, index: usize, ctx: &egui::Context) -> Self {
        Self {
            decoders: Decoders::start(Arc::clone(&files), ctx.clone()),
            files,
            index,
            opened: index,
            placing: Placing::default(),
            decoded: HashMap::new(),
            tiles: Tiles::default(),
            playing: None,
            space: ctx.content_rect().size() * ctx.pixels_per_point(),
            scale: 1.0,
            sleep: None,
        }
    }

    /// The file on screen.
    pub fn index(&self) -> usize {
        self.index
    }

    /// Whether the arrows have left the file it was opened on.
    pub fn moved(&self) -> bool {
        self.index != self.opened
    }

    /// The list of files changed. `moved` says where a file is now, and `kept`
    /// the same for one whose contents did not change. Returns false if the
    /// file on screen is no longer in the list.
    pub fn relist(
        &mut self,
        files: Arc<[PathBuf]>,
        moved: impl Fn(usize) -> Option<usize>,
        kept: impl Fn(usize) -> Option<usize>,
        ctx: &egui::Context,
    ) -> bool {
        let Some(index) = moved(self.index) else {
            return false;
        };
        let decoded = self.decoded.remove(&self.index);
        self.decoded.clear();
        if kept(self.index).is_some() {
            self.decoded.extend(decoded.map(|decoded| (index, decoded)));
        } else {
            self.tiles = Tiles::default();
            self.playing = None;
        }
        self.opened = moved(self.opened).unwrap_or(index);
        self.index = index;
        // What is being decoded is asked for by its old place.
        self.decoders = Decoders::start(Arc::clone(&files), ctx.clone());
        self.files = files;
        true
    }

    /// Shows another file.
    pub fn go(&mut self, index: usize) {
        if index != self.index && index < self.files.len() {
            self.index = index;
            self.placing = Placing::default();
            self.tiles = Tiles::default();
            self.playing = None;
        }
    }

    fn previous(&mut self) {
        self.go(self.index.saturating_sub(1));
    }

    fn next(&mut self) {
        self.go(self.index + 1);
    }

    /// The size of the picture on screen, once known.
    fn size(&self) -> Option<Vec2> {
        let [width, height] = match self.decoded.get(&self.index)? {
            Decoded::Still(still) => still.size(),
            Decoded::Gif(size) => *size,
            Decoded::Later | Decoded::Failed(_) => return None,
        };
        Some(vec2(width as f32, height as f32))
    }

    /// Zooms about the middle of the space.
    fn zoom_by(&mut self, factor: f32) {
        if let Some(size) = self.size() {
            self.placing.zoom_by(factor, Vec2::ZERO, size, self.space);
        }
    }

    fn zoom_to(&mut self, zoom: Zoom) {
        if let Some(size) = self.size() {
            self.placing.zoom_to(zoom, Vec2::ZERO, size, self.space);
        }
    }

    /// Acts on the keys. Call before drawing. Returns whether to close.
    ///
    /// The keys it uses are taken out of the input, or the grid would act on
    /// the same Esc in the frame that closes this.
    pub fn keys(&mut self, ctx: &egui::Context) -> bool {
        // There is nothing to type in, so no control keeps the keys.
        ctx.memory_mut(|memory| {
            if let Some(focused) = memory.focused() {
                memory.surrender_focus(focused);
            }
        });
        let mut used = Vec::new();
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = *event
                else {
                    return true;
                };
                // Those with Cmd or Ctrl are egui's, to size the controls.
                let ours = !modifiers.command && !modifiers.ctrl && KEYS.contains(&key);
                if ours {
                    used.push(key);
                }
                !ours
            });
        });
        let mut close = false;
        for key in used {
            match key {
                Key::Escape => close = true,
                Key::ArrowLeft | Key::ArrowUp => self.previous(),
                Key::ArrowRight | Key::ArrowDown => self.next(),
                Key::F | Key::Num0 => self.zoom_to(Zoom::Fit),
                Key::Num1 => self.zoom_to(Zoom::Scale(1.0)),
                Key::Plus | Key::Equals => self.zoom_by(ZOOM_STEP),
                Key::Minus => self.zoom_by(1.0 / ZOOM_STEP),
                _ => {}
            }
        }
        close
    }

    /// The controls in the top bar. Returns whether to close.
    pub fn bar(&mut self, ui: &mut egui::Ui) -> bool {
        let close = ui
            .button("Back")
            .on_hover_text("Back to the grid (Esc)")
            .clicked();
        if ui.button("Previous").on_hover_text("Left arrow").clicked() {
            self.previous();
        }
        if ui.button("Next").on_hover_text("Right arrow").clicked() {
            self.next();
        }
        ui.separator();
        let fitted = self.placing.zoom == Zoom::Fit;
        if ui
            .selectable_label(fitted, "Fit")
            .on_hover_text("F")
            .clicked()
        {
            self.zoom_to(Zoom::Fit);
        }
        let actual = self.placing.zoom == Zoom::Scale(1.0);
        if ui
            .selectable_label(actual, "Actual size")
            .on_hover_text("1")
            .clicked()
        {
            self.zoom_to(Zoom::Scale(1.0));
        }
        if let Some(size) = self.size() {
            ui.label(format!("{:.0}%", self.scale * 100.0));
            ui.label(format!("{} × {}", size.x, size.y));
        }
        ui.separator();
        ui.label(format!("{} of {}", self.index + 1, self.files.len()));
        let name = self.files[self.index].file_name().unwrap_or_default();
        ui.add(egui::Label::new(name.to_string_lossy()).truncate());
        close
    }

    /// Takes what has been decoded, and asks for what is wanted next.
    fn receive(&mut self) {
        for (index, decoded) in self.decoders.collect() {
            self.decoded.insert(index, decoded);
        }
        let last = self.files.len() - 1;
        let near = [
            self.index,
            (self.index + 1).min(last),
            self.index.saturating_sub(1),
        ];
        // And of the others, not those that take a lot of memory.
        let current = self.index;
        self.decoded.retain(|&index, decoded| {
            let large = matches!(decoded, Decoded::Still(still) if still.bytes() > AHEAD);
            index == current || (near.contains(&index) && !large)
        });
        // What was too large to decode ahead is wanted once it is on screen.
        if matches!(self.decoded.get(&self.index), Some(Decoded::Later)) {
            self.decoded.remove(&self.index);
        }
        let space = [self.space.x as u32, self.space.y as u32];
        let wanted = near
            .into_iter()
            .filter(|index| !self.decoded.contains_key(index))
            .map(|index| Request {
                index,
                ahead: index != self.index,
                space,
            })
            .collect();
        self.decoders.want(wanted);
    }

    /// Draws the picture. `placeholder` is what the grid has of the file, to
    /// show until it is decoded.
    pub fn show(&mut self, ui: &mut egui::Ui, placeholder: Option<Shown>) {
        let area = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(area, Sense::CLICK | Sense::DRAG);
        let ctx = ui.ctx().clone();
        let points = ctx.pixels_per_point();
        self.space = (area.size() * points).max(Vec2::splat(1.0));
        self.receive();
        self.sleep = None;
        let painter = ui.painter_at(area);
        // From the top left of the space in pixels, to points on screen.
        let on_screen = |rect: Rect| {
            let origin = (area.min.to_vec2() * points).round();
            Rect::from_min_max(
                ((rect.min.to_vec2() + origin) / points).to_pos2(),
                ((rect.max.to_vec2() + origin) / points).to_pos2(),
            )
        };

        if let Some(size) = self.size() {
            self.input(ui, &response, area, size);
        }
        let Some(size) = self.size() else {
            if let Some(Decoded::Failed(error)) = self.decoded.get(&self.index) {
                let text = format!("Could not show this file: {error}");
                painter.text(
                    area.center(),
                    egui::Align2::CENTER_CENTER,
                    text,
                    egui::FontId::proportional(14.0),
                    ui.visuals().error_fg_color,
                );
                return;
            }
            if let Some(shown) = placeholder {
                let fitted = Placing::default();
                let mut placing = fitted;
                placing.settle(shown.size, self.space);
                let rect = placing.rect(shown.size, self.space);
                painter.image(shown.texture, on_screen(rect), shown.uv, Color32::WHITE);
            }
            ui.put(
                Rect::from_center_size(area.center(), Vec2::splat(32.0)),
                egui::Spinner::new(),
            );
            return;
        };

        self.placing.settle(size, self.space);
        self.scale = self.placing.scale(size, self.space);
        let whole = on_screen(self.placing.rect(size, self.space));
        match self.decoded.get(&self.index) {
            Some(Decoded::Still(still)) => {
                if self.tiles.draw(&ctx, &painter, still, whole) {
                    ctx.request_repaint();
                }
            }
            Some(Decoded::Gif(_)) => {
                let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                let picture = self
                    .play(&ctx, Instant::now())
                    .map(|texture| (texture, all))
                    .or(placeholder.map(|shown| (shown.texture, shown.uv)));
                if let Some((texture, uv)) = picture {
                    painter.image(texture, whole, uv, Color32::WHITE);
                }
            }
            _ => {}
        }
    }

    /// Zooms and drags with the mouse or trackpad.
    fn input(&mut self, ui: &egui::Ui, response: &egui::Response, area: Rect, size: Vec2) {
        let points = ui.ctx().pixels_per_point();
        let from_middle = |at: Pos2| (at - area.center()) * points;
        if response.dragged_by(PointerButton::Primary) {
            let scale = self.placing.scale(size, self.space);
            self.placing.centre -= response.drag_delta() * points / scale;
        }
        if response.double_clicked_by(PointerButton::Primary)
            && let Some(at) = response.interact_pointer_pos()
        {
            let zoom = match self.placing.zoom {
                Zoom::Fit => Zoom::Scale(1.0),
                Zoom::Scale(_) => Zoom::Fit,
            };
            self.placing
                .zoom_to(zoom, from_middle(at), size, self.space);
        }
        let Some(pointer) = response.hover_pos() else {
            return;
        };
        let at = from_middle(pointer);
        // A pinch, or a wheel with Cmd or Ctrl held.
        let mut factor = ui.input(|input| input.zoom_delta());
        let mut pan = Vec2::ZERO;
        ui.input(|input| {
            for event in &input.events {
                let Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } = event
                else {
                    continue;
                };
                if modifiers.command || modifiers.ctrl {
                    continue;
                }
                match unit {
                    // A trackpad moves the picture, and a wheel zooms.
                    MouseWheelUnit::Point => pan += *delta,
                    MouseWheelUnit::Line | MouseWheelUnit::Page => {
                        factor *= ZOOM_STEP.powf(delta.y.clamp(-4.0, 4.0));
                    }
                }
            }
        });
        if pan != Vec2::ZERO {
            let scale = self.placing.scale(size, self.space);
            self.placing.centre -= pan * points / scale;
        }
        if factor != 1.0 {
            self.placing.zoom_by(factor, at, size, self.space);
        }
    }

    /// Moves the GIF on, and returns its texture once it has a picture.
    fn play(&mut self, ctx: &egui::Context, now: Instant) -> Option<egui::TextureId> {
        let playing = self.playing.get_or_insert_with(|| Playing {
            animation: Animation::start(self.files[self.index].clone(), ctx.clone()),
            texture: None,
            due: now,
        });
        // No more in one frame than could have been waiting.
        for _ in 0..3 {
            if playing.due > now + EARLY {
                break;
            }
            let frame = match playing.animation.next_frame() {
                Next::Frame(frame) => frame,
                // Its thread redraws the window when there is one.
                Next::NotYet => return playing.texture.as_ref().map(TextureHandle::id),
                Next::Over => {
                    if playing.texture.is_none() {
                        let error = "it cannot be read as a GIF".to_owned();
                        self.decoded.insert(self.index, Decoded::Failed(error));
                        ctx.request_repaint();
                    }
                    return playing.texture.as_ref().map(TextureHandle::id);
                }
            };
            match (&mut playing.texture, frame.part) {
                (None, Some((_, picture))) => {
                    let texture = ctx.load_texture("full GIF", picture, TextureOptions::LINEAR);
                    playing.texture = Some(texture);
                    playing.due = now;
                }
                (Some(texture), Some((at, picture))) => {
                    texture.set_partial(at, picture, TextureOptions::LINEAR);
                }
                (_, None) => {}
            }
            if now.saturating_duration_since(playing.due) > STALLED {
                playing.due = now;
            }
            playing.due += frame.duration;
        }
        let wait = playing.due.saturating_duration_since(now);
        self.sleep = Some(wait);
        ctx.request_repaint_after(wait);
        playing.texture.as_ref().map(TextureHandle::id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACE: Vec2 = Vec2::new(1000.0, 800.0);

    #[test]
    fn fitting_fills_the_space_and_keeps_the_proportions() {
        let mut placing = Placing::default();
        let picture = vec2(4000.0, 2000.0);
        placing.settle(picture, SPACE);
        assert_eq!(placing.scale(picture, SPACE), 0.25);
        let expected = Rect::from_min_size(pos2(0.0, 150.0), vec2(1000.0, 500.0));
        assert_eq!(placing.rect(picture, SPACE), expected);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let picture = vec2(4000.0, 4000.0);
        let mut placing = Placing::default();
        placing.settle(picture, SPACE);
        let at = vec2(100.0, -200.0);
        let under = |placing: &Placing| placing.centre + at / placing.scale(picture, SPACE);
        placing.zoom_to(Zoom::Scale(1.0), Vec2::ZERO, picture, SPACE);
        let before = under(&placing);
        placing.zoom_by(2.0, at, picture, SPACE);
        assert_eq!(placing.zoom, Zoom::Scale(2.0));
        assert!((under(&placing) - before).length() < 0.01);
    }

    #[test]
    fn zoom_stays_between_fitted_and_the_most() {
        let picture = vec2(4000.0, 4000.0);
        let mut placing = Placing::default();
        placing.zoom_by(0.5, Vec2::ZERO, picture, SPACE);
        assert_eq!(placing.zoom, Zoom::Fit);
        placing.zoom_by(1e6, Vec2::ZERO, picture, SPACE);
        assert_eq!(placing.zoom, Zoom::Scale(LARGEST_SCALE));

        // A small picture is fitted larger than it is, and can be zoomed out
        // to its own size.
        let small = vec2(100.0, 100.0);
        let mut placing = Placing::default();
        assert_eq!(placing.scale(small, SPACE), 8.0);
        placing.zoom_by(0.01, Vec2::ZERO, small, SPACE);
        assert_eq!(placing.zoom, Zoom::Scale(1.0));
    }

    #[test]
    fn the_picture_cannot_be_dragged_away() {
        let picture = vec2(3000.0, 500.0);
        let mut placing = Placing {
            zoom: Zoom::Scale(1.0),
            centre: vec2(-50.0, 9000.0),
        };
        placing.settle(picture, SPACE);
        // Against the left edge, and in the middle of the shorter side.
        assert_eq!(placing.centre, vec2(500.0, 250.0));
        placing.centre.x = 1e6;
        placing.settle(picture, SPACE);
        assert_eq!(placing.centre.x, 2500.0);
    }

    #[test]
    fn keys_it_uses_go_no_further() {
        let ctx = egui::Context::default();
        let files: Arc<[PathBuf]> = ["a.png", "b.png"].map(PathBuf::from).into();
        let mut viewer = Viewer::open(files, 0, &ctx);
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let input = egui::RawInput {
            events: vec![key(Key::ArrowRight), key(Key::Escape), key(Key::Tab)],
            ..Default::default()
        };
        let mut left = Vec::new();
        let mut close = false;
        let mut output = ctx.run_ui(input, |ui| {
            close = viewer.keys(ui.ctx());
            left = ui.input(|input| input.events.clone());
        });
        output.textures_delta.clear();
        assert!(close && viewer.moved() && viewer.index() == 1);
        assert_eq!(left, [key(Key::Tab)]);
    }
}
