//! The window with the app's settings, over the dimmed grid. Each change is in
//! use at once.

use eframe::egui::{
    self, Align, Key, Layout, Modifiers, Rect, RichText, Slider, Ui, UiBuilder, pos2, vec2,
};

use crate::dialog::{self, Dialog, heading};
use crate::preview::FPS;
use crate::settings::{MOVING, Settings};

/// The size of the window, where the app's window has room for it.
const SIZE: egui::Vec2 = vec2(760.0, 500.0);
/// The width of the list of sections, and in a narrow window.
const SECTIONS: f32 = 170.0;
const NARROW_SECTIONS: f32 = 130.0;
/// The space around what a section shows.
const MARGIN: egui::Vec2 = vec2(22.0, 16.0);
/// The width of a slider and the number beside it, and of a switch.
const SLIDER: f32 = 214.0;
const SWITCH: f32 = 60.0;
/// With less than this beside its control, a setting's words go above it.
const WORDS: f32 = 200.0;
/// The width that the list of keys takes two columns in.
const TWO_COLUMNS: f32 = 440.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Section {
    #[default]
    General,
    Viewport,
    Shortcuts,
}

const SECTION_NAMES: [(Section, &str); 3] = [
    (Section::General, "General"),
    (Section::Viewport, "Viewport"),
    (Section::Shortcuts, "Shortcuts"),
];

#[derive(Default)]
pub struct SettingsWindow {
    open: bool,
    /// The one last looked at.
    section: Section,
}

impl SettingsWindow {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, ctx: &egui::Context) {
        self.open = true;
        dialog::take_over(ctx);
    }

    /// Opens the window at Cmd or Ctrl+`,` if `may_open`, and draws it while it
    /// is open. No key or typed text is left for anything behind it, so call
    /// this before anything else reads them. Returns whether to put `settings`
    /// to use and keep them.
    pub fn show(&mut self, ctx: &egui::Context, settings: &mut Settings, may_open: bool) -> bool {
        let asked =
            may_open && ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Comma));
        if asked && !self.open {
            self.open(ctx);
        }
        if !self.open {
            return false;
        }

        let mut changed = false;
        let window = Dialog {
            id: "settings",
            title: "Settings",
            close: "Close settings (Esc)",
            size: SIZE,
        };
        let close = window.show(
            ctx,
            |_| {},
            |ui, body| {
                let width = if body.width() < 600.0 {
                    NARROW_SECTIONS
                } else {
                    SECTIONS
                };
                let line = ui.visuals().widgets.noninteractive.bg_stroke;
                let divide = body.left() + width;
                ui.painter().vline(divide, body.y_range(), line);

                let left = Rect::from_min_max(body.min, pos2(divide, body.bottom()));
                ui.scope_builder(UiBuilder::new().max_rect(left.shrink(10.0)), |ui| {
                    self.sections(ui);
                });
                let right = Rect::from_min_max(pos2(divide + 1.0, body.top() + 1.0), body.max);
                ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(self.section as u8)
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            egui::Frame::new()
                                .inner_margin(egui::Margin::symmetric(
                                    MARGIN.x as i8,
                                    MARGIN.y as i8,
                                ))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    changed = self.contents(ui, settings);
                                });
                        });
                });
            },
        );
        if close {
            self.open = false;
            ctx.request_repaint();
        }
        dialog::swallow_keys(ctx);
        // Also on closing, in case a slider was still held.
        changed || close
    }

    /// The list of sections at the left.
    fn sections(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.spacing_mut().interact_size.y = 32.0;
        ui.spacing_mut().button_padding.x = 10.0;
        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
            for (section, name) in SECTION_NAMES {
                if ui.selectable_label(self.section == section, name).clicked() {
                    self.section = section;
                }
            }
        });
    }

    /// What the chosen section shows. Returns whether a setting is ready to be
    /// put to use.
    fn contents(&self, ui: &mut Ui, settings: &mut Settings) -> bool {
        let name = SECTION_NAMES
            .iter()
            .find(|(section, _)| *section == self.section)
            .map_or("", |(_, name)| name);
        heading(ui, name);
        ui.add_space(6.0);
        match self.section {
            Section::General => general(ui, settings),
            Section::Viewport => viewport(ui, settings),
            Section::Shortcuts => {
                shortcuts(ui);
                false
            }
        }
    }
}

fn general(ui: &mut Ui, settings: &mut Settings) -> bool {
    let mut changed = row(
        ui,
        "Show recent searches",
        "Lists your latest searches at the top of the sidebar.",
        SWITCH,
        |ui| switch(ui, &mut settings.recent_searches),
    );
    ui.separator();
    changed |= row(
        ui,
        "Show speed and memory",
        "Puts frame times and memory use in the bottom bar.",
        SWITCH,
        |ui| switch(ui, &mut settings.speed_and_memory),
    );
    changed
}

