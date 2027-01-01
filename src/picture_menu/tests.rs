use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{Modifiers, Rect, Shape};

use crate::library::{Library, PictureId, Rating, Records};
use crate::panels::Panels;
use crate::search::Vocabulary;
use crate::tagging::tests::library;
use crate::testing::TempDir;
use crate::thumbnails::Picture;

use super::*;

const SCREEN: egui::Vec2 = vec2(1280.0, 800.0);

/// A window of the app with the grid, its menu and the tags panel, over a real
/// library.
struct App {
    ctx: egui::Context,
    grid: Grid,
    selection: Selection,
    panel: Panel,
    menu: PictureMenu,
    files: Arc<[PathBuf]>,
    pictures: Vec<PictureId>,
    /// Whether the tags panel is shown.
    details: bool,
    time: f64,
    /// The words the last frame drew, and where.
    words: Vec<(String, Rect)>,
    chosen: Vec<Chosen>,
    /// How often the grid heard the keys for copying.
    copies: usize,
    /// A text box, as the search bar has, and whether it takes the focus.
    text: Option<(String, bool)>,
    dir: TempDir,
}

impl App {
    fn new(label: &str) -> Self {
        let dir = TempDir::new(label);
        let (made, pictures, files) = library(&dir, 30);
        drop(made);
        let ctx = egui::Context::default();
        ctx.set_os(egui::os::OperatingSystem::Nix);
        let panel = Panel::start(dir.path().join("library.db"), &ctx);
        let mut app = Self {
            ctx,
            grid: Grid::default(),
            selection: Selection::default(),
            panel,
            menu: PictureMenu::default(),
            files: Arc::from(files),
            pictures,
            details: false,
            time: 0.0,
            words: Vec::new(),
            chosen: Vec::new(),
            copies: 0,
            text: None,
            dir,
        };
        app.settle();
        app
    }

