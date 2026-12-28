use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Rect, Sense, Shape, Vec2, pos2, vec2};

use super::*;

const SCREEN: Vec2 = vec2(1280.0, 800.0);
/// The smallest the window can be, as set in `main.rs`.
const SMALLEST: Vec2 = vec2(480.0, 320.0);

/// A window with the card over something that takes clicks, as the grid does.
struct App {
    ctx: egui::Context,
    card: Messages,
    screen: Vec2,
    /// The room of the grid.
    space: Rect,
    messages: Vec<Message>,
    /// What was answered, over all frames.
    answers: Vec<Answer>,
    /// Clicks that reached what is behind.
    behind: usize,
    time: f64,
    /// The words the last frame drew, and where.
    words: Vec<(String, Rect)>,
}

impl App {
    fn new(screen: Vec2) -> Self {
        Self {
            ctx: egui::Context::default(),
            card: Messages::default(),
            screen,
            space: Rect::from_min_size(Pos2::ZERO, screen),
            messages: Vec::new(),
            answers: Vec::new(),
            behind: 0,
            time: 0.0,
            words: Vec::new(),
        }
    }

    fn run(&mut self, events: Vec<Event>) {
        // Close enough together that a press and release are a click.
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.screen)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let whole = ui.available_rect_before_wrap();
                if ui.allocate_rect(whole, Sense::click()).clicked() {
                    self.behind += 1;
                }
            });
            self.answers
                .extend(self.card.show(ui.ctx(), self.space, &self.messages));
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

    /// Shows these from now on, and lets the card find its size.
    fn say(&mut self, messages: Vec<Message>) {
        self.messages = messages;
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn shows(&self, word: &str) -> bool {
        self.words.iter().any(|(text, _)| text == word)
    }

    fn find(&self, word: &str) -> Rect {
        let found = self.words.iter().find(|(text, _)| text == word);
        found
            .unwrap_or_else(|| panic!("no {word:?} in {:?}", self.words))
            .1
    }

    fn click(&mut self, at: Pos2) {
        self.run(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            self.run(vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
    }

    /// Clicks on `word` and returns what that answered.
    fn ask(&mut self, word: &str) -> Vec<Answer> {
        self.answers.clear();
        self.click(self.find(word).center());
        std::mem::take(&mut self.answers)
    }
}

fn problem(text: &str, place: usize) -> Message {
    Message::Notice {
        text: text.to_owned(),
        problem: true,
        of: Of::Folders,
        place,
    }
}

fn offer(can_import: bool) -> Message {
    Message::Offer {
        text: "Text files beside your pictures have 251 new tags for 42 pictures.".to_owned(),
        can_import,
    }
}

#[test]
fn nothing_is_drawn_with_nothing_to_say() {
    let mut app = App::new(SCREEN);
    app.say(Vec::new());
    assert_eq!(app.words, []);
    app.click(pos2(640.0, 770.0));
    assert_eq!(app.behind, 1);
}

#[test]
fn a_message_is_over_the_bottom_of_the_grid_until_dismissed() {
    let mut app = App::new(SCREEN);
    app.space = Rect::from_min_max(pos2(220.0, 41.0), pos2(1020.0, 772.0));
    app.say(vec![problem("That folder is already in the library.", 0)]);
    let text = app.find("That folder is already in the library.");
    let dismiss = app.find("Dismiss");
    assert!(app.space.contains_rect(text.union(dismiss)));
    // Low in the middle, the button beside the words.
    assert!(text.min.y > 700.0, "{text}");
    assert!((text.union(dismiss).center().x - 620.0).abs() < 30.0);
    assert!(dismiss.left() > text.right());
    assert!((dismiss.center().y - text.center().y).abs() < 4.0);

    // A click on the card is not one on the picture under it.
    app.click(text.center());
    assert_eq!((app.behind, app.answers.len()), (0, 0));
    assert_eq!(app.ask("Dismiss"), [Answer::Dismiss(Of::Folders, 0)]);
    assert_eq!(app.behind, 0);
}

#[test]
fn what_was_found_is_imported_or_not() {
    let mut app = App::new(SCREEN);
    app.say(vec![offer(true)]);
    assert_eq!(app.ask("Import"), [Answer::Import]);
    assert_eq!(app.ask("No thanks"), [Answer::Decline]);
    // Not while a dialog for an export is open.
    app.say(vec![offer(false)]);
    assert_eq!(app.ask("Import"), []);
}

#[test]
fn the_latest_is_shown_and_how_many_more_there_are() {
    let mut app = App::new(SCREEN);
    let first = problem("The first thing.", 0);
    app.say(vec![first.clone()]);
    assert!(app.shows("The first thing."));
    assert!(!app.words.iter().any(|(text, _)| text.contains("more")));

    // Where it is listed does not say when it came.
    app.say(vec![offer(true), first.clone()]);
    assert!(app.shows("Import"));
    assert!(app.shows("1 more message"));
    let second = problem("The second thing.", 1);
    app.say(vec![first.clone(), second.clone(), offer(true)]);
    assert!(app.shows("The second thing."));
    assert!(app.shows("2 more messages"));
    assert_eq!(app.ask("Dismiss"), [Answer::Dismiss(Of::Folders, 1)]);

    // With it gone, the one before is back.
    app.say(vec![first, offer(true)]);
    assert!(app.shows("Import"));
    assert!(app.shows("1 more message"));
}

#[test]
fn progress_keeps_its_place_as_its_words_change() {
    let mut app = App::new(SCREEN);
    let busy = |done| Message::Busy(format!("Importing tags… {done} of 3"));
    app.say(vec![busy(1)]);
    assert!(app.shows("Importing tags… 1 of 3"));
    app.say(vec![problem("Something.", 0), busy(1)]);
    app.say(vec![problem("Something.", 0), busy(2)]);
    assert!(app.shows("Something."));
    app.say(vec![busy(3)]);
    assert!(app.shows("Importing tags… 3 of 3"));
    assert!(!app.shows("Dismiss"));
}

#[test]
fn it_fits_in_the_smallest_window_however_long_the_words() {
    let mut app = App::new(SMALLEST);
    // Panels on both sides leave the grid next to nothing.
    app.space = Rect::from_min_max(pos2(220.0, 41.0), pos2(240.0, 292.0));
    let long = "Could not add /a/very/long/path/to/a/folder. ".repeat(40);
    // Both ways round, to see each laid out.
    app.say(vec![offer(true)]);
    for (name, rect) in &app.words {
        let window = Rect::from_min_size(Pos2::ZERO, SMALLEST);
        assert!(window.contains_rect(*rect), "{name:?} at {rect}");
    }
    assert!(app.shows("Import") && app.shows("No thanks"));
    app.say(vec![offer(true), problem(&long, 0)]);
    let window = Rect::from_min_size(Pos2::ZERO, SMALLEST);
    assert!(!app.words.is_empty());
    for (text, rect) in &app.words {
        assert!(window.contains_rect(*rect), "{text:?} at {rect}");
    }
    // Cut off after a few rows.
    let message = app.find(&long);
    assert!(message.height() < 80.0, "{message}");
    assert!(app.find("Dismiss").top() > message.bottom());
}
