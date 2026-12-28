use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};

use super::*;

/// The smallest the window can be, as set in `main.rs`.
const SMALLEST: f32 = 480.0;

/// Both panels in a window, drawn as the app draws them, with words that are
/// cut off rather than making a panel wider.
struct Window {
    ctx: egui::Context,
    panels: Panels,
    width: f32,
    open: [bool; 2],
    time: f64,
    /// How wide the sidebar, the grid and the tags panel came out.
    widths: [f32; 3],
}

impl Window {
    fn new(width: f32) -> Self {
        let mut window = Self {
            ctx: egui::Context::default(),
            panels: Panels::default(),
            width,
            open: [true; 2],
            time: 0.0,
            widths: [0.0; 3],
        };
        window.settle();
        window
    }

    fn run(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 320.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let (panels, open, widths) = (&mut self.panels, self.open, &mut self.widths);
        let mut output = self.ctx.run_ui(input, |ui| {
            panels.lay_out(ui.available_width(), open);
            *widths = [0.0; 3];
            for (place, side) in [(0, Side::Sidebar), (2, Side::Tags)] {
                if open[place / 2] {
                    let before = ui.available_width();
                    panels.show(ui, side, None, |ui| {
                        ui.add(egui::Label::new("words ".repeat(40)).truncate());
                        ui.take_available_space();
                    });
                    widths[place] = before - ui.available_width();
                }
            }
            widths[1] = ui.available_width();
        });
        // There is no GPU to give the font texture to.
        output.textures_delta.clear();
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn resize(&mut self, width: f32) {
        self.width = width;
        self.settle();
    }

    /// Drags from `from` to `to`, both measured from the left of the window.
    fn drag(&mut self, from: f32, to: f32) {
        let at = |x| pos2(x, 160.0);
        let button = |x, pressed| Event::PointerButton {
            pos: at(x),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.run(vec![Event::PointerMoved(at(from))]);
        self.run(vec![button(from, true)]);
        for x in [f32::midpoint(from, to), to] {
            self.run(vec![Event::PointerMoved(at(x))]);
        }
        self.run(vec![button(to, false)]);
        self.settle();
    }
}

/// Widths come out in whole points or so.
#[track_caller]
fn near(width: f32, expected: f32) {
    assert!((width - expected).abs() <= 3.0, "{width}, not {expected}");
}

#[test]
fn in_a_wide_window_the_panels_are_as_wide_as_they_start() {
    let window = Window::new(1280.0);
    near(window.widths[0], 220.0);
    near(window.widths[2], 260.0);
}

#[test]
fn the_grid_keeps_a_thumbnail_of_room() {
    let window = Window::new(600.0);
    near(window.widths[1], GRID);
    let [sidebar, _, tags] = window.widths;
    assert!(sidebar > 170.0 && sidebar < 220.0, "{sidebar}");
    assert!(tags > 200.0 && tags < 260.0, "{tags}");
}

#[test]
fn in_the_smallest_window_both_panels_leave_some_grid() {
    let window = Window::new(SMALLEST);
    near(window.widths[0], 170.0);
    near(window.widths[2], 200.0);
    assert!(window.widths[1] >= 100.0, "{:?}", window.widths);
}

#[test]
fn one_panel_alone_keeps_its_width() {
    let mut window = Window::new(SMALLEST);
    window.open = [true, false];
    window.settle();
    near(window.widths[0], 220.0);
    window.open = [false, true];
    window.settle();
    near(window.widths[2], 260.0);
}

#[test]
fn a_wider_window_gives_the_width_back() {
    let mut window = Window::new(1280.0);
    window.resize(SMALLEST);
    window.resize(1280.0);
    near(window.widths[0], 220.0);
    near(window.widths[2], 260.0);
}

#[test]
fn a_dragged_width_is_kept_through_a_narrow_window() {
    let mut window = Window::new(1280.0);
    window.drag(window.widths[0], 300.0);
    near(window.widths[0], 300.0);
    near(window.widths[2], 260.0);
    window.drag(1280.0 - window.widths[2], 880.0);
    near(window.widths[2], 400.0);
    window.resize(SMALLEST);
    near(window.widths[0], 170.0);
    near(window.widths[2], 200.0);
    window.resize(1280.0);
    near(window.widths[0], 300.0);
    near(window.widths[2], 400.0);
}

#[test]
fn a_panel_cannot_be_dragged_over_the_grid() {
    let mut window = Window::new(800.0);
    window.drag(window.widths[0], 700.0);
    near(window.widths[1], GRID);
    near(window.widths[2], 260.0);
}

#[test]
fn a_panel_in_a_narrow_window_can_still_be_made_narrower() {
    let mut window = Window::new(600.0);
    let tags = window.widths[2];
    window.drag(window.widths[0], 100.0);
    near(window.widths[0], 170.0);
    // The other stays where it was, and the grid gets the difference.
    near(window.widths[2], tags);
    assert!(window.widths[1] > GRID, "{:?}", window.widths);
}

#[test]
fn dragging_one_panel_in_a_narrow_window_does_not_cost_the_other_its_width() {
    let mut window = Window::new(600.0);
    window.drag(window.widths[0], 100.0);
    window.resize(1280.0);
    near(window.widths[0], 170.0);
    near(window.widths[2], 260.0);
}
