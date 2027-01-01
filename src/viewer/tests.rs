use eframe::egui::accesskit::{self, Role};
use eframe::egui::{Modifiers, MouseWheelUnit, TouchPhase};

use super::*;
use crate::bars::{self, Top};
use crate::library::Category;
use crate::reveal;
use crate::search::Word;
use crate::testing::TempDir;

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

const SCREEN: Vec2 = vec2(800.0, 600.0);
/// The smallest the window can be, as set in `main.rs`.
const SMALLEST: Vec2 = vec2(480.0, 320.0);
/// Where the arrows are when the picture has all of `SCREEN`.
const PREVIOUS: Pos2 = pos2(32.0, 300.0);
const NEXT: Pos2 = pos2(768.0, 300.0);
const MIDDLE: Pos2 = pos2(400.0, 300.0);

/// The viewer alone in a window, over files on disk that are larger than it.
struct Open {
    ctx: egui::Context,
    viewer: Viewer,
    /// What the search bar over the picture suggests from.
    vocabulary: Arc<Vocabulary>,
    time: f64,
    /// Whether the top bar is drawn too.
    top: bool,
    /// What the window was asked to do with the file.
    asked: Vec<Asked>,
    window: Vec2,
    /// What the last frame told screen readers.
    nodes: Vec<(accesskit::NodeId, accesskit::Node)>,
    _dir: TempDir,
}

impl Open {
    fn new(label: &str, files: usize) -> Self {
        let dir = TempDir::new(label);
        let files: Vec<PathBuf> = (0..files)
            .map(|index| {
                let path = dir
                    .path()
                    .join(format!("a rather long name for picture {index}.png"));
                image::RgbImage::new(1600, 1200).save(&path).unwrap();
                path
            })
            .collect();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let viewer = Viewer::open(files.into(), 0, &ctx);
        let mut open = Self {
            ctx,
            viewer,
            vocabulary: Arc::default(),
            time: 0.0,
            top: false,
            asked: Vec::new(),
            window: SCREEN,
            nodes: Vec::new(),
            _dir: dir,
        };
        open.until_decoded();
        open
    }

