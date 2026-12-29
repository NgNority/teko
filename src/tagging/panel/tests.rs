use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{Modifiers, PointerButton, Pos2, Rect, Shape, pos2};

use crate::testing::TempDir;

use crate::library::{Library, Records};
use crate::panels::{Panels, Side};
use crate::search::Word;

use super::super::tests::{library, tagged_by};
use super::*;

const SCREEN: egui::Vec2 = vec2(1280.0, 800.0);

/// A window of the app with only the panel in it, over a real library.
struct App {
    ctx: egui::Context,
    panel: Panel,
    panels: Panels,
    files: Arc<[PathBuf]>,
    selection: Selection,
    time: f64,
    /// The words the last frame drew, and where.
    words: Vec<(String, Rect)>,
    /// The boxes it filled, and with what.
    filled: Vec<(Rect, egui::Color32)>,
    vocabulary: Arc<Vocabulary>,
    /// What was last asked to be searched for.
    search: Option<ForSearch>,
    /// The file shown large, if one is, and the tag queued for the search.
    viewing: Option<usize>,
    queued: Option<(&'static str, bool)>,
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
            panels: Panels::default(),
            files: Arc::from(files),
            selection: Selection::default(),
            time: 0.0,
            words: Vec::new(),
            filled: Vec::new(),
            vocabulary: Arc::default(),
            search: None,
            viewing: None,
            queued: None,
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
        let vocabulary = Arc::clone(&self.vocabulary);
        let targets = Targets {
            files: &self.files,
            viewing: self.viewing,
            selection: &self.selection,
        };
        let queued = self.queued;
        let queued = move |name: &str| {
            let (tag, exclude) = queued?;
            (tag == name).then_some(exclude)
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            self.panel.written();
            self.panel.manage(ui.ctx(), &vocabulary);
            if !self.panel.managing() {
                self.panel.keys(ui.ctx(), targets, true);
            }
            let asked = self
                .panel
                .show(ui, targets, &vocabulary, None, &queued, &mut self.panels);
            self.search = asked.search.or(self.search.take());
        });
        // There is no GPU to give the font texture to.
        output.textures_delta.clear();
        self.filled = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Rect(shape) => Some((shape.rect, shape.fill)),
                _ => None,
            })
            .collect();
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

    /// Whether something is filled with the colour of a pressed button behind
    /// `at`.
    fn lit(&mut self, at: Pos2) -> bool {
        let blue = self.ctx.global_style().visuals.selection.bg_fill;
        self.run(Vec::new());
        self.filled
            .iter()
            .any(|&(rect, fill)| fill == blue && rect.contains(at))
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

    fn starts(&self, words: &str) -> bool {
        self.words.iter().any(|(text, _)| text.starts_with(words))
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

    fn right_click(&mut self, at: Pos2) {
        self.time += 1.0;
        self.run(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            self.run(vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        // The menu is measured in its first frame, and seen from the next.
        self.run(Vec::new());
    }

    /// Gives the picture the tag, through the tag box, and leaves the box.
    fn tag(&mut self, tag: &str) {
        let box_ = self.find("Add tags (T)").center();
        self.click(box_);
        self.run(vec![Event::Text(tag.to_owned())]);
        self.run(vec![key(Key::Enter)]);
        self.click(pos2(100.0, 100.0));
        self.until("added the tag", |app| app.shows(tag));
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

    let edge = SCREEN.x - Side::Tags.starting();
    app.drag(pos2(edge, 400.0), pos2(SCREEN.x - 20.0, 400.0));
    let narrow = SCREEN.x - Side::Tags.narrowest();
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

#[test]
fn a_tag_with_its_buttons_and_percentage_fits_at_the_narrowest_width() {
    let mut app = App::new("panel-narrow-one", 1);
    let file = app._dir.path().join("library.db");
    let mut library = Library::open(&file).unwrap();
    let pictures: Vec<_> = library.pictures().unwrap().iter().map(|p| p.id).collect();
    let long = "a_tag_with_a_name_too_long_for_the_narrowest_panel";
    tagged_by(&mut library, "wd", &pictures, &[(long, 1.0)], &[]);
    app.selection.only(0);
    app.until("showed the tag", |app| app.shows("100%"));
    let edge = SCREEN.x - Side::Tags.starting();
    app.drag(pos2(edge, 400.0), pos2(SCREEN.x - 20.0, 400.0));

    let narrow = SCREEN.x - Side::Tags.narrowest();
    let (add, leave_out) = (app.find("+"), app.find("−"));
    let (name, sure) = (app.find(long), app.find("100%"));
    assert!(narrow <= add.left() && add.right() < leave_out.left());
    assert!(leave_out.right() < name.left() && name.right() < sure.left());
    // Cut short, but not to nothing.
    assert!(name.width() > 40.0, "{name}");
    // The cross that removes the tag is after it.
    assert!(sure.right() < SCREEN.x - f32::from(MARGIN) - SCROLL_BAR - 22.0);
}

/// Where the cross of the window for managing tags is.
const CROSS: Pos2 = pos2(
    (SCREEN.x + 760.0) / 2.0 - 24.0,
    (SCREEN.y - 500.0) / 2.0 + 22.0,
);

/// One picture with the tag `hat`, shown in the panel.
fn with_a_tag(label: &str) -> App {
    let mut app = App::new(label, 1);
    app.selection.only(0);
    app.until("showed the file", |app| app.shows("No tags yet."));
    app.tag("hat");
    app
}

/// What the panel asks for when `hat` is wanted in the search.
fn hat(exclude: bool, button: bool) -> ForSearch {
    ForSearch {
        tag: "hat".to_owned(),
        exclude,
        button,
    }
}

#[test]
fn a_tag_has_buttons_for_the_search_unless_several_pictures_are_selected() {
    let mut app = with_a_tag("panel-buttons");
    let (add, leave_out) = (app.find("+"), app.find("−"));
    let name = app.find("hat");
    assert!(add.right() < leave_out.left() && leave_out.right() < name.left());
    app.click(add.center());
    assert_eq!(app.search.take(), Some(hat(false, true)));
    app.click(leave_out.center());
    assert_eq!(app.search.take(), Some(hat(true, true)));

    // With the picture shown large, the button of a queued tag is blue.
    app.viewing = Some(0);
    app.run(Vec::new());
    app.run(vec![Event::PointerMoved(pos2(100.0, 100.0))]);
    assert!(!app.lit(add.center()) && !app.lit(leave_out.center()));
    app.queued = Some(("hat", false));
    assert!(app.lit(add.center()) && !app.lit(leave_out.center()));
    app.queued = Some(("hat", true));
    assert!(!app.lit(add.center()) && app.lit(leave_out.center()));
}

#[test]
fn several_selected_pictures_get_no_buttons_for_the_search() {
    let mut app = App::new("panel-no-buttons", 2);
    app.selection.only(0);
    app.selection.toggle(1);
    app.until("showed both", |app| app.shows("2 pictures"));
    let box_ = app.find("Add tags (T)").center();
    app.click(box_);
    app.run(vec![Event::Text("hat".to_owned())]);
    app.run(vec![key(Key::Enter)]);
    app.click(pos2(100.0, 100.0));
    app.until("added the tag", |app| app.shows("hat"));
    assert!(!app.shows("+") && !app.shows("−"));
}

#[test]
fn a_right_click_on_a_tag_of_the_panel_offers_the_search_and_editing_it() {
    let mut app = with_a_tag("panel-menu");
    let row = app.find("hat").center();
    app.right_click(row);
    app.click(app.find("Add to the search").center());
    assert_eq!(app.search.take(), Some(hat(false, false)));
    // Gone from the next frame on.
    app.run(Vec::new());
    assert!(!app.shows("Add to the search"));

    app.right_click(row);
    app.click(app.find("Leave out of the search").center());
    assert_eq!(app.search.take(), Some(hat(true, false)));

    app.right_click(row);
    app.click(app.find("Edit this tag…").center());
    assert!(app.panel.managing());
    app.until("opened the tag", |app| app.starts("On 1 picture."));
    assert!(app.shows("Manage tags"));
    assert_eq!(app.search, None);
}

#[test]
fn the_window_closes_at_escape_its_cross_and_a_click_outside() {
    let mut app = with_a_tag("panel-close");
    let ctx = app.ctx.clone();
    let open = |app: &mut App| {
        app.panel.open_manager(&ctx, Some("hat".to_owned()));
        app.until("opened the tag", |app| app.starts("On 1 picture."));
    };

    open(&mut app);
    app.run(vec![key(Key::Escape)]);
    assert!(!app.panel.managing());

    open(&mut app);
    app.click(CROSS);
    assert!(!app.panel.managing());

    open(&mut app);
    app.click(pos2(20.0, 400.0));
    assert!(!app.panel.managing());

    // From a text box, the first Esc only leaves the box.
    open(&mut app);
    app.click(app.find("Filter tags").center());
    app.run(vec![key(Key::Escape)]);
    assert!(app.panel.managing());
    app.run(vec![key(Key::Escape)]);
    assert!(!app.panel.managing());
}

#[test]
fn keys_do_not_reach_what_is_behind_the_window_but_undo_still_works() {
    let mut app = with_a_tag("panel-keys");
    let ctx = app.ctx.clone();
    app.panel.open_manager(&ctx, Some("hat".to_owned()));
    app.until("opened the tag", |app| app.starts("On 1 picture."));

    // H would make the picture a favorite.
    app.run(vec![key(Key::H)]);
    let left = app.ctx.input(|input| !input.events.is_empty());
    assert!(!left, "a key was left for the grid");

    app.run(vec![Event::Key {
        key: Key::Z,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    }]);
    app.until("took the tag back", |app| app.starts("On 0 pictures."));
    app.run(vec![key(Key::Escape)]);
    app.until("showed the panel again", |app| app.shows("No tags yet."));
    assert!(app.shows("♡"));
}

#[test]
fn the_list_scrolls_to_the_tag_to_edit() {
    let mut app = with_a_tag("panel-reveal");
    let words = (0..200).map(|number| Word {
        name: format!("tag_{number:03}"),
        category: Category::General,
        count: 1,
        aliases: Vec::new(),
    });
    let hat = Word {
        name: "hat".to_owned(),
        category: Category::General,
        count: 1,
        aliases: Vec::new(),
    };
    app.vocabulary = Arc::new(Vocabulary {
        tags: words.chain([hat]).collect(),
        ..Vocabulary::default()
    });
    let ctx = app.ctx.clone();
    app.panel.open_manager(&ctx, Some("hat".to_owned()));
    app.until("opened the tag", |app| app.starts("On 1 picture."));
    // In the list, which is left of the middle, as well as beside it.
    assert!(
        app.places("hat")
            .iter()
            .any(|rect| rect.left() < SCREEN.x / 2.0 - 140.0),
        "{:?}",
        app.places("hat")
    );
    assert!(!app.shows("tag_000"));
}

/// Where a tagger's marks are written.
fn marks(app: &App) -> Vec<&str> {
    let words = app.words.iter().map(|(word, _)| word.as_str());
    words
        .filter(|word| word.ends_with('%') || *word == "by tagger")
        .collect()
}

#[test]
fn a_click_on_a_percentage_or_on_by_tagger_keeps_what_a_tagger_gave() {
    let mut app = App::new("panel-sure", 2);
    let file = app._dir.path().join("library.db");
    let mut library = Library::open(&file).unwrap();
    let pictures: Vec<_> = library.pictures().unwrap().iter().map(|p| p.id).collect();
    let rating = [(Rating::Sensitive, 0.9)];
    tagged_by(&mut library, "wd", &pictures, &[("cat", 0.88)], &rating);
    app.selection.only(0);
    app.until("showed the tag", |app| app.shows("cat"));
    assert_eq!(marks(&app), ["by tagger", "88%"]);
    // The mark is between the name and the button that removes the tag.
    let (name, sure) = (app.find("cat"), app.find("88%"));
    assert!(name.right() < sure.left() && sure.right() < SCREEN.x - 22.0);

    app.click(sure.center());
    app.until("kept it", |app| app.shows("Kept cat on 1 picture"));
    assert!(app.shows("cat"));
    assert_eq!(marks(&app), ["by tagger"]);
    app.click(app.undo("0000.png"));
    app.until("undid it", |app| app.shows("88%"));

    app.click(app.find("by tagger").center());
    app.until("kept the rating", |app| {
        app.shows("Kept the sensitive rating on 1 picture")
    });
    assert_eq!(marks(&app), ["88%"]);
    app.click(app.undo("0000.png"));
    app.until("undid it", |app| app.shows("by tagger"));
    // The rating's own button keeps it too, rather than take it off.
    app.click(app.find("Sensitive").center());
    app.until("kept the rating", |app| marks(app) == ["88%"]);
    let library = Library::open(&file).unwrap();
    let picture = library.picture(pictures[0]).unwrap().unwrap();
    assert_eq!(picture.rating, Some(Rating::Sensitive));

    // With several pictures, no percentage and no mark.
    app.selection.toggle(1);
    app.until("showed both", |app| app.shows("2 pictures"));
    app.until("read both", |app| marks(app).is_empty());
}

#[test]
fn a_deleted_tag_is_listed_and_restored_from_the_window() {
    let mut app = with_a_tag("panel-restore");
    let ctx = app.ctx.clone();
    app.panel.open_manager(&ctx, Some("hat".to_owned()));
    app.until("opened the tag", |app| app.starts("On 1 picture."));
    app.until("counted the deleted tags", |app| app.shows("0"));

    app.click(app.find("Delete tag…").center());
    app.until("asked first", |app| {
        app.shows("You can restore it from Deleted tags.")
    });
    app.click(app.find("Delete").center());
    app.until("deleted it", |app| app.shows("Deleted hat from 1 picture"));
    app.click(app.find("Deleted tags").center());
    app.until("listed it", |app| app.shows("Restore"));
    assert!(app.shows("hat"));
    assert!(app.shows("1 picture"));

    app.click(app.find("Restore").center());
    app.until("restored it", |app| {
        app.shows("Restored hat to 1 picture") && app.shows("No deleted tags.")
    });
    app.run(vec![key(Key::Escape)]);
    app.until("showed it on the picture", |app| {
        app.shows("hat") && !app.shows("No tags yet.")
    });
}

#[test]
fn tags_are_merged_from_the_merged_list_and_the_merge_removed_with_its_cross() {
    let mut app = with_a_tag("panel-merged");
    app.tag("cap");
    let word = |name: &str, aliases: &[&str]| Word {
        name: name.to_owned(),
        category: Category::General,
        count: 1,
        aliases: aliases.iter().map(|&alias| alias.to_owned()).collect(),
    };
    // The app makes a new one after every change to the tags.
    let vocabulary = |tags: Vec<Word>| {
        Arc::new(Vocabulary {
            tags,
            ..Vocabulary::default()
        })
    };
    app.vocabulary = vocabulary(vec![word("cap", &[]), word("hat", &[])]);
    let ctx = app.ctx.clone();
    app.panel.open_manager(&ctx, Some("hat".to_owned()));
    app.until("opened the tag", |app| app.starts("On 1 picture."));
    app.click(app.find("Merged tags").center());
    app.until("listed none", |app| app.shows("No merged tags."));

    let hint = "Add tags to merge ...";
    app.click(app.find(hint).center());
    app.run(vec![Event::Text("cap".to_owned())]);
    app.run(vec![key(Key::Enter)]);
    // Only an empty box says what goes in it.
    app.until("put it in the box", |app| {
        app.shows("cap") && !app.shows(hint)
    });
    app.click(app.find("The tag to keep").center());
    app.run(vec![Event::Text("hat".to_owned())]);
    app.run(Vec::new());
    app.click(app.find("Merge…").center());
    app.until("asked first", |app| app.shows("Merge cap into hat?"));
    app.click(app.find("Merge").center());
    app.until("merged them", |app| {
        app.shows("Merged cap into hat (1 picture)")
    });
    app.vocabulary = vocabulary(vec![word("hat", &["cap"])]);
    app.until("listed it", |app| app.shows("was on 1 picture"));
    // The box is empty again.
    assert!(app.shows(hint));
    assert!(!app.shows("Add more"));

    // The cross is at the end of the line.
    let cross = |app: &App| pos2(CROSS.x - 9.0, app.find("cap").center().y);
    app.click(cross(&app));
    app.until("asked first", |app| {
        app.shows("Remove the merge of cap into hat?")
    });
    app.run(vec![key(Key::Escape)]);
    app.until("took the question back", |app| {
        !app.shows("Remove the merge of cap into hat?")
    });
    assert!(app.panel.managing());

    app.click(cross(&app));
    app.until("asked again", |app| app.shows("Remove merge"));
    app.click(app.find("Remove merge").center());
    app.until("removed it", |app| {
        app.shows("Removed the merge of cap into hat (1 picture)")
    });
    app.vocabulary = vocabulary(vec![word("cap", &[]), word("hat", &[])]);
    app.until("listed none", |app| app.shows("No merged tags."));
    let library = Library::open(&app._dir.path().join("library.db")).unwrap();
    let names = library.tags().unwrap();
    let names: Vec<_> = names.iter().map(|tag| tag.name.as_str()).collect();
    assert_eq!(names, ["cap", "hat"]);
}
