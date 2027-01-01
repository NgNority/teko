//! The window with the app's settings, over the dimmed grid. Each change is in
//! use at once. The library's folders, importing and exporting, and the
//! automatic taggers are here too.

use eframe::egui::{
    self, Align, Key, Layout, Modifiers, Rect, RichText, Slider, Ui, UiBuilder, pos2, vec2,
};

use crate::dialog::{self, Dialog, heading};
use crate::preview::FPS;
use crate::settings::{MOVING, Settings};

mod library;
mod tagging;

pub use library::{Asked, LibraryView};
pub use tagging::TaggingView;

/// The size of the window, where the app's window has room for it.
const SIZE: egui::Vec2 = vec2(760.0, 500.0);
/// The width of the list of sections, and in a narrow window.
const SECTIONS: f32 = 170.0;
const NARROW_SECTIONS: f32 = 146.0;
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
    Library,
    General,
    Viewport,
    ImportExport,
    AutomaticTagging,
    DownloadedModels,
    Shortcuts,
}

const SECTION_NAMES: [(Section, &str); 7] = [
    (Section::Library, "Library"),
    (Section::General, "General"),
    (Section::Viewport, "Viewport"),
    (Section::ImportExport, "Import and export"),
    (Section::AutomaticTagging, "Automatic tagging"),
    (Section::DownloadedModels, "Downloaded models"),
    (Section::Shortcuts, "Shortcuts"),
];

/// What came of a frame of the window.
#[derive(Default)]
pub struct Shown {
    /// The settings are to be put to use and kept.
    pub changed: bool,
    pub asked: Option<Asked>,
}

#[derive(Default)]
pub struct SettingsWindow {
    open: bool,
    /// The one last looked at.
    section: Section,
    /// Where the threshold slider is while it is dragged.
    threshold: Option<u8>,
}

impl SettingsWindow {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, ctx: &egui::Context) {
        self.open = true;
        dialog::take_over(ctx);
    }

    /// Opens the window on its Automatic tagging section.
    pub fn open_tagging(&mut self, ctx: &egui::Context) {
        self.section = Section::AutomaticTagging;
        self.open(ctx);
    }

    /// Opens the window at Cmd or Ctrl+`,` if `may_open`, and draws it while it
    /// is open. No key or typed text is left for anything behind it, so call
    /// this before anything else reads them. What is asked for of the library
    /// is for the caller to do.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        settings: &mut Settings,
        library: &LibraryView<'_>,
        tagging: &TaggingView<'_>,
        may_open: bool,
    ) -> Shown {
        let asked =
            may_open && ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Comma));
        if asked && !self.open {
            self.open(ctx);
        }
        if !self.open {
            return Shown::default();
        }

        let mut shown = Shown::default();
        let window = Dialog {
            id: "settings",
            title: "Settings",
            close: "Close settings (Esc)",
            size: SIZE,
        };
        let mut close = window.show(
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
                                    shown = self.contents(ui, settings, library, tagging);
                                });
                        });
                });
            },
        );
        // How these go is said over the grid, so the window gets out of the
        // way.
        close |= matches!(
            shown.asked,
            Some(Asked::ImportTextFiles | Asked::ExportTextFiles)
        );
        if close {
            self.open = false;
            ctx.request_repaint();
        }
        dialog::swallow_keys(ctx);
        // Also on closing, in case a slider was still held.
        shown.changed |= close;
        shown
    }

    /// The list of sections at the left.
    fn sections(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 2.0;
        // Lower in a small window, so that all of them are in it.
        let each = ui.available_height() / SECTION_NAMES.len() as f32 - 2.0;
        ui.spacing_mut().interact_size.y = each.clamp(20.0, 32.0);
        ui.spacing_mut().button_padding.x = 10.0;
        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
            for (section, name) in SECTION_NAMES {
                if ui.selectable_label(self.section == section, name).clicked() {
                    self.section = section;
                }
            }
        });
    }

    /// What the chosen section shows.
    fn contents(
        &mut self,
        ui: &mut Ui,
        settings: &mut Settings,
        library: &LibraryView<'_>,
        tagging: &TaggingView<'_>,
    ) -> Shown {
        let name = SECTION_NAMES
            .iter()
            .find(|(section, _)| *section == self.section)
            .map_or("", |(_, name)| name);
        heading(ui, name);
        ui.add_space(6.0);
        let mut shown = Shown::default();
        match self.section {
            Section::Library => shown.asked = library::folders(ui, library),
            Section::General => shown.changed = general(ui, settings),
            Section::Viewport => shown.changed = viewport(ui, settings),
            Section::ImportExport => shown.asked = library::import_export(ui, library),
            Section::AutomaticTagging => {
                let outcome =
                    tagging::automatic(ui, settings, tagging, library, &mut self.threshold);
                (shown.changed, shown.asked) = (outcome.changed, outcome.asked);
            }
            Section::DownloadedModels => shown.asked = tagging::downloaded(ui, settings, tagging),
            Section::Shortcuts => shortcuts(ui),
        }
        shown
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
    ui.separator();
    changed |= row(
        ui,
        "Loop videos",
        "An opened video goes round and round. Off, it plays once and stops.",
        SWITCH,
        |ui| switch(ui, &mut settings.loop_videos),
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
fn row<R>(
    ui: &mut Ui,
    name: &str,
    explanation: &str,
    control_width: f32,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.add_space(8.0);
    let name_and_explanation = |ui: &mut Ui| words(ui, name, explanation);
    let inner = beside(ui, control_width, WORDS, name_and_explanation, control);
    ui.add_space(8.0);
    inner
}

/// A name, with what it does under it.
fn words(ui: &mut Ui, name: &str, explanation: &str) {
    ui.spacing_mut().item_spacing.y = 3.0;
    let strong = ui.visuals().strong_text_color();
    ui.label(RichText::new(name).color(strong));
    ui.add(egui::Label::new(RichText::new(explanation).size(12.0)).wrap());
}

/// `words` with `control` at their right, or under them where that would leave
/// them less than `least`.
fn beside<R>(
    ui: &mut Ui,
    control_width: f32,
    least: f32,
    words: impl FnOnce(&mut Ui),
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    let width = ui.available_width() - control_width - 16.0;
    if width >= least {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.vertical(|ui| {
                ui.set_width(width);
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
    }
}

/// The app's keys, in groups.
fn keys(command: &str) -> [(&'static str, Vec<(&'static str, String)>); 4] {
    let with = |key: &str| format!("{command} {key}");
    // Windows and Linux browsers go back with Alt and an arrow.
    let sideways = if command == "Cmd" { "Cmd" } else { "Alt" };
    let browse = |bracket: &str, arrow: &str| format!("{}  or  {sideways} {arrow}", with(bracket));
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
                ("Copy pictures", with("C")),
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
                ("Search", plain("/")),
                ("Previous, next", plain("Left, Right")),
                ("Fit to the window", plain("F  or  0")),
                ("Actual size", plain("1")),
                ("Zoom in, out", plain("+  −")),
                ("Play, pause a video", plain("Space")),
                ("Silence videos", plain("M")),
                ("Back to the grid", plain("Esc")),
            ],
        ),
        (
            "Searches and pictures visited",
            vec![
                ("Back", browse("[", "Left")),
                ("Forward", browse("]", "Right")),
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
