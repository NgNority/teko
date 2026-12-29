//! The two bars that frame the window: the controls along the top, and along the
//! bottom how many pictures there are and how large they are shown, or how large
//! the one picture on screen is.

use std::ops::RangeInclusive;
use std::time::Duration;

use eframe::egui::{self, Align, Color32, Id, Layout, Margin, Sense, TextStyle, Ui, Vec2, vec2};

use crate::icons::{Icon, IconButton};
use crate::number::grouped;

/// The height of the controls in the top bar.
const CONTROL: f32 = 28.0;
/// In a window narrower than this the controls stand closer.
const NARROW: f32 = 590.0;
/// The length of the thumbnail size slider.
const SLIDER: f32 = 120.0;
/// The size of each of a job's buttons.
const JOB_BUTTON: Vec2 = vec2(64.0, 20.0);
/// What pointing at "Stop" says.
const STOP: &str = "Stop tagging. Tags already added are kept.";
/// How many seconds "Stop" cannot be pressed for after it appears.
const STOP_WAITS: f64 = 1.0;

/// What the top bar has at its ends.
pub struct Top<'a> {
    /// Whether the sidebar is to be shown, or `None` where there is none.
    pub sidebar: Option<&'a mut bool>,
    /// The same for the tags panel.
    pub tags: Option<&'a mut bool>,
    /// One picture is shown large, and the panel has its tags.
    pub viewing: bool,
    pub settings_open: bool,
    pub may_open_settings: bool,
}

/// What was clicked at the ends of the top bar.
#[derive(Default)]
pub struct Clicked {
    /// A panel was shown or hidden.
    pub panel: bool,
    pub settings: bool,
}

/// Draws the top bar, with `middle` between the buttons at its ends.
pub fn top(ui: &mut Ui, top: Top, middle: impl FnOnce(&mut Ui)) -> Clicked {
    let mut clicked = Clicked::default();
    let frame = egui::Frame::side_top_panel(ui.style()).inner_margin(Margin::symmetric(8, 6));
    egui::Panel::top("bar").frame(frame).show(ui, |ui| {
        let gap = if ui.available_width() < NARROW {
            6.0
        } else {
            8.0
        };
        ui.spacing_mut().item_spacing.x = gap;
        ui.spacing_mut().interact_size.y = CONTROL;
        let size = vec2(ui.available_width(), CONTROL);
        // The far end first, so that a narrow window does not push it out.
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            if let Some(shown) = top.tags {
                let name = if top.viewing {
                    "Show or hide the tags of this picture"
                } else {
                    "Show or hide the tags of the selected pictures"
                };
                clicked.panel |= panel_button(ui, Icon::TagsPanel, name, shown);
            }
            ui.add_enabled_ui(top.may_open_settings, |ui| {
                let gear = IconButton {
                    icon: Icon::Settings,
                    name: "Settings",
                    size: vec2(32.0, CONTROL),
                    icon_size: 17.0,
                    selected: top.settings_open,
                    frame: true,
                };
                clicked.settings = gear.show(ui).clicked();
            });
            ui.separator();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                // What does not fit is cut off, not drawn over the buttons.
                ui.shrink_clip_rect(ui.max_rect().expand(2.0));
                if let Some(shown) = top.sidebar {
                    let name = "Show or hide the sidebar";
                    clicked.panel |= panel_button(ui, Icon::Sidebar, name, shown);
                }
                middle(ui);
            });
        });
    });
    clicked
}

/// A button that shows or hides a panel. Returns whether it was clicked.
fn panel_button(ui: &mut Ui, icon: Icon, name: &'static str, shown: &mut bool) -> bool {
    let button = IconButton {
        icon,
        name,
        size: vec2(32.0, CONTROL),
        icon_size: 16.0,
        selected: *shown,
        frame: true,
    };
    let clicked = button.show(ui).clicked();
    *shown ^= clicked;
    clicked
}

/// The thumbnail size, to be changed with the slider.
pub struct Size<'a> {
    pub cell: &'a mut f32,
    pub sizes: RangeInclusive<f32>,
    /// The benchmark keeps the size it started with.
    pub locked: bool,
}

/// What the bottom bar has at its right end.
pub enum End<'a> {
    /// Beside the grid, the thumbnail size.
    Grid(Size<'a>),
    /// Of the picture shown large, its size in pixels and the zoom.
    Picture { pixels: String, zoom: String },
}

/// A long job beside the status, such as "tagging 120 of 3,112", with its
/// buttons.
pub struct Job<'a> {
    pub text: &'a str,
    /// It waits to go on: its button says "Resume", and not "Pause", and
    /// "Stop" stands beside it.
    pub resume: bool,
}

/// Which of a job's buttons was clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    PauseOrResume,
    Stop,
}