    /// One frame, in the order the app does things.
    fn run_with(&mut self, modifiers: Modifiers, events: Vec<Event>) {
        // Close enough together that a press and release are a click.
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)),
            time: Some(self.time),
            events: [vec![Event::ModifiersChanged(modifiers)], events].concat(),
            ..Default::default()
        };
        let vocabulary = Arc::new(Vocabulary::default());
        let mut output = self.ctx.run_ui(input, |ui| {
            self.menu.keys(ui.ctx());
            self.panel.written();
            let targets = Targets {
                files: &self.files,
                viewing: None,
                selection: &self.selection,
            };
            let shown = self.details || self.menu.is_open();
            self.panel.keys(ui.ctx(), targets, shown);
            if self.details {
                self.panel.show(
                    ui,
                    targets,
                    &vocabulary,
                    None,
                    &|_| None,
                    &mut Panels::default(),
                );
            } else {
                self.panel.hidden();
            }
            let right_clicked = egui::CentralPanel::default()
                .show(ui, |ui| {
                    if let Some((text, take)) = &mut self.text {
                        let response = ui.text_edit_singleline(text);
                        if std::mem::take(take) {
                            response.request_focus();
                        }
                    }
                    let shown = self
                        .grid
                        .show(ui, &self.files, &mut self.selection, |_| Picture::Loading);
                    self.copies += usize::from(shown.copy);
                    shown.menu
                })
                .inner;
            let around = Around {
                grid: &self.grid,
                files: &self.files,
                selection: &mut self.selection,
                panel: Some(&mut self.panel),
                export: true,
            };
            self.chosen
                .extend(self.menu.show(ui.ctx(), around, right_clicked));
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

    fn run(&mut self, events: Vec<Event>) {
        self.run_with(Modifiers::NONE, events);
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    /// Runs frames until `done`, as the library answers on its own thread.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "never {what}: {:?}",
                self.words
            );
            thread::sleep(Duration::from_millis(5));
            self.run(Vec::new());
        }
    }

    fn shows(&self, word: &str) -> bool {
        self.words.iter().any(|(text, _)| text == word)
    }

    /// The middle of the last place a word is drawn, which is in what is on
    /// top.
    fn find(&self, word: &str) -> Pos2 {
        let found = self.words.iter().rev().find(|(text, _)| text == word);
        found
            .unwrap_or_else(|| panic!("{word:?} is not shown: {:?}", self.words))
            .1
            .center()
    }

    /// The middle of a picture's cell, which shows its name.
    fn picture(&self, index: usize) -> Pos2 {
        let name = format!("{index:04}.png");
        let found = self.words.iter().find(|(text, _)| *text == name);
        found.expect("the picture is on screen").1.center()
    }

    fn click_with(&mut self, button: PointerButton, at: Pos2, modifiers: Modifiers) {
        // Not soon enough after the last to be a double one.
        self.time += 1.0;
        self.run_with(modifiers, vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            let event = Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers,
            };
            self.run_with(modifiers, vec![event]);
        }
        self.settle();
    }

    fn click(&mut self, at: Pos2) {
        self.click_with(PointerButton::Primary, at, Modifiers::NONE);
    }

    fn right_click(&mut self, at: Pos2) {
        self.click_with(PointerButton::Secondary, at, Modifiers::NONE);
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let event = Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        self.run_with(modifiers, vec![event]);
        self.settle();
    }

    fn selected(&self) -> Vec<usize> {
        self.selection.chosen().collect()
    }

    /// The rating and favorite of a picture, as the library has them.
    fn stored(&self, index: usize) -> (Option<Rating>, bool) {
        let library = Library::open(&self.dir.path().join("library.db")).unwrap();
        let picture = library.picture(self.pictures[index]).unwrap().unwrap();
        (picture.rating, picture.favorite)
    }

    /// Selects the first two pictures.
    fn select_two(&mut self) {
        let (first, second) = (self.picture(0), self.picture(1));
        self.click(first);
        self.click_with(PointerButton::Primary, second, Modifiers::COMMAND);
        assert_eq!(self.selected(), [0, 1]);
    }
}

#[test]
fn a_right_click_selects_an_unselected_picture_and_keeps_a_selection() {
    let mut app = App::new("menu-selects");
    app.select_two();
    app.right_click(app.picture(1));
    assert!(app.menu.is_open());
    assert_eq!(app.selected(), [0, 1]);
    for word in [
        "Open",
        "Enter",
        "G",
        "S",
        "Q",
        "E",
        "♡",
        "Tag automatically",
        "Remove automatic tags",
        reveal::LABEL,
        "Export tags to text files…",
    ] {
        assert!(app.shows(word), "{word:?} is not shown: {:?}", app.words);
    }
    assert!(!app.shows("☆"), "there are no stars in the menu");

    // On a picture that is not selected, the menu moves to it.
    app.right_click(app.picture(20));
    assert!(app.menu.is_open());
    assert_eq!(app.selected(), [20]);
}

#[test]
fn esc_or_a_click_elsewhere_closes_it_and_leaves_the_selection() {
    let mut app = App::new("menu-closes");
    app.select_two();
    app.right_click(app.picture(0));
    app.key(Key::Escape, Modifiers::NONE);
    assert!(!app.menu.is_open() && !app.shows("Open"));
    assert_eq!(app.selected(), [0, 1]);

    // A click on another picture only closes it.
    app.right_click(app.picture(0));
    app.click(app.picture(20));
    assert!(!app.menu.is_open() && !app.shows("Open"));
    assert_eq!(app.selected(), [0, 1]);
    // The next one selects it as usual.
    app.click(app.picture(20));
    assert_eq!(app.selected(), [20]);
    assert!(app.chosen.is_empty());

    // Keys for the grid do nothing to it while the menu is open.
    app.right_click(app.picture(20));
    app.key(Key::ArrowRight, Modifiers::NONE);
    app.key(Key::A, Modifiers::COMMAND);
    assert!(app.menu.is_open());
    assert_eq!(app.selected(), [20]);
}

