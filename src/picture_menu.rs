//! The menu that a right click on a picture opens, at the pointer. It acts on
//! what is selected, and takes all clicks while it is open. The frame, the
//! lines for a file and the clicks outside are also for the menu on the picture
//! shown large, in `viewer/menu.rs`.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Align, Area, Button, Color32, Event, Id, Key, KeyboardShortcut, Layout, Modifiers, Order,
    PointerButton, Pos2, Rect, Response, RichText, Sense, Separator, Stroke, StrokeKind, Ui,
    UiKind, WidgetInfo, pos2, vec2,
};

use crate::copy::{self, What};
use crate::grid::Grid;
use crate::reveal;
use crate::selection::Selection;
use crate::tag_files::EXPORT_HOVER;
use crate::tagging::{Change, Panel, RATINGS, Summary, Targets, rose};

/// The width of what is in the menu.
const WIDTH: f32 = 226.0;
/// The height of its rows.
const ROW: f32 = 28.0;
const LETTER: f32 = 40.0;
const HEART: f32 = 34.0;
/// The side of the box on a line that is on or off.
const BOX: f32 = 14.0;

/// Copies what is selected, in the grid and while the menu is open. egui hears
/// these keys, and Ctrl+Insert on Windows, as `Event::Copy`.
pub const COPY: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::C);

/// What was chosen that is for the window to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Chosen {
    /// Show the file at this place large.
    Open(usize),
    /// Copy what is selected.
    Copy,
    /// Show the file at this place in the system's file manager.
    Reveal(usize),
    /// Write the text files of what is selected.
    Export,
    /// Tag what is selected with the chosen tagger.
    Tag,
    /// Take off what taggers gave what is selected.
    Untag,
}

/// What the menu is over.
pub struct Around<'a> {
    pub grid: &'a Grid,
    /// The files in the grid.
    pub files: &'a Arc<[PathBuf]>,
    pub selection: &'a mut Selection,
    /// Rates and makes favorites. `None` if there is no library.
    pub panel: Option<&'a mut Panel>,
    /// Whether an export can be started.
    pub export: bool,
}

struct Opened {
    at: Pos2,
    /// The picture that was right-clicked, and its place among the files.
    file: PathBuf,
    place: usize,
    /// How many files are selected and what they are, once looked at.
    selected: Option<(usize, What)>,
    /// What the selected pictures have, once the library has said.
    summary: Option<Arc<Summary>>,
    /// Enter was pressed, to open the picture.
    enter: bool,
    /// The keys for copying were pressed.
    copy: bool,
}

#[derive(Default)]
pub struct PictureMenu {
    opened: Option<Opened>,
}

impl PictureMenu {
    pub fn is_open(&self) -> bool {
        self.opened.is_some()
    }

    /// Opens the menu at `at`, for a right click on the file at `place`. A
    /// place without a file closes it.
    fn open(&mut self, ctx: &egui::Context, at: Pos2, place: usize, files: &[PathBuf]) {
        egui::Popup::close_all(ctx);
        // What the selection had is not what it has now, so no summary.
        self.opened = files.get(place).map(|file| Opened {
            at,
            file: file.clone(),
            place,
            selected: None,
            summary: None,
            enter: false,
            copy: false,
        });
        ctx.request_repaint();
    }

    pub fn close(&mut self) {
        self.opened = None;
    }