/// Draws the bottom bar: `status` at the left with the job after it, `end` at
/// the right, and the speed and memory numbers between them when they are on.
/// Returns which of the job's buttons was clicked.
pub fn bottom(
    ui: &mut Ui,
    status: &str,
    job: Option<Job>,
    readout: Option<&str>,
    end: Option<End>,
) -> Option<Pressed> {
    let mut clicked = None;
    egui::Panel::bottom("status").show(ui, |ui| {
        ui.horizontal(|ui| {
            // The right end first, so that long words do not push it out.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match end {
                    Some(End::Grid(size)) => {
                        ui.spacing_mut().slider_width = SLIDER;
                        picture(ui, Icon::LargeCell, 15.0);
                        let slider = egui::Slider::new(size.cell, size.sizes).show_value(false);
                        ui.add_enabled(!size.locked, slider)
                            .on_hover_text("Thumbnail size");
                        picture(ui, Icon::SmallCells, 13.0);
                    }
                    Some(End::Picture { pixels, zoom }) => {
                        ui.label(pixels).on_hover_text("Size in pixels");
                        ui.add_space(8.0);
                        ui.label(zoom).on_hover_text("Zoom");
                    }
                    None => {}
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.shrink_clip_rect(ui.max_rect().expand(2.0));
                    match job {
                        Some(job) => clicked = with_job(ui, status, job),
                        None => {
                            ui.add(egui::Label::new(status).truncate());
                        }
                    }
                    if let Some(readout) = readout {
                        ui.add_space(8.0);
                        let readout = egui::RichText::new(readout).monospace();
                        ui.add(egui::Label::new(readout).truncate());
                    }
                });
            });
        });
    });
    clicked
}

/// The status and then the job. In a narrow window the words are cut short,
/// so that the buttons stay.
fn with_job(ui: &mut Ui, status: &str, job: Job) -> Option<Pressed> {
    let font = TextStyle::Button.resolve(ui.style());
    let width = |ui: &Ui, text: &str| {
        let galley =
            ui.painter()
                .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER);
        galley.size().x.ceil()
    };
    let gap = ui.spacing().item_spacing.x;
    let buttons = if job.resume { 2.0 } else { 1.0 };
    let taken = buttons * (JOB_BUTTON.x + gap);
    // The status keeps what it needs, up to half of what the buttons leave.
    let room = (ui.available_width() - taken - 2.0 * gap).max(0.0);
    let for_job = width(ui, job.text).min((room - width(ui, status)).max(room / 2.0));
    let for_status = width(ui, status).min(room - for_job);
    truncated(ui, status, for_status);
    ui.add_space(gap);
    truncated(ui, job.text, for_job);
    let button = |word| egui::Button::new(word).small().min_size(JOB_BUTTON);
    let word = if job.resume { "Resume" } else { "Pause" };
    let mut pressed = ui
        .add(button(word))
        .clicked()
        .then_some(Pressed::PauseOrResume);
    if job.resume && stop_button(ui, "stop in the bar", button("Stop")) {
        pressed = Some(Pressed::Stop);
    }
    pressed
}

/// The "Stop" that stands beside a "Resume", here and in the settings. Returns
/// whether it was clicked.
///
/// It cannot be pressed at once: it may appear where "Pause" was just clicked,
/// and a second click there must not end the run. `place` tells the one in the
/// bar from the one in the settings.
pub fn stop_button(ui: &mut Ui, place: &'static str, button: egui::Button) -> bool {
    let now = ui.input(|input| input.time);
    let frame = ui.ctx().cumulative_frame_nr();
    let since = ui.data_mut(|data| {
        let (since, last) = data.get_temp_mut_or(Id::unique(place), (now, frame));
        // Not there in the frame before: it has come back.
        if frame > *last + 1 {
            *since = now;
        }
        *last = frame;
        *since
    });
    let wait = since + STOP_WAITS - now;
    if wait > 0.0 {
        let wait = Duration::from_secs_f64(wait);
        ui.ctx().request_repaint_after(wait);
    }
    ui.add_enabled(wait <= 0.0, button)
        .on_hover_text(STOP)
        .on_disabled_hover_text(STOP)
        .clicked()
}

/// Words cut short at `width`.
fn truncated(ui: &mut Ui, text: &str, width: f32) {
    let height = ui.spacing().interact_size.y;
    ui.allocate_ui(vec2(width, height), |ui| {
        ui.add(egui::Label::new(text).truncate());
    });
}

/// An icon that is only there to be looked at.
fn picture(ui: &mut Ui, icon: Icon, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    icon.paint(ui.painter(), rect, size, ui.visuals().text_color());
}

/// How many pictures the library has, how many are selected and what is still
/// being done with them.
pub fn status(pictures: usize, selected: usize, progress: Option<String>) -> String {
    let mut status = match pictures {
        1 => "1 picture".to_owned(),
        count => format!("{} pictures", grouped(count)),
    };
    if selected > 0 {
        status += &format!(", {} selected", grouped(selected));
    }
    if let Some(progress) = progress {
        status += &format!(", {progress}");
    }
    status
}

#[cfg(test)]
mod tests;
