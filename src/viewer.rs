//! One file shown large, in place of the grid.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::text_selection::LabelSelectionState;
use eframe::egui::{
    self, Align, Atom, Color32, Event, IdSalt, Key, Layout, MouseWheelUnit, PointerButton, Pos2,
    Rect, Role, Sense, TextureHandle, TextureOptions, Vec2, WidgetInfo, pos2, vec2,
};

use crate::animation::{Animation, Next};
use crate::full::{AHEAD, Decoded, Decoders, Request};
use crate::icons::Icon;
use crate::number::grouped;
use crate::picture_menu;
use crate::search::Vocabulary;
use crate::thumbnails::Shown;
use crate::tiles::Tiles;
use crate::video::session::Session;

mod controls;
mod menu;
mod picked;

pub use menu::Asked;
use picked::Picked;

/// The most a picture can be enlarged.
const LARGEST_SCALE: f32 = 16.0;
/// How much one notch of a mouse wheel, or one press of + or -, zooms.
const ZOOM_STEP: f32 = 1.25;
/// A frame due this soon is shown now, rather than woken for.
const EARLY: Duration = Duration::from_millis(4);
/// Later than this and a GIF carries on from now instead of hurrying to catch
/// up.
const STALLED: Duration = Duration::from_millis(250);
/// What is behind the picture.
pub const BACKDROP: Color32 = Color32::from_gray(0x14);
/// The buttons to the previous and next file, over the sides of the picture.
const ARROW: Vec2 = vec2(40.0, 56.0);
/// How far in from the side they are.
const INSET: f32 = 12.0;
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
/// And what it does besides with a video.
const VIDEO_KEYS: [Key; 2] = [Key::Space, Key::M];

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

/// One of the buttons over the sides of the picture.
struct Arrow {
    response: egui::Response,
    icon: Icon,
    /// There is a file that way.
    enabled: bool,
}