    /// While the menu is open, takes all keys and typed text but those that
    /// rate, make favorites, undo and redo. Those that open and copy are kept
    /// for `show`. Call before anything else reads them.
    pub fn keys(&mut self, ctx: &egui::Context) {
        let Some(opened) = &mut self.opened else {
            return;
        };
        let mut close = false;
        ctx.input_mut(|input| {
            input.events.retain(|event| match *event {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let command = modifiers.command || modifiers.ctrl;
                    match key {
                        Key::Escape => close = true,
                        Key::Enter if !command => opened.enter = true,
                        Key::Z | Key::Y => return command,
                        Key::G | Key::S | Key::Q | Key::E | Key::H => return !command,
                        _ => {}
                    }
                    false
                }
                Event::Copy => {
                    opened.copy = true;
                    false
                }
                Event::Text(_) | Event::Paste(_) | Event::Cut => false,
                _ => true,
            });
        });
        if close {
            self.close();
            ctx.request_repaint();
        }
    }

    /// Opens the menu on a picture that the grid says was right-clicked, and
    /// draws it while it is open. Rating and favorite are done here, by the
    /// panel, and the menu stays open to show them.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        around: Around,
        right_clicked: Option<(usize, Pos2)>,
    ) -> Option<Chosen> {
        let Around {
            grid,
            files,
            selection,
            mut panel,
            export,
        } = around;
        if let Some((place, at)) = right_clicked {
            self.open(ctx, at, place, files);
        }
        let opened = self.opened.as_mut()?;
        // The files may have been listed again since.
        if files.get(opened.place) != Some(&opened.file) {
            match files.iter().position(|file| *file == opened.file) {
                Some(place) => opened.place = place,
                None => {
                    self.close();
                    return None;
                }
            }
        }
        if selection.len() == 0 {
            self.close();
            return None;
        }
        let targets = Targets {
            files,
            viewing: None,
            selection,
        };
        if let Some(panel) = &mut panel
            && let Some(summary) = panel.summary(targets)
        {
            opened.summary = Some(summary);
        }

        // Looked at once, and not in every frame: all may be selected.
        let count = selection.len();
        let what = match opened.selected {
            Some((counted, what)) if counted == count => what,
            _ => {
                let chosen = selection.chosen();
                let what = What::of(chosen.filter_map(|place| files.get(place)));
                opened.selected = Some((count, what));
                what
            }
        };

        let summary = opened.summary.clone();
        let (mut open, mut change) = (opened.enter, None);
        let mut copies = opened.copy;
        let (mut reveals, mut exports) = (false, false);
        let (mut tags, mut untags) = (false, false);
        let id = Id::unique("picture menu");
        let modal = popup(ctx, id, opened.at, |ui| {
            let button = Button::new("Open").shortcut_text("Enter");
            open |= item(ui, true, button).clicked();
            ui.separator();
            change = marks(ui, panel.is_some(), summary.as_deref());
            ui.separator();
            // Also without a tagger, to get one.
            let button = Button::new("Tag automatically");
            tags = item(ui, panel.is_some(), button).clicked();
            let button = Button::new("Remove automatic tags");
            untags = item(ui, panel.is_some(), button).clicked();
            ui.separator();
            let lines = file_lines(ui, count, what);
            copies |= lines.copy;
            reveals = lines.reveal;
            let button = Button::new("Export tags to text files…");
            exports = item(ui, export, button)
                .on_hover_text(EXPORT_HOVER)
                .clicked();
        });

        if let Some(change) = change
            && let Some(panel) = &mut panel
        {
            panel.apply(change, targets);
        }
        let place = opened.place;
        if open {
            self.close();
            return Some(Chosen::Open(place));
        }
        if copies {
            self.close();
            return Some(Chosen::Copy);
        }
        if reveals {
            self.close();
            return Some(Chosen::Reveal(place));
        }
        if exports {
            self.close();
            return Some(Chosen::Export);
        }
        if tags {
            self.close();
            return Some(Chosen::Tag);
        }
        if untags {
            self.close();
            return Some(Chosen::Untag);
        }
        match outside(ctx, &modal.backdrop_response) {
            Some(Outside::RightClick(at)) => {
                // On another picture, the menu moves there. Not through the
                // window for managing tags.
                let covered = panel.is_some_and(|panel| panel.managing());
                match (!covered)
                    .then(|| grid.right_click(at, selection))
                    .flatten()
                {
                    Some(place) => self.open(ctx, at, place, files),
                    None => self.close(),
                }
                ctx.request_repaint();
            }
            Some(Outside::Click) => {
                self.close();
                ctx.request_repaint();
            }
            None => {}
        }
        None
    }
}

/// Draws a menu on a picture at `at`, or as near as it stays within the window.
/// It takes all clicks while it is open.
pub fn popup<R>(
    ctx: &egui::Context,
    id: Id,
    at: Pos2,
    lines: impl FnOnce(&mut Ui) -> R,
) -> egui::ModalResponse<R> {
    let area = Area::new(id)
        .kind(UiKind::Modal)
        .order(Order::Foreground)
        .sense(Sense::hover())
        .fixed_pos(at);
    let frame = egui::Frame::popup(&ctx.global_style())
        .inner_margin(5.0)
        .corner_radius(8);
    egui::Modal::new(id)
        .area(area)
        .frame(frame)
        .backdrop_color(Color32::TRANSPARENT)
        .show(ctx, |ui| {
            ui.set_width(WIDTH);
            lines(ui)
        })
}

/// What was chosen of the lines for a file.
pub struct FileLines {
    pub copy: bool,
    pub reveal: bool,
}

