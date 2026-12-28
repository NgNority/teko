use eframe::egui::{
    self, Color32, Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape, TextStyle, pos2, vec2,
};

use super::library::shortened;
use super::*;
use crate::indexer::FolderStatus;
use crate::library::FolderId;

const SCREEN: egui::Vec2 = vec2(1280.0, 800.0);

/// A window of the app with only the settings in it, driven by events.
struct App {
    ctx: egui::Context,
    window: SettingsWindow,
    settings: Settings,
    /// The library that the window is shown.
    folders: Vec<FolderStatus>,
    failed: Option<&'static str>,
    notices: Vec<String>,
    busy: bool,
    /// What was asked for, over all frames.
    asked: Vec<Asked>,
    time: f64,
    may_open: bool,
    /// The keys and text that the last frame left for what is behind.
    left: Vec<Event>,
    /// The words the last frame drew, and where.
    words: Vec<(String, Rect)>,
}

impl App {
    fn new() -> Self {
        let mut app = Self {
            ctx: egui::Context::default(),
            window: SettingsWindow::default(),
            settings: Settings::default(),
            folders: Vec::new(),
            failed: None,
            notices: Vec::new(),
            busy: false,
            asked: Vec::new(),
            time: 0.0,
            may_open: true,
            left: Vec::new(),
            words: Vec::new(),
        };
        app.ctx.set_os(egui::os::OperatingSystem::Nix);
        app.run(Vec::new());
        app
    }

    /// One frame. Returns whether the settings are to be put to use.
    fn run(&mut self, events: Vec<Event>) -> bool {
        self.run_on(SCREEN, events)
    }

