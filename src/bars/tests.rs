use eframe::egui::accesskit::Role;
use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Rect};

use super::*;
use crate::grid::CELL_SIZES;
use crate::search_bar::SearchBar;
use crate::testing::TempDir;

/// The smallest the window can be, as set in `main.rs`.
const SMALLEST: Vec2 = vec2(480.0, 320.0);

/// Both bars with all they can hold, in a window of `window` points. Returns
/// where everything that can be clicked is.
fn controls(window: Vec2, label: &str) -> Vec<(String, Rect)> {
    let dir = TempDir::new(label);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut search = SearchBar::new(dir.path().join("library.db"), None, &ctx);
    search.put(
        &ctx,
        "a_long_search -with several words order:name".to_owned(),
    );
    let (mut sidebar, mut tags, mut cell) = (true, true, 128.0);
    let mut nodes = Vec::new();
    // Sizes settle over the first frames.
    for _ in 0..4 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, window)),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let ends = Top {
                sidebar: Some(&mut sidebar),
                tags: Some(&mut tags),
                viewing: false,
                settings_open: false,
                may_open_settings: true,
            };
            top(ui, ends, |ui| search.show(ui, Some((100_000, true))));
            let status = status(100_000, 12_345, Some("adding 120 of 3,000".to_owned()));
            let size = Size {
                cell: &mut cell,
                sizes: CELL_SIZES,
                locked: false,
            };
            let readout = "60 fps    frame 16.7 ms, worst 20.1    memory 187 MB";
            let job = Job {
                text: "tagging paused, 1,120 of 100,000",
                resume: true,
            };
            bottom(ui, &status, Some(job), Some(readout), Some(End::Grid(size)));
        });
        // There is no GPU to give the font texture to.
        output.textures_delta.clear();
        if let Some(update) = output.platform_output.accesskit_update {
            nodes = update.nodes;
        }
    }
    nodes
        .iter()
        .filter(|(_, node)| {
            matches!(
                node.role(),
                Role::Button | Role::ComboBox | Role::Slider | Role::TextInput
            )
        })
        .map(|(_, node)| {
            let bounds = node.bounds().expect("a control without a place");
            let rect = Rect::from_min_max(
                Pos2::new(bounds.x0 as f32, bounds.y0 as f32),
                Pos2::new(bounds.x1 as f32, bounds.y1 as f32),
            );
            (node.label().unwrap_or_default().to_owned(), rect)
        })
        .collect()
}

#[test]
fn every_control_can_be_reached_in_the_smallest_window() {
    let controls = controls(SMALLEST, "bars-smallest");
    // The sidebar, the box, its clear button, saved searches, the picker, its
    // direction, settings, tags, the job's two buttons and the slider.
    assert_eq!(controls.len(), 11, "{controls:?}");
    let size = |name| {
        let found = controls.iter().find(|(each, _)| each == name);
        found.unwrap_or_else(|| panic!("no {name}")).1.size()
    };
    assert_eq!((size("Resume"), size("Stop")), (JOB_BUTTON, JOB_BUTTON));
    let window = Rect::from_min_size(Pos2::ZERO, SMALLEST);
    for (place, (name, rect)) in controls.iter().enumerate() {
        assert!(window.contains_rect(*rect), "{name:?} at {rect}");
        assert!(rect.width() >= 16.0, "{name:?} is only {rect}");
        for (other, its) in &controls[place + 1..] {
            assert!(
                !rect.shrink(0.5).intersects(*its),
                "{name:?} at {rect} is over {other:?} at {its}"
            );
        }
    }
    // There is room to type.
    let widest = controls.iter().map(|(_, rect)| rect.width());
    assert!(widest.fold(0.0, f32::max) >= 120.0, "{controls:?}");
}

#[test]
fn the_bars_say_what_there_is() {
    assert_eq!(status(0, 0, None), "0 pictures");
    assert_eq!(status(1, 1, None), "1 picture, 1 selected");
    assert_eq!(
        status(3000, 1200, Some("adding 120 of 3,000".to_owned())),
        "3,000 pictures, 1,200 selected, adding 120 of 3,000"
    );
}

/// The bottom bar of a paused run, one frame at a time.
struct Paused {
    ctx: egui::Context,
    cell: f32,
    time: f64,
    /// Where "Stop" was last.
    stop: Pos2,
}

impl Paused {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        Self {
            ctx,
            cell: 128.0,
            time: 0.0,
            stop: Pos2::ZERO,
        }
    }

    /// One frame, `later` seconds after the last, waiting to go on or not.
    fn frame(&mut self, later: f64, resume: bool, events: Vec<Event>) -> Option<Pressed> {
        self.time += later;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut pressed = None;
        let mut output = self.ctx.run_ui(input, |ui| {
            let job = Job {
                text: "tagging paused, 120 of 3,112",
                resume,
            };
            let size = Size {
                cell: &mut self.cell,
                sizes: CELL_SIZES,
                locked: false,
            };
            pressed = bottom(ui, "3,112 pictures", Some(job), None, Some(End::Grid(size)));
        });
        output.textures_delta.clear();
        let nodes = output.platform_output.accesskit_update.map(|new| new.nodes);
        let stop = nodes
            .iter()
            .flatten()
            .find(|(_, node)| node.label() == Some("Stop"));
        if let Some(bounds) = stop.and_then(|(_, node)| node.bounds()) {
            let (x, y) = (bounds.x0 + bounds.x1, bounds.y0 + bounds.y1);
            self.stop = Pos2::new(x as f32 / 2.0, y as f32 / 2.0);
        }
        pressed
    }

    /// Whether a click where "Stop" is, begun `later` seconds on, is taken
    /// for it.
    fn click_stop(&mut self, later: f64) -> bool {
        let at = self.stop;
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let frames = [
            (later, Event::PointerMoved(at)),
            (0.05, button(true)),
            (0.05, button(false)),
        ];
        let mut pressed = None;
        for (later, event) in frames {
            pressed = pressed.or(self.frame(later, true, vec![event]));
        }
        pressed.or(self.frame(0.05, true, Vec::new())) == Some(Pressed::Stop)
    }
}

#[test]
fn stop_waits_a_moment_before_it_can_be_pressed() {
    let mut bar = Paused::new();
    for _ in 0..3 {
        bar.frame(0.05, true, Vec::new());
    }
    // The second of two clicks on "Pause" may land here.
    assert!(!bar.click_stop(0.3), "as soon as it appeared");
    assert!(bar.click_stop(1.0), "a second on");
    // It waits again each time it comes back.
    for _ in 0..3 {
        bar.frame(1.0, false, Vec::new());
    }
    bar.frame(1.0, true, Vec::new());
    assert!(!bar.click_stop(0.3), "as soon as it came back");
    assert!(bar.click_stop(1.0));
}