/// The lines to copy `count` files, and to show the clicked one in the
/// system's file manager.
pub fn file_lines(ui: &mut Ui, count: usize, what: What) -> FileLines {
    let button =
        Button::new(copy::label(count, what)).shortcut_text(ui.ctx().format_shortcut(&COPY));
    let copy = item(ui, true, button).clicked();
    let reveal = item(ui, true, Button::new(reveal::LABEL)).clicked();
    FileLines { copy, reveal }
}

/// Whether a click now is how a Mac right-clicks without a second button: with
/// Ctrl held.
pub fn control_held(ctx: &egui::Context) -> bool {
    let held = ctx.input(|input| input.modifiers);
    ctx.os().is_mac() && held.ctrl && !held.command
}

/// A click outside an open menu.
pub enum Outside {
    /// With the right button, to have the menu there instead.
    RightClick(Pos2),
    Click,
}

/// What was clicked outside a menu, from what is behind it.
pub fn outside(ctx: &egui::Context, backdrop: &Response) -> Option<Outside> {
    let control = backdrop.clicked() && control_held(ctx);
    if (backdrop.secondary_clicked() || control)
        && let Some(at) = backdrop.interact_pointer_pos()
    {
        return Some(Outside::RightClick(at));
    }
    (backdrop.clicked() || backdrop.clicked_by(PointerButton::Middle)).then_some(Outside::Click)
}

/// A line that is on or off, with a box at its right that says which.
pub fn tick(ui: &mut Ui, name: &str, on: bool) -> Response {
    let response = item(ui, true, Button::new(name));
    response.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, true, on, name));
    let rect = Rect::from_center_size(
        pos2(
            response.rect.right() - 9.0 - BOX / 2.0,
            response.rect.center().y,
        ),
        vec2(BOX, BOX),
    );
    let visuals = ui.visuals();
    if on {
        let painter = ui.painter();
        painter.rect_filled(rect, 3.0, visuals.selection.bg_fill);
        let at = |x: f32, y: f32| rect.min + vec2(x, y) * (BOX / 16.0);
        let mark = vec![at(3.5, 8.5), at(6.5, 11.5), at(12.5, 4.5)];
        painter.line(mark, Stroke::new(1.5, Color32::WHITE));
    } else {
        let edge = Stroke::new(1.0, visuals.weak_text_color());
        ui.painter()
            .rect_stroke(rect, 3.0, edge, StrokeKind::Inside);
    }
    response
}

/// One line of the menu.
fn item(ui: &mut Ui, enabled: bool, button: Button<'_>) -> egui::Response {
    ui.scope(|ui| {
        egui::containers::menu::menu_style(ui.style_mut());
        ui.spacing_mut().button_padding = vec2(9.0, 2.0);
        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
            ui.add_enabled(enabled, button.min_size(vec2(WIDTH, ROW)))
        })
        .inner
    })
    .inner
}

/// The row with a letter for each rating, and the heart. Returns what was
/// asked for.
fn marks(ui: &mut Ui, enabled: bool, summary: Option<&Summary>) -> Option<Change> {
    let mut change = None;
    let size = vec2(WIDTH, ROW);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding.x = 0.0;
        if !enabled {
            ui.disable();
        }
        for (_, rating, name, letter) in RATINGS {
            let on = summary.is_some_and(|summary| summary.rating == Some(Some(rating)));
            let button = Button::new(letter)
                .selected(on)
                .corner_radius(6)
                .min_size(vec2(LETTER, ROW));
            let response = ui.add(button);
            response.widget_info(|| WidgetInfo::selected(egui::Role::Button, enabled, on, name));
            if response.on_hover_text(name).clicked() {
                change = Some(Change::Rating(rating));
            }
        }
        ui.add(Separator::default().vertical());
        let all = summary
            .is_some_and(|summary| summary.pictures > 0 && summary.favorites == summary.pictures);
        let mut heart = RichText::new(if all { "♥" } else { "♡" }).size(18.0);
        if all {
            heart = heart.color(rose(ui.visuals().dark_mode));
        }
        let button = Button::new(heart)
            .frame_when_inactive(false)
            .corner_radius(6)
            .min_size(vec2(HEART, ROW));
        let response = ui.add(button);
        response
            .widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, enabled, all, "Favorite"));
        if response.on_hover_text("Favorite").clicked() {
            change = Some(Change::Favorite);
        }
    });
    change
}

#[cfg(test)]
mod tests;