impl Arrow {
    fn paint(&self, ui: &egui::Ui) {
        let hovered = self.enabled && self.response.hovered();
        let fill = Color32::from_gray(if hovered { 0x46 } else { 0x2a });
        let colour = if self.enabled {
            Color32::WHITE
        } else {
            Color32::from_gray(0x6e)
        };
        let painter = ui.painter();
        painter.rect_filled(self.response.rect, 8.0, fill);
        self.icon.paint(painter, self.response.rect, 20.0, colour);
    }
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
    video: Option<Session>,
    muted: bool,
    /// Whether videos go round, as the settings say.
    looping: bool,
    /// When the pointer last moved over a video, by egui's clock.
    stirred: Option<f64>,
    controls_shown: bool,
    /// The size of the space in pixels, when last drawn.
    space: Vec2,
    /// The tags queued for the search, which stay from one file to the next.
    picked: Picked,
    /// What Enter took from the queue, for the search.
    search: Option<String>,
    /// Where the menu on the picture is, while it is open.
    menu: Option<Pos2>,
    /// What was asked to be done with the file, which is for the window to do.
    asked: Option<Asked>,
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
            video: None,
            muted: false,
            looping: true,
            stirred: None,
            controls_shown: false,
            space: ctx.content_rect().size() * ctx.pixels_per_point(),
            picked: Picked::default(),
            search: None,
            menu: None,
            asked: None,
            sleep: None,
        }
    }

    /// The file on screen.
    pub fn index(&self) -> usize {
        self.index
    }

    /// The path of the file on screen.
    pub fn file(&self) -> &Path {
        &self.files[self.index]
    }

    /// Whether the tag `name` is queued for the search, and if so whether to
    /// leave it out.
    pub fn queued(&self, name: &str) -> Option<bool> {
        self.picked.holds(name)
    }

    /// Queues the tag `name` for the search, to add or to leave out. With
    /// `button`, one already queued that way is taken out instead.
    pub fn queue(&mut self, name: &str, exclude: bool, button: bool) {
        if button {
            self.picked.press(name, exclude);
        } else {
            self.picked.add(name, exclude);
        }
    }

    /// What Enter asked to be added to the search, once.
    pub fn take_search(&mut self) -> Option<String> {
        self.search.take()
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
            self.video = None;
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
            self.video = None;
            self.menu = None;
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
            Decoded::Moving(size) => *size,
            Decoded::Video(info) => [info.width, info.height],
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

    /// Acts on the keys. Call before drawing, and not while a tag is being
    /// typed elsewhere. Returns whether to close.
    ///
    /// The keys it uses are taken out of the input, or the grid would act on
    /// the same Esc in the frame that closes this.
    pub fn keys(&mut self, ctx: &egui::Context) -> bool {
        // Only the queue's box can be typed in, so no other control keeps the
        // keys.
        let field = Picked::field();
        let mut typing = self.picked.is_shown() && ctx.memory(|memory| memory.has_focus(field));
        // With its list of suggestions open, Enter and Esc are for the list.
        let suggesting = typing && self.picked.suggesting();
        // The keys for copying are for the text being typed, or for words that
        // are selected in a label, which egui copies.
        let words =
            ctx.text_edit_focused() || ctx.plugin::<LabelSelectionState>().lock().has_selection();
        ctx.memory_mut(|memory| {
            if let Some(focused) = memory.focused()
                && !(typing && focused == field)
            {
                memory.surrender_focus(focused);
            }
        });
        let mut used = Vec::new();
        let mut copy = false;
        let mut slashed = false;
        let video = self.is_video();
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                copy |= *event == Event::Copy && !words;
                // A `/` typed into the box is only a `/`. Else it opens the
                // box, and what follows is typed there.
                if !typing && matches!(event, Event::Text(text) if text == "/") {
                    (slashed, typing) = (true, true);
                    return false;
                }
                let Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = *event
                else {
                    return true;
                };
                // Those with Cmd or Ctrl are egui's, to size the controls. In
                // the box, only Enter and Esc are not for what is typed.
                let ours = !modifiers.command
                    && !modifiers.ctrl
                    && (KEYS.contains(&key) || (video && VIDEO_KEYS.contains(&key)))
                    && (!typing || (!suggesting && matches!(key, Key::Enter | Key::Escape)));
                if ours {
                    used.push(key);
                }
                !ours
            });
        });
        if copy {
            self.copy();
        }
        if slashed {
            self.picked.open(ctx);
        }
        let mut close = false;
        for key in used {
            match key {
                // With the bar shown, Enter and Esc are for it.
                Key::Escape if self.picked.is_shown() => {
                    self.picked.take();
                    ctx.memory_mut(|memory| memory.surrender_focus(field));
                }
                Key::Enter if self.picked.is_shown() => {
                    let queued = self.picked.take();
                    ctx.memory_mut(|memory| memory.surrender_focus(field));
                    if !queued.trim().is_empty() {
                        self.search = Some(queued);
                        close = true;
                        break;
                    }
                }
                Key::Escape => close = true,
                Key::ArrowLeft | Key::ArrowUp => self.previous(),
                Key::ArrowRight | Key::ArrowDown => self.next(),
                Key::F | Key::Num0 => self.zoom_to(Zoom::Fit),
                Key::Num1 => self.zoom_to(Zoom::Scale(1.0)),
                Key::Plus | Key::Equals => self.zoom_by(ZOOM_STEP),
                Key::Minus => self.zoom_by(1.0 / ZOOM_STEP),
                Key::Space => self.pause_or_play(),
                Key::M => self.set_muted(!self.muted),
                _ => {}
            }
        }
        close
    }

    /// What the top bar has between its ends: the way back, the file's name
    /// and place, and the zoom buttons. Returns whether to close.
    pub fn bar(&mut self, ui: &mut egui::Ui) -> bool {
        let gap = ui.spacing().item_spacing.x;
        ui.spacing_mut().button_padding.x = 10.0;
        let mut close = false;
        // From the right, so that a narrow window cuts the name short and not
        // the buttons.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // The two zoom buttons stand together.
            ui.spacing_mut().item_spacing.x = 2.0;
            let actual = self.placing.zoom == Zoom::Scale(1.0);
            let button = egui::Button::new("Actual size")
                .selected(actual)
                .frame_when_inactive(true);
            let clicked = ui.add(button).on_hover_text("1").clicked();
            if clicked {
                self.zoom_to(Zoom::Scale(1.0));
            }
            ui.spacing_mut().item_spacing.x = gap;
            let fitted = self.placing.zoom == Zoom::Fit;
            let button = egui::Button::new("Fit")
                .selected(fitted)
                .frame_when_inactive(true);
            if ui.add(button).on_hover_text("F").clicked() {
                self.zoom_to(Zoom::Fit);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                close = back_button(ui);
                self.title(ui);
            });
        });
        close
    }

    /// The file's name and its place among the others, in the middle of what
    /// is left of the top bar.
    fn title(&self, ui: &mut egui::Ui) {
        let name = self.files[self.index].file_name().unwrap_or_default();
        let name = name.to_string_lossy();
        let place = format!(
            "{} of {}",
            grouped(self.index + 1),
            grouped(self.files.len())
        );
        let font = egui::TextStyle::Body.resolve(ui.style());
        let width = |text: &str| {
            let galley = ui
                .painter()
                .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE);
            galley.size().x.ceil()
        };
        let gap = ui.spacing().item_spacing.x;
        let rest = ui.available_width();
        let place_width = width(&place);
        let name_width = width(&name).min((rest - gap - place_width).max(0.0));
        ui.add_space(((rest - name_width - gap - place_width) / 2.0).max(0.0));
        let size = vec2(name_width, ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            let name = egui::RichText::new(name).strong();
            ui.add(egui::Label::new(name).truncate());
        });
        ui.label(place);
    }

    /// The picture's size in pixels and the zoom, for the bottom bar, once
    /// known.
    pub fn details(&self) -> Option<(String, String)> {
        let size = self.size()?;
        let scale = self.placing.scale(size, self.space);
        Some((
            format!("{} × {}", size.x, size.y),
            format!("{:.0}%", scale * 100.0),
        ))
    }

    /// The buttons to the previous and next file, unless there is only one.
    /// Call after the picture's own space is allocated, so that they are over
    /// it.
    fn arrows(&self, ui: &mut egui::Ui, area: Rect) -> Option<[Arrow; 2]> {
        if self.files.len() < 2 {
            return None;
        }
        let top = area.center().y - ARROW.y / 2.0;
        let sides = [
            (
                Icon::Previous,
                "Previous picture",
                "Left arrow",
                area.left() + INSET,
                self.index > 0,
            ),
            (
                Icon::Next,
                "Next picture",
                "Right arrow",
                area.right() - INSET - ARROW.x,
                self.index + 1 < self.files.len(),
            ),
        ];
        Some(sides.map(|(icon, name, key, left, enabled)| {
            let rect = Rect::from_min_size(pos2(left, top).round(), ARROW);
            // They sense drags too, or one that starts on them would move the
            // picture beneath. For the same reason they are never disabled.
            let response = ui.interact(rect, ui.scope_id().with(name), Sense::click_and_drag());
            response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
            Arrow {
                response: response.on_hover_text(key),
                icon,
                enabled,
            }
        }))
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

    /// Draws the picture, and its menu while that is open. `placeholder` is
    /// what the grid has of the file, to show until it is decoded, and
    /// `vocabulary` what to suggest in the search bar over it. Returns what was
    /// asked to be done with the file.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        placeholder: Option<Shown>,
        vocabulary: &Arc<Vocabulary>,
    ) -> Option<Asked> {
        let area = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(area, Sense::CLICK | Sense::DRAG);
        let ctx = ui.ctx().clone();
        let points = ctx.pixels_per_point();
        self.space = (area.size() * points).max(Vec2::splat(1.0));
        // What the bars, drawn before this, were told.
        let told = self.details();
        let arrows = self.arrows(ui, area);
        self.receive();
        self.sleep = None;
        if let Some(size) = self.size() {
            let over_arrow = arrows
                .iter()
                .flatten()
                .find_map(|arrow| arrow.response.hover_pos());
            self.input(ui, &response, over_arrow, area, size);
        }
        self.picture(ui, area, placeholder);
        for arrow in arrows.iter().flatten() {
            arrow.paint(ui);
        }
        let controls = self.controls_rect(&ctx, area);
        if let Some(rect) = controls {
            self.controls(ui, rect);
        }
        let shown = self.picked.is_shown();
        self.picked.show(ui, area, vocabulary);
        // Typing or a click elsewhere may have closed it, which it shows in the
        // next frame.
        if shown && !self.picked.is_shown() {
            ctx.request_repaint();
        }
        // A Mac's click with Ctrl is a right click, which does nothing here.
        if let Some([previous, next]) = &arrows
            && !picture_menu::control_held(&ctx)
        {
            // Once drawn, as `placeholder` is of the file they leave.
            let before = self.index;
            if previous.response.clicked() {
                self.previous();
            }
            if next.response.clicked() {
                self.next();
            }
            if self.index != before {
                ctx.request_repaint();
            }
        }
        if self.details() != told {
            ctx.request_repaint();
        }
        // Not on the arrows or the bars, which are over the picture.
        let bar = self.picked.is_shown().then(|| Picked::rect(area));
        let covered: Vec<Rect> = arrows
            .iter()
            .flatten()
            .map(|arrow| arrow.response.rect)
            .chain(bar)
            .chain(controls)
            .collect();
        self.menu(&ctx, &response, |at| {
            area.contains(at) && !covered.iter().any(|rect| rect.contains(at))
        });
        self.asked.take()
    }

    /// Draws the picture itself, or what stands in for it.
    fn picture(&mut self, ui: &mut egui::Ui, area: Rect, placeholder: Option<Shown>) {
        let ctx = ui.ctx().clone();
        let points = ctx.pixels_per_point();
        let painter = ui.painter_at(area);
        // From the top left of the space in pixels, to points on screen.
        let on_screen = |rect: Rect| {
            let origin = (area.min.to_vec2() * points).round();
            Rect::from_min_max(
                ((rect.min.to_vec2() + origin) / points).to_pos2(),
                ((rect.max.to_vec2() + origin) / points).to_pos2(),
            )
        };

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
        let whole = on_screen(self.placing.rect(size, self.space));
        match self.decoded.get(&self.index) {
            Some(Decoded::Still(still)) => {
                if self.tiles.draw(&ctx, &painter, still, whole) {
                    ctx.request_repaint();
                }
            }
            Some(Decoded::Video(_)) => {
                let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                let picture = self
                    .play_video(&ctx, Instant::now())
                    .map(|texture| (texture, all))
                    .or(placeholder.map(|shown| (shown.texture, shown.uv)));
                if let Some((texture, uv)) = picture {
                    painter.image(texture, whole, uv, Color32::WHITE);
                }
            }
            Some(Decoded::Moving(_)) => {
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
    fn input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        over_arrow: Option<Pos2>,
        area: Rect,
        size: Vec2,
    ) {
        let points = ui.ctx().pixels_per_point();
        let from_middle = |at: Pos2| (at - area.center()) * points;
        if response.dragged_by(PointerButton::Primary) {
            let scale = self.placing.scale(size, self.space);
            self.placing.centre -= response.drag_delta() * points / scale;
        }
        // Not the second of two clicks if it is one that opens the menu.
        if response.double_clicked_by(PointerButton::Primary)
            && !picture_menu::control_held(ui.ctx())
            && let Some(at) = response.interact_pointer_pos()
        {
            let zoom = match self.placing.zoom {
                Zoom::Fit => Zoom::Scale(1.0),
                Zoom::Scale(_) => Zoom::Fit,
            };
            self.placing
                .zoom_to(zoom, from_middle(at), size, self.space);
        }
        // The wheel and the pinch work over the arrows too.
        let Some(pointer) = response.hover_pos().or(over_arrow) else {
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

    /// Moves what moves on, and returns its texture once it has a picture.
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
                        let error = "it cannot be read".to_owned();
                        self.decoded.insert(self.index, Decoded::Failed(error));
                        ctx.request_repaint();
                    }
                    return playing.texture.as_ref().map(TextureHandle::id);
                }
            };
            match (&mut playing.texture, frame.part) {
                (None, Some((_, picture))) => {
                    let texture =
                        ctx.load_texture("moving picture", picture, TextureOptions::LINEAR);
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

/// The button that goes back to the grid. Returns whether it was clicked.
fn back_button(ui: &mut egui::Ui) -> bool {
    let icon = IdSalt::new("back");
    let button = egui::Button::new((Atom::custom(icon, Vec2::splat(14.0)), "Back"));
    let drawn = button.atom_ui(ui);
    if let Some(rect) = drawn.rect(icon) {
        let colour = ui.style().interact(&drawn.response).fg_stroke.color;
        Icon::Back.paint(ui.painter(), rect, 14.0, colour);
    }
    drawn
        .response
        .on_hover_text("Back to the grid (Esc)")
        .clicked()
}

#[cfg(test)]
mod tests;
