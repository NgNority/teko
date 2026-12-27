use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{Event, PointerButton, Pos2, Rect};

use super::*;
use crate::indexer::Listing;
use crate::library::{ContentHash, Kind, Library, NewPicture, RelativePath, Source};
use crate::testing::TempDir;

/// The search bar and the sidebar in a window, driven by events. The library
/// has one picture tagged `solo`, and a saved search for it.
struct Window {
    ctx: egui::Context,
    bar: SearchBar,
    sidebar: Sidebar,
    /// Each piece of text drawn in the last frame, and where.
    texts: Vec<(String, Rect)>,
    time: f64,
    _dir: TempDir,
}

impl Window {
    fn new(label: &str) -> Self {
        let dir = TempDir::new(label);
        let root = dir.path().join("pictures");
        let database = dir.path().join("library.db");
        let mut library = Library::open(&database).unwrap();
        library
            .edit(|edit| {
                let folder = edit.add_folder(&root)?;
                let picture = edit.add_picture(&NewPicture {
                    hash: ContentHash::of(b"a"),
                    size: 100,
                    width: 10,
                    height: 10,
                    kind: Kind::Png,
                    duration: None,
                    added: None,
                })?;
                let path = RelativePath::new(Path::new("a.png")).unwrap();
                edit.record_file(folder, &path, picture, 0)?;
                let tag = edit.tag_for("solo", Category::General)?;
                edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
                edit.save_search("Alone", "solo order:name")
            })
            .unwrap();

        let ctx = egui::Context::default();
        let mut bar = SearchBar::new(database.clone(), None, &ctx);
        bar.listing(Arc::new(Listing {
            files: [root.join("a.png")].into(),
            marks: Vec::new(),
        }));
        let sidebar = Sidebar::new(database, &ctx);
        let mut window = Self {
            ctx,
            bar,
            sidebar,
            texts: Vec::new(),
            time: 0.0,
            _dir: dir,
        };
        window.until("Alone");
        window.until("solo");
        window
    }

    fn run(&mut self, events: Vec<Event>) {
        self.time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.bar.update();
        let (bar, sidebar) = (&mut self.bar, &mut self.sidebar);
        let mut output = self.ctx.run_ui(input, |ui| sidebar.show(ui, bar, None));
        // There is no GPU to give the font texture to.
        output.textures_delta.clear();
        self.texts.clear();
        for clipped in &output.shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                let rect = text.visual_bounding_rect();
                self.texts.push((text.galley.text().to_owned(), rect));
            }
        }
    }

    fn place(&self, text: &str) -> Option<Pos2> {
        let found = self.texts.iter().find(|(drawn, _)| drawn == text);
        found.map(|(_, rect)| rect.center())
    }

    #[track_caller]
    fn until(&mut self, text: &str) {
        let start = Instant::now();
        while self.place(text).is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "no {text:?} in {:?}",
                self.texts
            );
            thread::sleep(Duration::from_millis(2));
            self.run(Vec::new());
        }
    }

    /// For what happens off the window's thread.
    #[track_caller]
    fn wait(&mut self, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            thread::sleep(Duration::from_millis(2));
            self.run(Vec::new());
        }
    }

    #[track_caller]
    fn click(&mut self, text: &str) {
        let at = self.place(text);
        let at = at.unwrap_or_else(|| panic!("no {text:?} in {:?}", self.texts));
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.run(vec![Event::PointerMoved(at)]);
        self.run(vec![button(true)]);
        self.run(vec![button(false)]);
        self.run(Vec::new());
    }

    fn key(&mut self, key: Key) {
        self.run(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
    }
}

#[test]
fn a_tag_is_added_or_left_out_and_a_saved_search_is_run() {
    let mut window = Window::new("sidebar-tags");
    window.click("solo");
    assert_eq!(window.bar.text(), "solo");
    window.click("−");
    assert_eq!(window.bar.text(), "-solo");
    window.click("+");
    assert_eq!(window.bar.text(), "solo");
    window.click("Alone");
    assert_eq!(window.bar.text(), "solo order:name");
}

#[test]
fn the_current_search_is_saved_under_a_typed_name() {
    let mut window = Window::new("sidebar-save");
    window.click("solo");
    window.click("Save");
    window.run(vec![Event::Text("Mine".to_owned())]);
    window.key(Key::Enter);
    window.wait(|window| window.sidebar.saved.state().searches.len() == 2);
    assert_eq!(window.sidebar.saved.state().searches[1].search, "solo");
}

#[test]
fn a_saved_search_is_replaced_renamed_and_deleted() {
    let mut window = Window::new("sidebar-manage");
    let saved = |window: &Window| {
        let searches = window.sidebar.saved.state().searches;
        let searches = searches.iter();
        searches
            .map(|saved| format!("{}={}", saved.name, saved.search))
            .collect::<Vec<_>>()
    };
    // Saving under a name in use offers to replace what it holds.
    window.click("solo");
    window.click("Save");
    window.run(vec![Event::Text("Alone".to_owned())]);
    window.click("Replace");
    window.wait(|window| saved(window) == ["Alone=solo"]);

    window.click("…");
    window.click("Rename");
    window.run(vec![Event::Text(" again".to_owned())]);
    window.click("Rename");
    window.wait(|window| saved(window) == ["Alone again=solo"]);

    window.until("Alone again");
    window.click("…");
    window.click("Delete");
    window.click("Delete “Alone again”");
    window.until("None yet.");
}

#[test]
fn escape_leaves_the_name_box_without_saving() {
    let mut window = Window::new("sidebar-escape");
    window.click("solo");
    window.click("Save");
    window.run(vec![Event::Text("Never".to_owned())]);
    window.key(Key::Escape);
    assert!(window.sidebar.naming.is_none());
    let left = window.ctx.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, Event::Key { .. }))
    });
    assert!(!left, "the grid would have had the Esc too");
    assert_eq!(window.sidebar.saved.state().searches.len(), 1);
}