    /// Acts on the keys as the app does, then draws. Returns whether to close.
    fn run(&mut self, events: Vec<Event>) -> bool {
        // Close enough together that a press and release are a click.
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.window)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut close = false;
        let mut output = self.ctx.run_ui(input, |ui| {
            self.viewer.menu_keys(ui.ctx());
            close |= self.viewer.keys(ui.ctx());
            if self.top {
                let (mut tags, viewer) = (true, &mut self.viewer);
                let ends = Top {
                    sidebar: None,
                    tags: Some(&mut tags),
                    viewing: true,
                    settings_open: false,
                    may_open_settings: true,
                };
                bars::top(ui, ends, |ui| {
                    viewer.bar(ui);
                });
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    self.asked
                        .extend(self.viewer.show(ui, None, &self.vocabulary));
                });
        });
        // There is no GPU to give the font texture to.
        output.textures_delta.clear();
        if let Some(update) = output.platform_output.accesskit_update {
            self.nodes = update.nodes;
        }
        close
    }

    /// Runs frames until the file on screen is decoded, on its own thread.
    fn until_decoded(&mut self) {
        let start = Instant::now();
        while self.viewer.size().is_none() {
            assert!(start.elapsed() < Duration::from_secs(10), "never decoded");
            std::thread::sleep(Duration::from_millis(5));
            self.run(Vec::new());
        }
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn button(&mut self, at: Pos2, pressed: bool) {
        self.run(vec![Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }

    fn click(&mut self, at: Pos2) {
        // Not soon enough after the last to be a double one.
        self.time += 1.0;
        self.run(vec![Event::PointerMoved(at)]);
        self.button(at, true);
        self.button(at, false);
        self.until_decoded();
    }

    fn drag(&mut self, from: Pos2, by: Vec2) {
        self.time += 1.0;
        self.run(vec![Event::PointerMoved(from)]);
        self.button(from, true);
        for step in 1..=4 {
            let at = from + by * (step as f32 / 4.0);
            self.run(vec![Event::PointerMoved(at)]);
        }
        self.button(from + by, false);
        self.until_decoded();
    }

    /// The buttons drawn, with their names and places.
    fn buttons(&self) -> Vec<(String, Rect)> {
        self.nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button)
            .map(|(_, node)| {
                let bounds = node.bounds().expect("a button without a place");
                let rect = Rect::from_min_max(
                    Pos2::new(bounds.x0 as f32, bounds.y0 as f32),
                    Pos2::new(bounds.x1 as f32, bounds.y1 as f32),
                );
                (node.label().unwrap_or_default().to_owned(), rect)
            })
            .collect()
    }

    fn names(&self) -> Vec<String> {
        self.buttons().into_iter().map(|(name, _)| name).collect()
    }
}

#[test]
fn the_arrows_at_the_sides_go_to_the_files_beside() {
    let mut open = Open::new("viewer-arrows", 3);
    assert_eq!(open.names(), ["Previous picture", "Next picture"]);
    // There is nothing before the first.
    open.click(PREVIOUS);
    assert_eq!(open.viewer.index(), 0);
    open.click(NEXT);
    open.click(NEXT);
    assert_eq!(open.viewer.index(), 2);
    open.click(NEXT);
    assert_eq!(open.viewer.index(), 2);
    open.click(PREVIOUS);
    assert_eq!(open.viewer.index(), 1);
}

#[test]
fn an_arrow_never_starts_a_drag_or_a_double_click() {
    let mut open = Open::new("viewer-arrow-drag", 3);
    open.click(NEXT);
    open.viewer.zoom_to(Zoom::Scale(1.0));
    open.run(Vec::new());
    let before = open.viewer.placing;
    // Both ways, on an arrow that leads somewhere and from one onto the
    // picture.
    for from in [PREVIOUS, NEXT] {
        open.drag(from, (MIDDLE - from) * 0.5);
        assert_eq!(open.viewer.placing, before);
    }
    // Nor does one that leads nowhere.
    open.viewer.go(0);
    open.until_decoded();
    open.viewer.zoom_to(Zoom::Scale(1.0));
    let before = open.viewer.placing;
    open.drag(PREVIOUS, vec2(100.0, 60.0));
    assert_eq!(open.viewer.placing, before);
    // Two clicks close together are not a double click on the picture.
    open.click(PREVIOUS);
    open.button(PREVIOUS, true);
    open.button(PREVIOUS, false);
    assert_eq!(open.viewer.placing, before);
    // The picture itself still drags and double-clicks.
    open.drag(MIDDLE, vec2(100.0, 60.0));
    assert_ne!(open.viewer.placing.centre, before.centre);
    open.click(MIDDLE);
    open.button(MIDDLE, true);
    open.button(MIDDLE, false);
    assert_eq!(open.viewer.placing.zoom, Zoom::Fit);
}

#[test]
fn the_wheel_zooms_over_an_arrow_too() {
    let mut open = Open::new("viewer-arrow-wheel", 2);
    let fitted = open.viewer.details().expect("decoded");
    assert_eq!(fitted, ("1600 × 1200".to_owned(), "50%".to_owned()));
    open.run(vec![Event::PointerMoved(NEXT)]);
    open.run(vec![Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, 1.0),
        phase: TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    }]);
    let (_, zoom) = open.viewer.details().expect("decoded");
    assert_eq!(zoom, "62%");
    assert_eq!(open.viewer.index(), 0);
}

#[test]
fn one_picture_alone_has_no_arrows() {
    let open = Open::new("viewer-one", 1);
    assert_eq!(open.names(), Vec::<String>::new());
}

#[test]
fn the_top_bar_fits_the_smallest_window() {
    let mut open = Open::new("viewer-bar", 2);
    (open.top, open.window) = (true, SMALLEST);
    for _ in 0..4 {
        open.run(Vec::new());
    }
    let buttons = open.buttons();
    let names: Vec<&str> = buttons.iter().map(|(name, _)| name.as_str()).collect();
    for name in ["Back", "Fit", "Actual size", "Settings"] {
        assert!(names.contains(&name), "{name:?} is not in {names:?}");
    }
    assert_eq!(buttons.len(), 7, "{buttons:?}");
    let window = Rect::from_min_size(Pos2::ZERO, SMALLEST);
    for (place, (name, rect)) in buttons.iter().enumerate() {
        assert!(window.contains_rect(*rect), "{name:?} at {rect}");
        for (other, its) in &buttons[place + 1..] {
            assert!(
                !rect.shrink(0.5).intersects(*its),
                "{name:?} at {rect} is over {other:?} at {its}"
            );
        }
    }
}

