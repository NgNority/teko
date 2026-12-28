use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{Modifiers, PointerButton, Pos2, Rect, Shape, pos2};

use crate::testing::TempDir;

use super::super::tests::library;
use super::*;

const SCREEN: egui::Vec2 = vec2(1280.0, 800.0);

/// A window of the app with only the panel in it, over a real library.
struct App {
    ctx: egui::Context,
    panel: Panel,
    files: Arc<[PathBuf]>,
    selection: Selection,
    time: f64,
    /// The words the last frame drew, and where.
    words: Vec<(String, Rect)>,
    /// Kept until the test ends.
    _dir: TempDir,
}

impl App {
    fn new(label: &str, pictures: usize) -> Self {
        let dir = TempDir::new(label);
        let (made, _, files) = library(&dir, pictures);
        drop(made);
        let ctx = egui::Context::default();
        ctx.set_os(egui::os::OperatingSystem::Nix);
        ctx.set_theme(egui::Theme::Dark);
        let panel = Panel::start(dir.path().join("library.db"), &ctx);
        Self {
            ctx,
            panel,
            files: Arc::from(files),
            selection: Selection::default(),
            time: 0.0,
            words: Vec::new(),
            _dir: dir,
        }
    }

    fn run(&mut self, events: Vec<Event>) {
        // Close enough together that a press and release are a click.
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let vocabulary = Arc::new(Vocabulary::default());
        let targets = Targets {
            files: &self.files,
            viewing: None,
            selection: &self.selection,
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            self.panel.written();
            self.panel.keys(ui.ctx(), targets, true);
            self.panel.show(ui, targets, &vocabulary, None);
        });
        // There is no GPU to give the font texture to.
        output.textures_delta.clear();
        self.words = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.galley.rect.translate(text.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect();
    }