    fn run_on(&mut self, screen: egui::Vec2, events: Vec<Event>) -> bool {
        // Close enough together that a press and release are a click.
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut commit = false;
        let library = LibraryView {
            folders: &self.folders,
            failed: self.failed,
            activity: self.busy.then(|| "checking the folders".to_owned()),
            notices: &self.notices,
            can_choose: !self.busy,
            can_transfer: !self.busy,
            can_read_text: !self.busy,
            can_write_text: !self.busy,
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            let shown = self
                .window
                .show(ui.ctx(), &mut self.settings, &library, self.may_open);
            commit = shown.changed;
            self.asked.extend(shown.asked);
            self.left = ui.input(|input| {
                let events = input.events.iter();
                events
                    .filter(|event| {
                        matches!(event, Event::Key { pressed: true, .. } | Event::Text(_))
                    })
                    .cloned()
                    .collect()
            });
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
        commit
    }

    /// Opens the window and lets it find its size.
    fn open(&mut self) {
        self.run(vec![key(Key::Comma, Modifiers::COMMAND)]);
        self.settle();
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn find(&self, word: &str) -> Rect {
        let found = self.words.iter().find(|(text, _)| text == word);
        found
            .unwrap_or_else(|| panic!("{word:?} is not shown: {:?}", self.words))
            .1
    }

    fn shows(&self, word: &str) -> bool {
        self.words.iter().any(|(text, _)| text == word)
    }

    /// Opens the window on the section of this name.
    fn open_at(&mut self, section: &str) {
        self.open();
        self.click(self.find(section).center());
        self.settle();
    }

    /// Where these words are, `n` from the top.
    fn find_nth(&self, word: &str, n: usize) -> Rect {
        let mut found: Vec<Rect> = self
            .words
            .iter()
            .filter(|(text, _)| text == word)
            .map(|(_, rect)| *rect)
            .collect();
        found.sort_by(|a, b| a.top().total_cmp(&b.top()));
        found[n]
    }

    /// Clicks these words and returns what was asked for.
    fn ask(&mut self, word: &str) -> Vec<Asked> {
        self.asked.clear();
        self.click(self.find(word).center());
        std::mem::take(&mut self.asked)
    }

    /// Returns whether any of the frames had settings to put to use.
    fn click(&mut self, at: Pos2) -> bool {
        // Not soon enough after the last to be a double one.
        self.time += 1.0;
        let moved = self.run(vec![Event::PointerMoved(at)]);
        let pressed = self.run(vec![button(at, true)]);
        let released = self.run(vec![button(at, false)]);
        let after = self.run(Vec::new());
        moved || pressed || released || after
    }
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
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

#[test]
fn the_shortcut_opens_it_and_escape_closes_it() {
    let mut app = App::new();
    assert!(!app.window.is_open());
    app.run(vec![key(Key::Comma, Modifiers::COMMAND)]);
    assert!(app.window.is_open());
    app.settle();
    assert!(app.shows("Check for changes"));
    // Closing keeps the settings.
    assert!(app.run(vec![key(Key::Escape, Modifiers::NONE)]));
    assert!(!app.window.is_open());
}

#[test]
fn it_stays_shut_over_another_window() {
    let mut app = App::new();
    app.may_open = false;
    app.run(vec![key(Key::Comma, Modifiers::COMMAND)]);
    assert!(!app.window.is_open());
}

#[test]
fn no_keys_reach_what_is_behind_while_it_is_open() {
    let mut app = App::new();
    let keys = || {
        vec![
            key(Key::G, Modifiers::NONE),
            key(Key::H, Modifiers::NONE),
            key(Key::N, Modifiers::NONE),
            key(Key::ArrowLeft, Modifiers::NONE),
            key(Key::ArrowDown, Modifiers::NONE),
            key(Key::Enter, Modifiers::NONE),
            key(Key::Num3, Modifiers::COMMAND),
            key(Key::Z, Modifiers::COMMAND),
            Event::Text("/".to_owned()),
        ]
    };
    app.run(keys());
    assert_eq!(app.left, keys());
    let let_go = |app: &mut App| {
        app.run(
            keys()
                .into_iter()
                .filter_map(|event| match event {
                    Event::Key { key, modifiers, .. } => Some(Event::Key {
                        key,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers,
                    }),
                    _ => None,
                })
                .collect(),
        );
    };
    let_go(&mut app);

    app.open();
    app.run(keys());
    assert!(app.window.is_open());
    assert_eq!(app.left, []);
    // Nor the Esc that closes it, which would drop the selection.
    app.run(vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(!app.window.is_open());
    assert_eq!(app.left, []);

    let_go(&mut app);
    app.run(keys());
    assert_eq!(app.left, keys());
}

#[test]
fn a_click_outside_or_on_the_cross_closes_it() {
    let mut app = App::new();
    app.open();
    // Inside, on nothing.
    app.click(pos2(800.0, 500.0));
    assert!(app.window.is_open());
    assert!(app.click(pos2(40.0, 40.0)));
    assert!(!app.window.is_open());

    app.open();
    // The cross is at the right of the title.
    let title = app.find("Settings");
    let right = title.left() - 18.0 + SIZE.x;
    app.click(pos2(right - 24.0, title.center().y));
    assert!(!app.window.is_open());
}

#[test]
fn the_sections_change_what_is_shown() {
    let mut app = App::new();
    app.open();
    assert!(!app.shows("GIFs moving at once"));
    app.click(app.find("Viewport").center());
    assert!(app.shows("GIF preview frame rate"));
    assert!(app.shows("GIFs moving at once"));
    assert!(app.shows("20") && app.shows(" fps"));
    assert!(app.shows("100"));
    app.click(app.find("Shortcuts").center());
    assert!(app.shows("Ctrl ,"));
    assert!(app.shows("Ctrl Shift Z  or  Ctrl Y"));

    // The section last looked at is the one it opens on.
    app.run(vec![key(Key::Escape, Modifiers::NONE)]);
    app.open();
    assert!(app.shows("Ctrl ,"));
}

#[test]
fn a_mac_is_told_of_cmd() {
    let mut app = App::new();
    app.ctx.set_os(egui::os::OperatingSystem::Mac);
    app.open();
    app.click(app.find("Shortcuts").center());
    assert!(app.shows("Cmd ,"));
    assert!(!app.shows("Ctrl ,"));
}

#[test]
fn the_switch_turns_the_numbers_on() {
    let mut app = App::new();
    app.open_at("General");
    assert!(!app.settings.speed_and_memory);
    assert!(app.click(app.find("Off").center()));
    assert!(app.settings.speed_and_memory);
    assert!(app.shows("On"));
}

#[test]
fn recent_searches_are_listed_until_turned_off() {
    let mut app = App::new();
    app.open_at("General");
    assert!(app.settings.recent_searches);
    assert!(app.click(app.find("On").center()));
    assert!(!app.settings.recent_searches);
    assert!(!app.shows("On"));
}

#[test]
fn a_frame_rate_is_taken_when_the_slider_is_let_go() {
    let mut app = App::new();
    app.open();
    app.click(app.find("Viewport").center());
    let number = app.find("20");
    // The rail ends just left of the number.
    let rail = pos2(number.left() - 80.0, number.center().y);
    assert!(!app.run(vec![Event::PointerMoved(rail)]));
    assert!(!app.run(vec![button(rail, true)]));
    let further = rail + vec2(30.0, 0.0);
    assert!(!app.run(vec![Event::PointerMoved(further)]));
    let chosen = app.settings.preview_fps;
    assert_ne!(chosen, 20);
    assert!(app.run(vec![button(further, false)]));
    assert_eq!(app.settings.preview_fps, chosen);
    assert!(!app.run(Vec::new()));
}

#[test]
fn a_number_typed_for_the_gifs_is_kept() {
    let mut app = App::new();
    app.open();
    app.click(app.find("Viewport").center());
    app.click(app.find("100").center());
    app.run(vec![key(Key::A, Modifiers::COMMAND)]);
    app.run(vec![Event::Text("7".to_owned())]);
    assert!(app.run(vec![key(Key::Enter, Modifiers::NONE)]));
    assert_eq!(app.settings.moving_gifs, 7);
    // Opening it again does not round or change what was chosen.
    app.run(vec![key(Key::Escape, Modifiers::NONE)]);
    app.open();
    assert_eq!(app.settings.moving_gifs, 7);
}

#[test]
fn it_fits_the_smallest_window() {
    let mut app = App::new();
    let small = vec2(480.0, 320.0);
    app.run_on(small, vec![key(Key::Comma, Modifiers::COMMAND)]);
    for _ in 0..3 {
        app.run_on(small, Vec::new());
    }
    let screen = Rect::from_min_size(Pos2::ZERO, small);
    let words = [
        "Settings",
        "Library",
        "General",
        "Viewport",
        "Import and export",
        "Shortcuts",
    ];
    for word in words {
        assert!(screen.contains_rect(app.find(word)), "{word}");
    }
}

fn folder(id: i64, path: &str, files: usize, missing: usize, found: bool) -> FolderStatus {
    FolderStatus {
        id: FolderId(id),
        path: path.into(),
        files,
        missing,
        found,
    }
}

#[test]
fn it_opens_on_the_library_and_lists_its_folders() {
    let mut app = App::new();
    app.folders = vec![
        folder(1, "/pictures/illustrations", 36, 0, true),
        folder(2, "/pictures/wallpapers", 1, 2, true),
        folder(3, "/drive/photos", 0, 0, false),
    ];
    app.open();
    assert!(app.shows("/pictures/illustrations"));
    assert!(app.shows("36 pictures"));
    assert!(app.shows("1 picture, 2 missing"));
    assert!(app.shows("Not found, or cannot be read. Its tags are kept."));
}

/// `shortened` to so many characters.
fn to(width: usize, path: &str) -> String {
    shortened(path, |text| text.chars().count() <= width)
}

#[test]
fn a_long_path_loses_folders_from_its_middle() {
    let path = "/home/someone/pictures/collected/2024/wallpapers";
    assert_eq!(to(48, path), path);
    assert_eq!(to(41, path), "/home/someone/…/collected/2024/wallpapers");
    assert_eq!(to(30, path), "/home/…/2024/wallpapers");
    assert_eq!(to(16, path), "/…/wallpapers");
    // The name comes before the start.
    assert_eq!(to(12, path), "…/wallpapers");
}

#[test]
fn a_name_too_long_by_itself_loses_its_own_middle() {
    let path = "/pictures/a_very_long_folder_name_2024";
    assert_eq!(to(15, path), "a_very_…me_2024");
    assert_eq!(to(15, "a_very_long_folder_name_2024"), "a_very_…me_2024");
    assert_eq!(to(1, path), "…");
    assert_eq!(to(0, path), "…");
    assert_eq!(to(0, ""), "");
    // Cut between characters, not between their bytes.
    assert_eq!(to(5, "/絵/とても長いフォルダー"), "とて…ダー");
}

#[test]
fn a_share_keeps_its_server() {
    let path = "//server/share/pictures/collected/wallpapers";
    assert_eq!(to(30, path), "//server/share/…/wallpapers");
    assert_eq!(to(22, path), "//server/…/wallpapers");
    assert_eq!(to(12, path), "…/wallpapers");
}

#[cfg(windows)]
#[test]
fn a_windows_path_keeps_its_drive_or_share() {
    let path = r"C:\Users\someone\Pictures\collected\wallpapers";
    assert_eq!(to(31, path), r"C:\Users\…\collected\wallpapers");
    assert_eq!(to(18, path), r"C:\…\wallpapers");
    let shared = r"\\server\share\pictures\collected\wallpapers";
    assert_eq!(to(30, shared), r"\\server\share\…\wallpapers");
}

#[test]
fn folders_with_a_long_shared_start_are_told_apart() {
    let shared = format!("/{}", "a_long_folder_name/".repeat(8));
    let mut app = App::new();
    app.folders = vec![
        folder(1, &format!("{shared}illustrations"), 36, 0, true),
        folder(2, &format!("{shared}wallpapers"), 12, 0, true),
    ];
    // In the window at its full size, and in the smallest.
    for screen in [SCREEN, vec2(480.0, 320.0)] {
        app.run_on(screen, vec![key(Key::Comma, Modifiers::COMMAND)]);
        for _ in 0..3 {
            app.run_on(screen, Vec::new());
        }
        for name in ["illustrations", "wallpapers"] {
            let (path, at) = app
                .words
                .iter()
                .find(|(text, _)| text.ends_with(name))
                .unwrap_or_else(|| panic!("{name} is not shown: {:?}", app.words));
            assert!(path.contains('…'), "{path}");
            // All of it is drawn: egui has not cut it again.
            let font = TextStyle::Body.resolve(&app.ctx.global_style());
            let whole = app
                .ctx
                .fonts_mut(|fonts| fonts.layout_no_wrap(path.clone(), font, Color32::PLACEHOLDER));
            assert!((whole.size().x - at.width()).abs() < 1.0, "{path}");
            assert!(at.right() < screen.x, "{path}");
        }
        app.run_on(screen, vec![key(Key::Escape, Modifiers::NONE)]);
    }
}

#[test]
fn folders_are_added_checked_located_and_removed() {
    let mut app = App::new();
    app.folders = vec![
        folder(1, "/pictures/illustrations", 36, 0, true),
        folder(2, "/pictures/wallpapers", 12, 1, true),
    ];
    app.open();
    assert_eq!(app.ask("Add folder…"), [Asked::AddFolder]);
    assert_eq!(app.ask("Check for changes"), [Asked::CheckForChanges]);
    for (word, asked) in [
        ("Locate…", Asked::Locate(FolderId(2))),
        ("Remove", Asked::Remove(FolderId(2))),
    ] {
        app.asked.clear();
        app.click(app.find_nth(word, 1).center());
        assert_eq!(app.asked, [asked]);
    }
    assert!(app.window.is_open());

    // No second dialog for a folder while one is open.
    app.busy = true;
    app.settle();
    assert!(app.shows("checking the folders"));
    assert_eq!(app.ask("Add folder…"), []);
    assert_eq!(app.ask("Locate…"), []);
}

#[test]
fn what_could_not_be_done_is_said_in_the_library() {
    let mut app = App::new();
    app.notices = vec!["That folder is already in the library.".to_owned()];
    app.open();
    assert!(app.shows("That folder is already in the library."));
    assert_eq!(app.ask("Dismiss"), [Asked::Dismiss(0)]);
}

#[test]
fn a_library_that_did_not_open_is_said_to_be_so() {
    let mut app = App::new();
    app.failed = Some("it is damaged");
    app.open();
    assert!(app.shows("it is damaged"));
    assert!(!app.shows("Add folder…"));
    app.click(app.find("Import and export").center());
    assert!(app.shows("it is damaged"));
    assert!(!app.shows("Export library…"));
}

#[test]
fn the_library_is_exported_and_imported_from_here() {
    let mut app = App::new();
    app.open_at("Import and export");
    assert_eq!(app.ask("Export library…"), [Asked::ExportLibrary]);
    assert_eq!(app.ask("Import library…"), [Asked::ImportLibrary]);
    // Their own window goes over this one, which is here again after it.
    assert!(app.window.is_open());

    app.busy = true;
    app.settle();
    assert_eq!(app.ask("Export library…"), []);
    assert_eq!(app.ask("Export all…"), []);
}

#[test]
fn it_closes_for_text_files_so_that_how_they_go_can_be_seen() {
    for (word, asked) in [
        ("Import from text files…", Asked::ImportTextFiles),
        ("Export all…", Asked::ExportTextFiles),
    ] {
        let mut app = App::new();
        app.open_at("Import and export");
        app.asked.clear();
        // The settings are kept, as on any closing.
        assert!(app.click(app.find(word).center()));
        assert_eq!(app.asked, [asked]);
        assert!(!app.window.is_open());
    }
}