/// The box of the bar of queued tags.
const BAR: Pos2 = pos2(400.0, 31.0);

impl Open {
    fn key(&mut self, key: Key) -> bool {
        let pressed = Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let released = Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let close = self.run(vec![pressed]);
        self.run(vec![released]);
        close
    }

    /// Whether the bar of queued tags is drawn.
    fn bar_shown(&self) -> bool {
        self.ctx.read_response(Picked::field()).is_some()
    }

    fn typing(&self) -> bool {
        self.ctx.memory(|memory| memory.has_focus(Picked::field()))
    }
}

#[test]
fn a_tag_is_queued_switched_and_taken_out() {
    let mut picked = Picked::default();
    picked.press("cat", false);
    picked.press("Dog", true);
    assert_eq!(picked.take(), "cat -Dog");

    picked.press("cat", false);
    assert_eq!(picked.holds("cat"), Some(false));
    assert_eq!(picked.holds("dog"), None);
    // The other button switches it.
    picked.press("cat", true);
    assert_eq!(picked.holds("cat"), Some(true));
    // The same button again takes it out.
    picked.press("cat", true);
    assert!(!picked.is_shown());
    // The menu's "Add to the search" never does.
    picked.add("cat", false);
    picked.add("cat", false);
    picked.add("dog", false);
    picked.add("cat", true);
    assert_eq!(picked.take(), "dog -cat");
}

#[test]
fn the_bar_shows_once_something_is_queued() {
    let mut open = Open::new("viewer-queue-shown", 1);
    assert!(!open.bar_shown());
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    assert!(open.bar_shown());
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    open.run(Vec::new());
    assert!(!open.bar_shown());
}

#[test]
fn enter_hands_over_the_queue_and_closes() {
    let mut open = Open::new("viewer-queue-enter", 1);
    // With nothing queued, Enter does nothing.
    assert!(!open.key(Key::Enter));
    open.viewer.queue("cat", false, true);
    open.viewer.queue("dog", true, true);
    open.run(Vec::new());
    assert!(open.key(Key::Enter));
    assert_eq!(open.viewer.take_search().as_deref(), Some("cat -dog"));
    assert_eq!(open.viewer.take_search(), None);
}

#[test]
fn escape_empties_the_queue_and_then_closes() {
    let mut open = Open::new("viewer-queue-escape", 1);
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    assert!(!open.key(Key::Escape));
    open.run(Vec::new());
    assert!(!open.bar_shown());
    assert!(open.key(Key::Escape));
    assert_eq!(open.viewer.take_search(), None);

    // The same from the box.
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    open.click(BAR);
    assert!(open.typing());
    assert!(!open.key(Key::Escape));
    assert!(open.viewer.queued("cat").is_none() && !open.typing());
    assert!(open.key(Key::Escape));
}

#[test]
fn the_queue_stays_from_one_picture_to_the_next() {
    let mut open = Open::new("viewer-queue-stays", 2);
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    open.key(Key::ArrowRight);
    open.until_decoded();
    assert_eq!(open.viewer.index(), 1);
    assert_eq!(open.viewer.queued("cat"), Some(false));
    open.click(PREVIOUS);
    assert_eq!(open.viewer.index(), 0);
    assert_eq!(open.viewer.queued("cat"), Some(false));
}

#[test]
fn what_is_typed_in_the_bar_leaves_the_picture_alone() {
    let mut open = Open::new("viewer-queue-typed", 3);
    open.click(NEXT);
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    let before = open.viewer.placing;
    open.click(BAR);
    assert!(open.typing());
    open.key(Key::End);
    for (pressed, text) in [(Key::Space, " "), (Key::Minus, "-"), (Key::Num1, "1")] {
        open.run(vec![Event::Text(text.to_owned())]);
        open.key(pressed);
    }
    assert_eq!(open.viewer.picked.take(), "cat -1");
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    open.click(BAR);
    for pressed in [
        Key::Plus,
        Key::Equals,
        Key::F,
        Key::Num0,
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::ArrowUp,
        Key::ArrowDown,
    ] {
        assert!(!open.key(pressed));
        assert!(open.typing(), "{pressed:?} left the box");
    }
    assert_eq!(open.viewer.index(), 1);
    assert_eq!(open.viewer.placing, before);
    // Enter still searches.
    assert!(open.key(Key::Enter));
    assert_eq!(open.viewer.take_search().as_deref(), Some("cat"));
}