#[test]
fn rating_and_favorite_work_with_the_panel_hidden_and_one_undo_takes_each_back() {
    let mut app = App::new("menu-rates");
    app.select_two();
    app.right_click(app.picture(0));
    app.click(app.find("S"));
    app.until("rated them", |app| {
        app.stored(1).0 == Some(Rating::Sensitive)
    });
    assert_eq!(app.stored(0).0, Some(Rating::Sensitive));
    assert!(app.menu.is_open(), "the menu stays to show what it did");
    app.click(app.find("♡"));
    app.until("made them favorites", |app| {
        app.shows("♥") && app.stored(1).1
    });
    assert!(app.stored(0).1);
    assert_eq!(app.selected(), [0, 1]);

    app.key(Key::Escape, Modifiers::NONE);
    app.key(Key::Z, Modifiers::COMMAND);
    app.until("took the favorite back", |app| !app.stored(1).1);
    assert!(!app.stored(0).1);
    assert_eq!(app.stored(0).0, Some(Rating::Sensitive));
    app.key(Key::Z, Modifiers::COMMAND);
    app.until("took the rating back", |app| app.stored(1).0.is_none());
    assert_eq!(app.stored(0).0, None);
}

#[test]
fn their_keys_work_while_the_menu_is_open() {
    let mut app = App::new("menu-keys");
    app.select_two();
    app.right_click(app.picture(0));
    app.key(Key::E, Modifiers::NONE);
    app.until("rated them", |app| {
        app.stored(1).0 == Some(Rating::Explicit)
    });
    app.key(Key::H, Modifiers::NONE);
    app.until("made them favorites", |app| app.shows("♥"));
    // Without the menu or the panel, they do nothing.
    app.key(Key::Escape, Modifiers::NONE);
    app.key(Key::G, Modifiers::NONE);
    app.key(Key::Z, Modifiers::COMMAND);
    app.until("undid the favorite", |app| !app.stored(1).1);
    assert_eq!(app.stored(1).0, Some(Rating::Explicit));
}

#[test]
fn a_rating_in_the_menu_is_the_one_in_the_panel() {
    let mut app = App::new("menu-panel");
    app.details = true;
    app.settle();
    app.right_click(app.picture(2));
    app.click(app.find("Q"));
    app.until("rated it", |app| app.shows("Rated questionable: 1 picture"));
    assert_eq!(app.stored(2).0, Some(Rating::Questionable));
    // The same again takes it off, as in the panel.
    app.click(app.find("Q"));
    app.until("took it off", |app| app.stored(2).0.is_none());
}

#[test]
fn open_is_the_right_clicked_picture_and_export_is_for_the_window() {
    let mut app = App::new("menu-open");
    app.select_two();
    app.right_click(app.picture(0));
    app.key(Key::Enter, Modifiers::NONE);
    assert_eq!(app.chosen, [Chosen::Open(0)]);
    assert!(!app.menu.is_open());

    app.right_click(app.picture(1));
    app.click(app.find("Open"));
    app.right_click(app.picture(1));
    app.click(app.find("Export tags to text files…"));
    assert_eq!(
        app.chosen,
        [Chosen::Open(0), Chosen::Open(1), Chosen::Export]
    );
    assert!(!app.menu.is_open());
    assert_eq!(app.selected(), [0, 1]);
}

#[test]
fn show_in_folder_is_for_the_right_clicked_picture_and_above_export() {
    let mut app = App::new("menu-reveal");
    app.select_two();
    app.right_click(app.picture(1));
    let (above, below) = (
        app.find(reveal::LABEL),
        app.find("Export tags to text files…"),
    );
    assert!(above.y < below.y);
    app.click(above);
    assert_eq!(app.chosen, [Chosen::Reveal(1)]);
    assert!(!app.menu.is_open());
    assert_eq!(app.selected(), [0, 1]);
}