    /// Runs frames until `done`, as the library answers on its own thread.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        loop {
            self.run(Vec::new());
            if done(self) {
                // Once more, for anything that moved to make room.
                self.run(Vec::new());
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "never {what}: {:?}",
                self.words
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn places(&self, word: &str) -> Vec<Rect> {
        let found = self.words.iter().filter(|(text, _)| text == word);
        found.map(|&(_, rect)| rect).collect()
    }

    fn find(&self, word: &str) -> Rect {
        *self
            .places(word)
            .first()
            .unwrap_or_else(|| panic!("{word:?} is not shown: {:?}", self.words))
    }

    fn shows(&self, word: &str) -> bool {
        !self.places(word).is_empty()
    }

    fn click(&mut self, at: Pos2) {
        // Not soon enough after the last to be a double one.
        self.time += 1.0;
        self.run(vec![Event::PointerMoved(at)]);
        self.run(vec![button(at, true)]);
        self.run(vec![button(at, false)]);
    }

    /// Where undo is: left of redo, which is at the end of the top row.
    fn undo(&self, title: &str) -> Pos2 {
        let right = SCREEN.x - f32::from(MARGIN);
        pos2(right - 28.0 - 2.0 - 14.0, self.find(title).center().y)
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.run(vec![Event::PointerMoved(from)]);
        self.run(vec![button(from, true)]);
        self.run(vec![Event::PointerMoved(to)]);
        self.run(vec![button(to, false)]);
        self.run(Vec::new());
    }
}

fn button(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn the_parts_of_the_panel_are_in_order_and_work() {
    let mut app = App::new("panel-one", 1);
    app.selection.only(0);
    app.until("showed the file", |app| app.shows("No tags yet."));

    let order = [
        "0000.png", "Rating", "General", "Explicit", "Stars", "Favorite", "Tags",
    ];
    let heights: Vec<f32> = order.iter().map(|word| app.find(word).top()).collect();
    assert!(heights.is_sorted(), "{heights:?}");
    assert!(app.find("Next untagged (N)").top() > SCREEN.y - 40.0);
    // Two ratings to a row.
    let [general, sensitive, questionable, explicit] =
        ["General", "Sensitive", "Questionable", "Explicit"].map(|word| app.find(word).center());
    assert!((general.y - sensitive.y).abs() < 1.0 && general.x < sensitive.x);
    assert!((questionable.y - explicit.y).abs() < 1.0 && general.y < questionable.y);

    app.click(sensitive);
    app.until("rated it", |app| app.shows("Rated sensitive: 1 picture"));
    // The third star from the left.
    let mut stars = app.places("☆");
    stars.sort_by(|a, b| a.left().total_cmp(&b.left()));
    assert_eq!(stars.len(), 5);
    app.click(stars[2].center());
    app.until("gave stars", |app| app.places("★").len() == 3);
    app.click(app.find("♡").center());
    app.until("made it a favorite", |app| app.shows("♥"));

    app.click(app.undo("0000.png"));
    app.until("took the favorite back", |app| app.shows("♡"));
    assert_eq!(app.places("★").len(), 3);
}

#[test]
fn several_pictures_say_what_differs_and_a_tag_can_go_to_the_rest() {
    let mut app = App::new("panel-two", 2);
    app.selection.only(0);
    app.until("showed the file", |app| app.shows("No tags yet."));
    let sensitive = app.find("Sensitive").center();
    app.click(sensitive);
    app.run(vec![key(Key::H)]);
    let box_ = app.find("Add tags (T)").center();
    app.click(box_);
    app.run(vec![Event::Text("hat".to_owned())]);
    app.run(vec![key(Key::Enter)]);
    app.until("added the tag", |app| app.shows("hat"));

    app.selection.toggle(1);
    app.until("showed both", |app| app.shows("1/2"));
    assert!(app.shows("2 pictures"));
    assert!(app.shows("1 of 2"));
    assert_eq!(app.places("mixed").len(), 1, "only the rating differs");

    // Its row has the count, the button for the rest, then the one to remove.
    let (count, more) = (app.find("1/2"), app.find("+"));
    assert!(app.find("hat").right() < count.left() && count.right() < more.left());
    app.click(more.center());
    app.until("gave it to both", |app| !app.shows("1/2"));
    assert!(app.shows("hat"));

    // Remove is at the right end of the row.
    let remove = pos2(
        SCREEN.x - f32::from(MARGIN) - SCROLL_BAR - 11.0,
        app.find("hat").center().y,
    );
    app.click(remove);
    app.until("removed it", |app| app.shows("No tags yet."));
}

#[test]
fn everything_fits_at_the_narrowest_width() {
    let mut app = App::new("panel-narrow", 2);
    app.selection.only(0);
    app.until("showed the file", |app| app.shows("No tags yet."));
    app.click(app.find("Sensitive").center());
    app.run(vec![key(Key::H)]);
    let long = "a_tag_with_a_name_too_long_for_the_narrowest_panel";
    app.click(app.find("Add tags (T)").center());
    app.run(vec![Event::Text(long.to_owned())]);
    app.run(vec![key(Key::Enter)]);
    // Out of the box, so that no suggestions lie over the panel.
    app.click(pos2(100.0, 100.0));
    app.selection.toggle(1);
    app.until("showed both", |app| app.shows("1 of 2") && app.shows("1/2"));

    let edge = SCREEN.x - WIDTH;
    app.drag(pos2(edge, 400.0), pos2(SCREEN.x - 20.0, 400.0));
    let narrow = SCREEN.x - *WIDTHS.start();
    for (word, rect) in &app.words {
        assert!(
            rect.left() >= narrow && rect.right() <= SCREEN.x,
            "{word:?} at {rect} is outside the panel"
        );
    }
    for (number, (word, rect)) in app.words.iter().enumerate() {
        for (other, there) in &app.words[number + 1..] {
            assert!(
                !rect.shrink(0.5).intersects(*there),
                "{word:?} runs into {other:?}"
            );
        }
    }
    // Each rating is within its half.
    let middle = (narrow + SCREEN.x) / 2.0;
    assert!(app.find("General").right() < middle);
    assert!(app.find("Questionable").right() < middle);
}