#[test]
fn a_click_on_the_picture_gives_the_keys_back_to_it() {
    let mut open = Open::new("viewer-queue-leave", 3);
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    open.click(BAR);
    open.click(MIDDLE);
    assert!(!open.typing());
    open.key(Key::ArrowRight);
    assert_eq!(open.viewer.index(), 1);
}

#[test]
fn the_bar_takes_the_mouse_from_the_picture_beneath() {
    let mut open = Open::new("viewer-queue-mouse", 1);
    open.viewer.queue("cat", false, true);
    open.viewer.zoom_to(Zoom::Scale(1.0));
    open.run(Vec::new());
    let before = open.viewer.placing;
    // Its left end, outside the box.
    let edge = pos2(BAR.x - 215.0, BAR.y);
    open.drag(edge, vec2(100.0, 60.0));
    open.run(vec![Event::PointerMoved(edge)]);
    open.run(vec![Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, 1.0),
        phase: TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    }]);
    assert_eq!(open.viewer.placing, before);
}

fn slash() -> Event {
    Event::Text("/".to_owned())
}

#[test]
fn slash_opens_the_bar_to_type_a_search_in() {
    let mut open = Open::new("viewer-slash", 1);
    open.run(vec![slash()]);
    assert!(open.bar_shown() && open.typing());
    // The `/` that opened it is not in it, but one typed there is.
    open.run(vec![Event::Text("fate/stay_night".to_owned())]);
    assert!(open.key(Key::Enter));
    assert_eq!(
        open.viewer.take_search().as_deref(),
        Some("fate/stay_night")
    );
}

#[test]
fn slash_types_after_what_is_queued() {
    let mut open = Open::new("viewer-slash-queued", 1);
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    // All in one frame, as fast typing is.
    open.run(vec![slash(), Event::Text("dog".to_owned())]);
    assert!(open.typing());
    assert!(open.key(Key::Enter));
    assert_eq!(open.viewer.take_search().as_deref(), Some("cat dog"));
}

#[test]
fn an_empty_bar_goes_with_escape_enter_or_a_click_elsewhere() {
    let mut open = Open::new("viewer-slash-closed", 1);
    for key in [Key::Escape, Key::Enter] {
        open.run(vec![slash()]);
        assert!(!open.key(key), "{key:?} left the picture");
        open.run(Vec::new());
        assert!(!open.bar_shown() && !open.typing(), "{key:?}");
    }
    assert_eq!(open.viewer.take_search(), None);

    open.run(vec![slash()]);
    open.click(MIDDLE);
    assert!(!open.bar_shown());
    assert!(open.key(Key::Escape));
}

#[test]
fn a_bar_opened_by_slash_stays_while_it_is_emptied_by_hand() {
    let mut open = Open::new("viewer-slash-emptied", 1);
    open.run(vec![slash()]);
    open.run(vec![Event::Text("a".to_owned())]);
    open.key(Key::Backspace);
    open.run(Vec::new());
    assert!(open.bar_shown() && open.typing());
    assert!(open.viewer.picked.take().is_empty());
}

impl Open {
    /// Has the search bar suggest these tags, the most used first.
    fn knows(&mut self, names: &[&str]) {
        let tags = names.iter().map(|&name| Word {
            name: name.to_owned(),
            category: Category::General,
            count: 1,
            aliases: Vec::new(),
        });
        self.vocabulary = Arc::new(Vocabulary {
            tags: tags.collect(),
            ..Default::default()
        });
    }

    /// Types into the box, and gives the list under it a frame to open.
    fn write(&mut self, text: &str) {
        self.run(vec![Event::Text(text.to_owned())]);
        self.run(Vec::new());
    }
}

#[test]
fn a_word_typed_in_the_bar_is_completed_as_in_the_main_one() {
    let mut open = Open::new("viewer-suggest", 2);
    open.knows(&["long_hair", "long_sleeves"]);
    open.run(vec![slash()]);
    open.write("lon");
    assert!(open.viewer.picked.suggesting());
    // The arrows go through the list, not through the pictures, and Enter
    // takes what is chosen without leaving.
    open.key(Key::ArrowDown);
    assert!(!open.key(Key::Enter));
    assert_eq!(open.viewer.index(), 0);
    open.write("-lon");
    assert!(!open.key(Key::Tab));
    assert!(open.typing());
    // With nothing more to complete, Enter searches.
    assert!(open.key(Key::Enter));
    assert_eq!(
        open.viewer.take_search().as_deref(),
        Some("long_sleeves -long_hair ")
    );
}