#[test]
fn a_mac_takes_a_click_with_ctrl_for_a_right_click() {
    let mut app = App::new("menu-mac");
    app.ctx.set_os(egui::os::OperatingSystem::Mac);
    app.select_two();
    let control = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };
    app.click_with(PointerButton::Primary, app.picture(1), control);
    assert!(app.menu.is_open());
    assert_eq!(app.selected(), [0, 1]);
    // And on another picture, it moves the menu there.
    app.click_with(PointerButton::Primary, app.picture(20), control);
    assert!(app.menu.is_open());
    assert_eq!(app.selected(), [20]);
}

#[test]
fn tagging_and_taking_tags_off_are_for_the_window_and_close_the_menu() {
    let mut app = App::new("menu-tags");
    app.select_two();
    for (word, chosen) in [
        ("Tag automatically", Chosen::Tag),
        ("Remove automatic tags", Chosen::Untag),
    ] {
        app.right_click(app.picture(0));
        app.click(app.find(word));
        assert_eq!(app.chosen.pop(), Some(chosen));
        assert!(!app.menu.is_open());
        assert_eq!(app.selected(), [0, 1]);
    }
}

#[test]
fn the_copy_line_says_how_many_and_is_above_show_in_folder() {
    let mut app = App::new("menu-copy");
    let first = app.picture(0);
    app.right_click(first);
    let (copy, keys) = (app.find("Copy picture"), app.find("Ctrl+C"));
    assert!(copy.x < keys.x, "the shortcut is at the right");
    app.click(copy);
    assert_eq!(app.chosen, [Chosen::Copy]);
    assert!(!app.menu.is_open());

    app.select_two();
    app.right_click(app.picture(1));
    let (copy, below) = (app.find("Copy 2 pictures"), app.find(reveal::LABEL));
    assert!(copy.y < below.y);
    app.click(copy);
    assert_eq!(app.chosen, [Chosen::Copy, Chosen::Copy]);
    assert_eq!(app.selected(), [0, 1]);
}

#[test]
fn the_copy_line_calls_a_video_a_video() {
    let mut app = App::new("menu-copy-video");
    let (first, second) = (app.picture(0), app.picture(1));
    let mut files = app.files.to_vec();
    files[0].set_extension("mp4");
    app.files = Arc::from(files);
    app.settle();

    app.right_click(first);
    app.click(app.find("Copy video"));
    assert_eq!(app.chosen, [Chosen::Copy]);

    // A video and a picture.
    app.click(first);
    app.click_with(PointerButton::Primary, second, Modifiers::COMMAND);
    app.right_click(second);
    app.find("Copy 2 files");
}

#[test]
fn the_keys_for_copying_work_in_the_grid_and_in_the_menu() {
    let mut app = App::new("menu-copy-keys");
    app.select_two();
    // egui hears Ctrl+C and Cmd+C as this.
    app.run(vec![Event::Copy]);
    assert_eq!(app.copies, 1);

    app.right_click(app.picture(0));
    app.run(vec![Event::Copy]);
    app.settle();
    assert_eq!(app.chosen, [Chosen::Copy]);
    assert_eq!(app.copies, 1, "the grid does not copy as well");
    assert!(!app.menu.is_open());
    assert_eq!(app.selected(), [0, 1]);
}

#[test]
fn the_keys_for_copying_leave_a_text_box_alone() {
    let mut app = App::new("menu-copy-text");
    app.select_two();
    app.text = Some(("some words".to_owned(), true));
    app.settle();
    assert!(app.ctx.text_edit_focused());
    app.run(vec![Event::Copy]);
    assert_eq!(app.copies, 0);

    // A click in the grid gives the keys back to it.
    app.click(app.picture(20));
    app.run(vec![Event::Copy]);
    assert_eq!(app.copies, 1);
}
