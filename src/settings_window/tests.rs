use eframe::egui::{
    self, Color32, Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape, TextStyle, pos2, vec2,
};

use super::library::shortened;
use super::*;
use crate::auto_tagging::Progress;
use crate::indexer::FolderStatus;
use crate::library::FolderId;
use crate::own_taggers::Own;
use crate::settings::{NORMAL, TagWith};
use crate::taggers::{BUILT_IN, Downloaded, Tagger};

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
    /// The controls of the last frame by what they are called, and where.
    named: Vec<(String, Rect)>,
    /// The taggers that the window is shown.
    downloaded: Vec<Downloaded>,
    downloading: Vec<(&'static Tagger, u8)>,
    stalled: Vec<(&'static Tagger, String)>,
    unfinished: Vec<(&'static Tagger, u64)>,
    failures: Vec<(&'static Tagger, String)>,
    untagged: Option<usize>,
    run: Option<Progress>,
    slow: bool,
    available: bool,
    tag_switch: bool,
    folders_off: Vec<FolderId>,
    /// The user's own taggers, and what is said of the files picked last.
    own: Vec<Own>,
    refused: Option<&'static str>,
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
            named: Vec::new(),
            downloaded: Vec::new(),
            downloading: Vec::new(),
            stalled: Vec::new(),
            unfinished: Vec::new(),
            failures: Vec::new(),
            untagged: Some(0),
            run: None,
            slow: false,
            available: true,
            tag_switch: false,
            folders_off: Vec::new(),
            own: Vec::new(),
            refused: None,
        };
        app.ctx.enable_accesskit();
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
            tag_switch: self.tag_switch,
            folders_off: &self.folders_off,
        };
        let tagging = TaggingView {
            available: self.available,
            slow: self.slow,
            downloaded: &self.downloaded,
            downloading: self.downloading.clone(),
            stalled: self.stalled.clone(),
            unfinished: &self.unfinished,
            deleting: &[],
            own: &self.own,
            choosing: false,
            refused: self.refused,
            failures: &self.failures,
            notices: &[],
            untagged: self.untagged,
            run: self.run,
            applying: None,
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            let shown = self.window.show(
                ui.ctx(),
                &mut self.settings,
                &library,
                &tagging,
                self.may_open,
            );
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
        if let Some(update) = output.platform_output.accesskit_update {
            self.named = update
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    let bounds = node.bounds()?;
                    let rect = Rect::from_min_max(
                        pos2(bounds.x0 as f32, bounds.y0 as f32),
                        pos2(bounds.x1 as f32, bounds.y1 as f32),
                    );
                    Some((node.label()?.to_owned(), rect))
                })
                .collect();
        }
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

    /// The controls of this name, from the top.
    fn called(&self, name: &str) -> Vec<Rect> {
        let mut found: Vec<Rect> = self
            .named
            .iter()
            .filter(|(label, _)| label == name)
            .map(|(_, rect)| *rect)
            .collect();
        found.sort_by(|a, b| a.top().total_cmp(&b.top()));
        found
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
fn back_and_forward_are_listed_for_each_system() {
    let listed = |command| {
        let groups = super::keys(command).into_iter();
        let keys = groups.flat_map(|(_, keys)| keys);
        keys.filter(|(does, _)| *does == "Back" || *does == "Forward")
            .map(|(_, key)| key)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        listed("Cmd"),
        ["Cmd [  or  Cmd Left", "Cmd ]  or  Cmd Right"]
    );
    assert_eq!(
        listed("Ctrl"),
        ["Ctrl [  or  Alt Left", "Ctrl ]  or  Alt Right"]
    );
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
fn videos_loop_until_turned_off_under_viewport() {
    let mut app = App::new();
    app.open();
    app.open_at("Viewport");
    assert!(app.shows("Loop videos"));
    assert!(app.settings.loop_videos);
    app.click(app.find("On").center());
    assert!(!app.settings.loop_videos);
    assert!(app.shows("Off"));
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
        "Automatic tagging",
        "Downloaded models",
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
        watched: false,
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

/// A tagger of [`BUILT_IN`] as downloaded, at so many bytes.
fn downloaded(at: usize, bytes: u64) -> Downloaded {
    Downloaded {
        tagger: &BUILT_IN[at],
        folder: Default::default(),
        bytes,
    }
}

/// The window on "Automatic tagging", with a folder of 36 pictures of which 29
/// are not tagged.
fn tagging() -> App {
    let mut app = App::new();
    app.folders = vec![folder(1, "/pictures/illustrations", 36, 0, true)];
    app.untagged = Some(29);
    app.open_at("Automatic tagging");
    app
}

#[test]
fn a_tagger_is_chosen_by_its_box_or_its_list() {
    let mut app = tagging();
    for words in [
        "Anime and illustrations",
        "Faster. Knows general tags, characters and ratings.",
        "WD EVA02 canary (0.7 GB)",
        "RAM++ (1.9 GB)",
        "Tag threshold",
        "Normal",
        "29 pictures are not tagged yet",
        "Download the chosen model first.",
        "Retag all pictures",
    ] {
        assert!(app.shows(words), "{words}");
    }
    // The second: the first is the section of that name.
    assert!(app.click(app.find_nth("General", 1).center()));
    assert_eq!(app.settings.tag_with, TagWith::General);
    // Its description chooses it too.
    let anime = app.find("Anime and illustrations");
    assert!(app.click(anime.center()));
    assert_eq!(app.settings.tag_with, TagWith::Anime);

    // From a list, which also chooses that list's box.
    app.settings.tag_with = TagWith::General;
    app.settle();
    app.click(app.find("WD EVA02 canary (0.7 GB)").center());
    app.settle();
    assert!(app.click(app.find("PixAI Tagger 1.0 (1 GB)").center()));
    assert_eq!(app.settings.tagger_id(), Some("pixai-v1"));
    assert_eq!(app.settings.general_tagger.id, "ram-plus");
}

#[test]
fn a_model_is_downloaded_from_beside_it_and_the_percentage_cancels() {
    let mut app = tagging();
    let buttons = app.called("Download");
    assert_eq!(buttons.len(), 2);
    app.asked.clear();
    app.click(buttons[1].center());
    assert_eq!(app.asked, [Asked::Download(&BUILT_IN[2])]);
    // Choosing what to tag with is left to the box.
    assert_eq!(app.settings.tag_with, TagWith::Anime);

    app.downloading = vec![(&BUILT_IN[2], 45)];
    app.settle();
    assert_eq!(app.called("Download").len(), 1);
    assert_eq!(app.ask("45%"), [Asked::CancelDownload(&BUILT_IN[2])]);

    app.downloading.clear();
    app.downloaded = vec![downloaded(2, 1_900_000_000)];
    app.settle();
    assert_eq!(app.called("Downloaded").len(), 1);

    app.failures = vec![(&BUILT_IN[0], "Not enough free disk space.".to_owned())];
    app.settle();
    assert!(app.shows("Not enough free disk space."));
}

#[test]
fn tagging_is_finished_and_paused_from_here() {
    let mut app = tagging();
    // Not without the model.
    assert_eq!(app.ask("Finish tagging"), []);
    assert_eq!(app.ask("Retag all"), []);
    app.downloaded = vec![downloaded(0, 655_000_000)];
    app.settle();
    assert!(!app.shows("Download the chosen model first."));
    assert_eq!(app.ask("Finish tagging"), [Asked::FinishTagging]);
    assert_eq!(app.ask("Retag all"), [Asked::RetagAll]);

    app.run = Some(Progress {
        done: 9,
        total: 29,
        ..Progress::default()
    });
    app.untagged = Some(20);
    app.settle();
    assert!(app.shows("20 pictures are not tagged yet"));
    assert_eq!(app.ask("Pause"), [Asked::PauseTagging]);
    assert_eq!(app.ask("Retag all"), []);
    // Only a run that waits can be stopped.
    assert!(app.called("Stop").is_empty());
    app.settings.tagging_paused = true;
    app.settle();
    // Not at once: it has just appeared where "Pause" was.
    let stop = app.called("Stop")[0].center();
    app.asked.clear();
    app.run(vec![Event::PointerMoved(stop)]);
    app.run(vec![button(stop, true)]);
    app.run(vec![button(stop, false)]);
    app.run(Vec::new());
    assert_eq!(app.asked, []);
    assert_eq!(app.ask("Resume"), [Asked::PauseTagging]);
    assert_eq!(app.ask("Stop"), [Asked::StopTagging]);
    // Also one that waits because the tagger failed.
    app.settings.tagging_paused = false;
    app.run = app.run.map(|run| Progress {
        failed: true,
        ..run
    });
    app.settle();
    assert_eq!(app.ask("Stop"), [Asked::StopTagging]);

    app.run = app.run.map(|run| Progress {
        retagging: true,
        ..run
    });
    app.settle();
    assert!(app.shows("Retagging, 20 pictures left"));
}

#[test]
fn only_folders_that_are_on_count() {
    let mut app = tagging();
    app.downloaded = vec![downloaded(0, 1)];
    app.folders_off = vec![FolderId(1)];
    app.untagged = Some(0);
    app.settle();
    assert!(app.shows("No folder is set to be tagged. Choose folders under Library."));
    assert_eq!(app.ask("Finish tagging"), []);
    assert_eq!(app.ask("Retag all"), []);

    app.folders_off.clear();
    app.settle();
    assert!(app.shows("No pictures are waiting to be tagged."));
    assert_eq!(app.ask("Finish tagging"), []);
    assert_eq!(app.ask("Retag all"), [Asked::RetagAll]);

    app.folders.clear();
    app.settle();
    assert!(app.shows("Add a folder under Library first."));
}

#[test]
fn the_threshold_is_taken_when_the_slider_is_let_go() {
    let mut app = tagging();
    let word = app.find("Normal");
    // The slider ends left of the word.
    let middle = pos2(word.center().x - 38.0 - 8.0 - 75.0, word.center().y);
    app.run(vec![Event::PointerMoved(middle)]);
    app.run(vec![button(middle, true)]);
    let further = middle + vec2(50.0, 0.0);
    assert!(!app.run(vec![Event::PointerMoved(further)]));
    app.run(Vec::new());
    assert!(app.shows("Fewer tags"));
    // Not until it is let go.
    assert_eq!(app.settings.threshold(BUILT_IN[0].id), NORMAL);
    assert!(app.run(vec![button(further, false)]));
    assert!(app.settings.threshold(BUILT_IN[0].id) > 65);
    assert!(app.settings.unapplied(BUILT_IN[0].id));
    // Only the chosen tagger's.
    assert_eq!(app.settings.threshold(BUILT_IN[1].id), NORMAL);
}

#[test]
fn only_without_a_graphics_card_is_tagging_said_to_be_slow() {
    let slow = "No graphics card to use was found, so tagging will be slow.";
    let mut app = tagging();
    assert!(!app.shows(slow));
    app.slow = true;
    app.settle();
    assert!(app.shows(slow));
    app.available = false;
    app.settle();
    assert!(app.shows("Not available on this computer"));
    assert!(!app.shows("Tag threshold"));
}

#[test]
fn downloaded_models_are_listed_and_deleted() {
    let mut app = App::new();
    app.open_at("Downloaded models");
    let nothing = "Nothing is downloaded yet. Choose a model under Automatic tagging.";
    assert!(app.shows(nothing));
    app.downloaded = vec![downloaded(0, 655_000_000), downloaded(3, 366_000_000)];
    app.settle();
    for words in [
        "2 models, 1 GB on this computer.",
        "WD EVA02 canary (0.7 GB)",
        "Anime and illustrations, in use",
        "JoyTag (0.4 GB)",
        "General",
        "Deleting a model keeps the tags it gave. You can download it again at any time.",
    ] {
        assert!(app.shows(words), "{words}");
    }
    app.asked.clear();
    app.click(app.find_nth("Delete", 1).center());
    assert_eq!(app.asked, [Asked::DeleteTagger(&BUILT_IN[3])]);
}

#[test]
fn unfinished_downloads_are_listed_with_the_room_they_take_and_deleted() {
    let mut app = App::new();
    app.open_at("Downloaded models");
    app.unfinished = vec![(&BUILT_IN[1], 312_000_000)];
    app.settle();
    for words in [
        "1 unfinished download, 0.3 GB on this computer.",
        "PixAI Tagger 1.0 (0.3 GB)",
        "Anime and illustrations, download not finished",
    ] {
        assert!(app.shows(words), "{words}");
    }
    app.downloaded = vec![downloaded(0, 655_000_000)];
    app.settle();
    assert!(app.shows("1 model and 1 unfinished download, 1 GB on this computer."));
    app.asked.clear();
    app.click(app.find_nth("Delete", 1).center());
    assert_eq!(app.asked, [Asked::DeleteTagger(&BUILT_IN[1])]);
}

#[test]
fn a_stalled_download_is_said_under_its_model() {
    let mut app = tagging();
    let words = "Nothing is arriving from example.org.";
    app.downloading = vec![(&BUILT_IN[0], 12)];
    app.settle();
    assert!(!app.shows(words));
    app.stalled = vec![(&BUILT_IN[0], words.to_owned())];
    app.settle();
    assert!(app.shows(words));
}

#[test]
fn each_folder_has_a_switch_for_tagging_new_pictures() {
    let mut app = App::new();
    app.folders = vec![
        folder(1, "/pictures/illustrations", 36, 0, true),
        folder(2, "/pictures/wallpapers", 12, 0, true),
    ];
    app.tag_switch = true;
    app.folders_off = vec![FolderId(2)];
    app.open();
    let words = "Tag new pictures automatically";
    app.asked.clear();
    app.click(app.find_nth(words, 0).center());
    assert_eq!(app.asked, [Asked::TagFolder(FolderId(1), false)]);
    app.asked.clear();
    app.click(app.find_nth(words, 1).center());
    assert_eq!(app.asked, [Asked::TagFolder(FolderId(2), true)]);
}

#[test]
fn a_download_moves_nothing_and_the_smallest_window_is_wide_enough() {
    let small = vec2(480.0, 320.0);
    for screen in [SCREEN, small] {
        let mut app = tagging();
        for _ in 0..3 {
            app.run_on(screen, Vec::new());
        }
        let places = |app: &App| {
            [
                app.find("Settings"),
                app.find("WD EVA02 canary (0.7 GB)"),
                app.find("RAM++ (1.9 GB)"),
            ]
            .map(|at| at.left())
        };
        let before = places(&app);
        // The two lists of models stand in line.
        assert_eq!(before[1], before[2]);
        // As wide as it is beside the other sections.
        let cross = app.called("Close settings (Esc)")[0];
        let button = app.called("Download")[1];
        assert!(button.right() < cross.right(), "{screen}: {button} {cross}");

        app.downloading = vec![(&BUILT_IN[2], 100)];
        for _ in 0..3 {
            app.run_on(screen, Vec::new());
        }
        assert_eq!(places(&app), before, "{screen}");
        assert_eq!(app.called("Close settings (Esc)")[0], cross, "{screen}");
    }
}

fn own_tagger(id: &str, name: &str, problem: Option<&str>) -> Own {
    Own {
        id: id.to_owned(),
        name: name.to_owned(),
        folder: Default::default(),
        problem: problem.map(str::to_owned),
    }
}

#[test]
fn files_of_ones_own_tagger_are_asked_for_by_its_box() {
    let mut app = tagging();
    assert!(app.shows("Choose the files of a tagger you already have."));
    assert_eq!(app.ask("Choose files…"), [Asked::ChooseTagger]);
    // So are they by its words while there is none, and nothing is chosen yet.
    assert_eq!(app.ask("Your own"), [Asked::ChooseTagger]);
    assert_eq!(app.settings.tag_with, TagWith::Anime);

    app.refused = Some("cat.onnx is not an ONNX file.");
    app.settle();
    assert!(app.shows("cat.onnx is not an ONNX file."));
}

#[test]
fn ones_own_tagger_is_chosen_and_removed_here() {
    let mut app = tagging();
    app.own = vec![
        own_tagger("own-a", "First", None),
        own_tagger("own-b", "Second", None),
    ];
    app.settle();
    assert!(app.shows("None chosen"));
    assert_eq!(app.ask("Your own"), []);
    assert_eq!(app.settings.tag_with, TagWith::Own);
    assert_eq!(app.settings.tagger_id(), Some("own-a"));
    app.settle();
    assert!(!app.shows("Choose the files of your tagger first."));
    app.click(app.find("First").center());
    app.settle();
    assert!(app.click(app.find("Second").center()));
    assert_eq!(app.settings.tagger_id(), Some("own-b"));
    app.settle();

    app.asked.clear();
    let remove = app.called("Remove from the list")[0];
    app.click(remove.center());
    assert_eq!(app.asked, [Asked::RemoveTagger(1)]);
}

#[test]
fn ones_own_tagger_whose_files_are_gone_says_so_and_cannot_run() {
    let mut app = tagging();
    let gone = "/x/model.onnx is not there any more.";
    app.own = vec![own_tagger("own-a", "First", Some(gone))];
    app.settings.choose_own("own-a");
    app.settle();
    assert!(app.shows(
        "/x/model.onnx is not there any more. Choose the files again, or remove it from the list."
    ));
    assert!(app.shows("Choose the files of your tagger first."));
    assert_eq!(app.ask("Finish tagging"), []);
}