#[test]
fn escape_closes_the_list_before_the_bar() {
    let mut open = Open::new("viewer-suggest-escape", 1);
    open.knows(&["cat"]);
    open.run(vec![slash()]);
    open.write("ca");
    assert!(!open.key(Key::Escape));
    assert!(!open.viewer.picked.suggesting());
    assert!(open.bar_shown() && open.typing());
    assert!(!open.key(Key::Escape));
    open.run(Vec::new());
    assert!(!open.bar_shown());
}

#[test]
fn nothing_is_suggested_for_tags_picked_with_the_buttons() {
    let mut open = Open::new("viewer-suggest-picked", 1);
    open.knows(&["cat", "cat_ears"]);
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    open.click(pos2(
        400.0,
        Picked::rect(open.ctx.content_rect()).center().y,
    ));
    open.run(Vec::new());
    assert!(open.typing() && !open.viewer.picked.suggesting());
    assert!(open.key(Key::Enter));
    assert_eq!(open.viewer.take_search().as_deref(), Some("cat"));
}

/// Somewhere on the picture that no menu opened at `MIDDLE` covers.
const ASIDE: Pos2 = pos2(200.0, 450.0);

impl Open {
    fn click_with(&mut self, button: PointerButton, at: Pos2, modifiers: Modifiers) {
        // Not soon enough after the last to be a double one.
        self.time += 1.0;
        self.run(vec![
            Event::ModifiersChanged(modifiers),
            Event::PointerMoved(at),
        ]);
        for pressed in [true, false] {
            self.run(vec![Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers,
            }]);
        }
        self.run(vec![Event::ModifiersChanged(Modifiers::NONE)]);
        self.until_decoded();
    }

    fn right_click(&mut self, at: Pos2) {
        self.click_with(PointerButton::Secondary, at, Modifiers::NONE);
    }

    /// Where the line of the menu that starts with `name` is drawn.
    fn line(&self, name: &str) -> Option<Rect> {
        let mut buttons = self.buttons().into_iter();
        buttons
            .find(|(label, _)| label.starts_with(name))
            .map(|(_, rect)| rect)
    }

    /// Where the line that is on or off is drawn, and which it is.
    fn tick(&self, name: &str) -> Option<(Rect, bool)> {
        let mut lines = self
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::CheckBox && node.label() == Some(name));
        lines.next().map(|(_, node)| {
            let bounds = node.bounds().expect("a line without a place");
            let rect = Rect::from_min_max(
                Pos2::new(bounds.x0 as f32, bounds.y0 as f32),
                Pos2::new(bounds.x1 as f32, bounds.y1 as f32),
            );
            let on = node.toggled() == Some(egui::accesskit::Toggled::True);
            (rect, on)
        })
    }

    fn choose(&mut self, name: &str) {
        let at = self.line(name).expect("the line is shown").center();
        self.click(at);
    }

    fn menu_open(&self) -> bool {
        // Both are so, or neither.
        let open = self.viewer.menu.is_some();
        assert_eq!(self.line("Copy picture").is_some(), open);
        assert_eq!(self.line(reveal::LABEL).is_some(), open);
        open
    }

    fn file(&self) -> PathBuf {
        self.viewer.files[self.viewer.index].clone()
    }
}

#[test]
fn a_right_click_opens_the_menu_at_the_pointer() {
    let mut open = Open::new("viewer-menu-open", 2);
    assert!(!open.menu_open());
    open.right_click(MIDDLE);
    assert!(open.menu_open());
    let (copy, show) = (
        open.line("Copy picture").unwrap(),
        open.line(reveal::LABEL).unwrap(),
    );
    assert!((copy.left() - MIDDLE.x).abs() < 10.0 && (copy.top() - MIDDLE.y).abs() < 10.0);
    assert!(copy.bottom() <= show.top());
    // A right click somewhere else moves it there.
    open.right_click(ASIDE);
    assert!(open.menu_open());
    assert!((open.line("Copy picture").unwrap().left() - ASIDE.x).abs() < 10.0);
    assert!(open.asked.is_empty());
}