/// A box that says whether it is on. Returns whether it was clicked.
fn switch(ui: &mut Ui, on: &mut bool) -> bool {
    let word = if *on { "On" } else { "Off" };
    ui.checkbox(on, word).changed()
}

fn viewport(ui: &mut Ui, settings: &mut Settings) -> bool {
    let mut changed = row(
        ui,
        "GIF preview frame rate",
        "The most frames a second each GIF shows in the grid.",
        SLIDER,
        |ui| {
            let slider = Slider::new(&mut settings.preview_fps, FPS).suffix(" fps");
            // Once chosen, not at every step of a drag, because each new value
            // makes the previews again.
            chosen(&slide(ui, slider))
        },
    );
    ui.separator();
    changed |= row(
        ui,
        "GIFs moving at once",
        "The rest move when the pointer is over them.",
        SLIDER,
        |ui| {
            let slider = Slider::new(&mut settings.moving_gifs, MOVING);
            // In use while it is dragged, and kept when it is let go.
            chosen(&slide(ui, slider))
        },
    );
    changed
}

/// A slider with its number, which can also be typed.
fn slide(ui: &mut Ui, slider: Slider<'_>) -> egui::Response {
    ui.spacing_mut().slider_width = 150.0;
    ui.add(
        slider
            .trailing_fill(true)
            // Not while typing, or "30" would pass through 3.
            .update_while_editing(false),
    )
}

/// Whether a slider or its number has come to rest on a new value.
fn chosen(response: &egui::Response) -> bool {
    response.drag_stopped() || (response.changed() && !response.dragged())
}

/// A setting: its name and what it does, with its control beside them.
fn row(
    ui: &mut Ui,
    name: &str,
    explanation: &str,
    control_width: f32,
    control: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    let words = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let strong = ui.visuals().strong_text_color();
        ui.label(RichText::new(name).color(strong));
        ui.add(egui::Label::new(RichText::new(explanation).size(12.0)).wrap());
    };
    ui.add_space(8.0);
    let beside = ui.available_width() - control_width - 16.0;
    let changed = if beside >= WORDS {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.vertical(|ui| {
                ui.set_width(beside);
                words(ui);
            });
            ui.spacing_mut().item_spacing.x = 8.0;
            control(ui)
        })
        .inner
    } else {
        ui.vertical(words);
        ui.add_space(4.0);
        ui.horizontal(control).inner
    };
    ui.add_space(8.0);
    changed
}

/// The app's keys, in groups.
fn keys(command: &str) -> [(&'static str, Vec<(&'static str, String)>); 3] {
    let with = |key: &str| format!("{command} {key}");
    let plain = str::to_owned;
    [
        (
            "Grid",
            vec![
                ("Search", format!("/  or  {}", with("F"))),
                ("Move", plain("Arrows")),
                ("Extend selection", plain("Shift Arrows")),
                ("Select all", with("A")),
                ("Select nothing", plain("Esc")),
                ("Open picture", plain("Enter")),
                ("Settings", with(",")),
            ],
        ),
        (
            "Tagging",
            vec![
                ("Type tags", plain("T")),
                ("Rate", plain("G  S  Q  E")),
                ("Stars", with("1–5")),
                ("Favorite", plain("H")),
                ("Next untagged", plain("N")),
                ("Add tags and go on", with("Enter")),
                ("Undo", with("Z")),
                ("Redo", format!("{}  or  {}", with("Shift Z"), with("Y"))),
            ],
        ),
        (
            "One picture",
            vec![
                ("Previous, next", plain("Left, Right")),
                ("Fit to the window", plain("F  or  0")),
                ("Actual size", plain("1")),
                ("Zoom in, out", plain("+  −")),
                ("Back to the grid", plain("Esc")),
            ],
        ),
    ]
}

fn shortcuts(ui: &mut Ui) {
    let command = if ui.ctx().os().is_mac() {
        "Cmd"
    } else {
        "Ctrl"
    };
    for (group, keys) in keys(command) {
        ui.add_space(8.0);
        ui.label(RichText::new(group).size(12.0));
        ui.add_space(2.0);
        let columns = if ui.available_width() >= TWO_COLUMNS {
            2
        } else {
            1
        };
        let rows = keys.len().div_ceil(columns);
        ui.spacing_mut().item_spacing.x = 28.0;
        ui.columns(columns, |columns| {
            for (ui, keys) in columns.iter_mut().zip(keys.chunks(rows)) {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (does, key) in keys {
                    ui.horizontal(|ui| {
                        ui.label(*does);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let strong = ui.visuals().strong_text_color();
                            ui.label(RichText::new(key).monospace().color(strong));
                        });
                    });
                    ui.add(egui::Separator::default().spacing(2.0));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests;