#[test]
fn on_a_video_it_copies_a_video() {
    let mut open = Open::new("viewer-menu-video", 1);
    // Only its name is looked at for the menu.
    let mut video = open.file();
    video.set_extension("mp4");
    open.viewer.files = Arc::from([video.clone()]);
    open.right_click(MIDDLE);
    assert!(open.line("Copy picture").is_none());
    open.choose("Copy video");
    assert_eq!(open.asked, [Asked::Copy(video)]);
}

#[test]
fn a_videos_menu_turns_looping_off_and_on() {
    let mut open = Open::new("viewer-menu-loop", 1);
    open.right_click(MIDDLE);
    assert!(open.tick("Loop video").is_none(), "not on a picture");
    open.key(Key::Escape);

    let mut video = open.file();
    video.set_extension("mp4");
    open.viewer.files = Arc::from([video]);
    for looping in [true, false] {
        open.viewer.set_looping(looping);
        open.right_click(MIDDLE);
        let (line, on) = open.tick("Loop video").expect("the line is shown");
        assert_eq!(on, looping);
        assert!(line.top() > open.line(reveal::LABEL).unwrap().bottom());
        open.click(line.center());
        assert_eq!(open.asked.pop(), Some(Asked::Loop(!looping)));
        assert!(open.viewer.menu.is_none());
    }
}

#[test]
fn it_stays_within_the_window() {
    let mut open = Open::new("viewer-menu-corner", 1);
    open.right_click(pos2(798.0, 598.0));
    let window = Rect::from_min_size(Pos2::ZERO, SCREEN);
    for name in ["Copy picture", reveal::LABEL] {
        assert!(window.contains_rect(open.line(name).unwrap()), "{name}");
    }
}

#[test]
fn both_lines_ask_for_the_file_on_screen_and_leave_it_open() {
    let mut open = Open::new("viewer-menu-lines", 2);
    open.click(NEXT);
    // Also zoomed in.
    open.viewer.zoom_to(Zoom::Scale(1.0));
    open.run(Vec::new());
    let before = open.viewer.placing;

    open.right_click(MIDDLE);
    open.choose("Copy picture");
    assert_eq!(open.asked, [Asked::Copy(open.file())]);
    assert!(!open.menu_open());

    open.right_click(MIDDLE);
    open.choose(reveal::LABEL);
    assert_eq!(
        open.asked,
        [Asked::Copy(open.file()), Asked::Reveal(open.file())]
    );
    assert!(!open.menu_open());
    assert_eq!(open.viewer.index(), 1);
    assert_eq!(open.viewer.placing, before);
}

#[test]
fn the_keys_for_copying_work_with_the_menu_and_without_it() {
    let mut open = Open::new("viewer-menu-copy", 2);
    // egui hears Ctrl+C and Cmd+C as this.
    open.run(vec![Event::Copy]);
    assert_eq!(open.asked, [Asked::Copy(open.file())]);

    open.right_click(MIDDLE);
    open.run(vec![Event::Copy]);
    open.run(Vec::new());
    assert!(!open.menu_open());
    assert_eq!(open.asked.len(), 2);
}

#[test]
fn the_keys_for_copying_are_for_the_bar_while_typing_there() {
    let mut open = Open::new("viewer-menu-copy-typing", 1);
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    open.click(BAR);
    assert!(open.typing());
    open.run(vec![Event::Copy]);
    assert!(open.asked.is_empty());

    // The menu takes the keys from the box, and keeps what is queued.
    open.right_click(MIDDLE);
    assert!(open.menu_open() && !open.typing());
    open.run(vec![Event::Copy]);
    assert_eq!(open.asked, [Asked::Copy(open.file())]);
    assert_eq!(open.viewer.queued("cat"), Some(false));
}

#[test]
fn words_selected_in_a_label_are_copied_instead() {
    let mut open = Open::new("viewer-menu-copy-words", 1);
    open.top = true;
    open.run(Vec::new());
    let place = open
        .nodes
        .iter()
        .find(|(_, node)| node.value() == Some("1 of 1"))
        .and_then(|(_, node)| node.bounds())
        .expect("the place in the top bar");
    let middle = ((place.y0 + place.y1) / 2.0) as f32;
    let from = pos2(place.x0 as f32 + 1.0, middle);
    open.drag(from, vec2(place.width() as f32 - 2.0, 0.0));
    open.run(vec![Event::Copy]);
    assert!(open.asked.is_empty());
}

#[test]
fn escape_closes_only_the_menu() {
    let mut open = Open::new("viewer-menu-escape", 1);
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    open.right_click(MIDDLE);
    assert!(!open.key(Key::Escape));
    open.run(Vec::new());
    assert!(!open.menu_open());
    assert_eq!(open.viewer.queued("cat"), Some(false));
    // Then they are for the queue and the picture again.
    assert!(!open.key(Key::Escape));
    assert!(open.key(Key::Escape));
}

#[test]
fn a_click_outside_closes_only_the_menu() {
    let mut open = Open::new("viewer-menu-click", 3);
    open.click(NEXT);
    open.viewer.queue("cat", false, true);
    open.viewer.zoom_to(Zoom::Scale(1.0));
    open.run(Vec::new());
    let before = open.viewer.placing;
    // On the picture, on an arrow and on the bar of queued tags.
    for at in [ASIDE, NEXT, BAR] {
        open.right_click(MIDDLE);
        open.click(at);
        assert!(!open.menu_open(), "a click at {at}");
        assert_eq!(open.viewer.index(), 1);
        assert_eq!(open.viewer.placing, before);
        assert_eq!(open.viewer.queued("cat"), Some(false));
        assert!(!open.typing());
    }
    assert!(open.asked.is_empty());
}

#[test]
fn it_does_not_open_on_the_arrows_or_the_bar() {
    let mut open = Open::new("viewer-menu-arrows", 3);
    open.viewer.queue("cat", false, true);
    open.run(Vec::new());
    for at in [PREVIOUS, NEXT, BAR] {
        open.right_click(at);
        assert!(!open.menu_open(), "a right click at {at}");
        // Nor does it move there.
        open.right_click(MIDDLE);
        open.right_click(at);
        assert!(!open.menu_open(), "a second right click at {at}");
    }
    assert_eq!(open.viewer.index(), 0);
}

#[test]
fn no_key_or_wheel_changes_the_picture_under_the_menu() {
    let mut open = Open::new("viewer-menu-keys", 3);
    open.click(NEXT);
    open.viewer.zoom_to(Zoom::Scale(1.0));
    open.run(Vec::new());
    let before = open.viewer.placing;
    open.right_click(MIDDLE);
    for pressed in [
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::ArrowUp,
        Key::ArrowDown,
        Key::F,
        Key::Num0,
        Key::Num1,
        Key::Plus,
        Key::Minus,
        Key::Enter,
        Key::Tab,
        Key::Space,
    ] {
        assert!(!open.key(pressed));
    }
    for at in [ASIDE, NEXT] {
        open.run(vec![Event::PointerMoved(at)]);
        open.run(vec![Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, 1.0),
            phase: TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        }]);
        open.run(vec![Event::Zoom(1.5)]);
    }
    assert!(open.menu_open());
    assert_eq!(open.viewer.index(), 1);
    assert_eq!(open.viewer.placing, before);
    assert!(open.asked.is_empty());
}

#[test]
fn a_mac_takes_a_click_with_ctrl_for_a_right_click_here_too() {
    let mut open = Open::new("viewer-menu-mac", 2);
    let control = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };
    open.ctx.set_os(egui::os::OperatingSystem::Nix);
    open.click_with(PointerButton::Primary, MIDDLE, control);
    assert!(!open.menu_open());

    open.ctx.set_os(egui::os::OperatingSystem::Mac);
    open.click_with(PointerButton::Primary, MIDDLE, control);
    assert!(open.menu_open());
    // Elsewhere it moves the menu, as a right click does.
    open.click_with(PointerButton::Primary, ASIDE, control);
    assert!(open.menu_open());
    assert!((open.line("Copy picture").unwrap().left() - ASIDE.x).abs() < 10.0);
    // On an arrow it closes it, and turns no page, with the menu or without.
    open.click_with(PointerButton::Primary, NEXT, control);
    assert!(!open.menu_open());
    open.click_with(PointerButton::Primary, NEXT, control);
    assert!(!open.menu_open());
    assert_eq!(open.viewer.index(), 0);
    open.right_click(MIDDLE);

    // Just after a click, it does not zoom as a second one would.
    open.key(Key::Escape);
    open.click(MIDDLE);
    let before = open.viewer.placing;
    for pressed in [true, false] {
        open.run(vec![
            Event::ModifiersChanged(control),
            Event::PointerButton {
                pos: MIDDLE,
                button: PointerButton::Primary,
                pressed,
                modifiers: control,
            },
        ]);
    }
    assert_eq!(open.viewer.placing, before);
}
