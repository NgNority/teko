use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};

use super::*;
use crate::indexer::Listing;
use crate::library::{ContentHash, Edit, Kind, Library, NewPicture, RelativePath, Source};
use crate::panels::Panels;
use crate::testing::TempDir;

/// The search bar and the sidebar in a window, driven by events, as the app
/// draws them. The library has one picture tagged `solo` and `smile`, and a
/// saved search for it.
struct Window {
    ctx: egui::Context,
    bar: SearchBar,
    sidebar: Sidebar,
    /// Whether the sidebar lists the latest searches.
    recent: bool,
    /// What was last asked of the window for managing tags.
    manage: Option<Manage>,
    /// Each piece of text drawn in the last frame, and where.
    texts: Vec<(String, Rect)>,
    time: f64,
    dir: TempDir,
}

impl Window {
    fn new(label: &str) -> Self {
        Self::with(label, |_| Ok(()))
    }

    /// With `more` done to the library before the window reads it.
    fn with(label: &str, more: impl FnOnce(&Edit) -> crate::library::Result<()>) -> Self {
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
                for tag in ["solo", "smile"] {
                    let tag = edit.tag_for(tag, Category::General)?;
                    edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
                }
                edit.save_search("Alone", "solo order:name")?;
                more(edit)
            })
            .unwrap();

        let ctx = egui::Context::default();
        let mut bar = SearchBar::new(database, Some(dir.path().join("searches.txt")), &ctx);
        bar.listing(Arc::new(Listing {
            files: [root.join("a.png")].into(),
            marks: Vec::new(),
        }));
        let sidebar = Sidebar::default();
        let mut window = Self {
            ctx,
            bar,
            sidebar,
            recent: true,
            manage: None,
            texts: Vec::new(),
            time: 0.0,
            dir,
        };
        window.until("solo");
        // Saved searches are read on a thread of their own.
        window.wait(|window| !window.bar.saved_menu().searches().is_empty());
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
        let (bar, sidebar, recent) = (&mut self.bar, &mut self.sidebar, self.recent);
        let manage = &mut self.manage;
        let mut output = self.ctx.run_ui(input, |ui| {
            egui::Panel::top("search").show(ui, |ui| bar.show(ui, None));
            if let Some(asked) = sidebar.show(ui, bar, None, recent, &mut Panels::default()) {
                *manage = Some(asked);
            }
        });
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
        self.click_at(at);
    }

    fn click_at(&mut self, at: Pos2) {
        self.press(at, PointerButton::Primary);
    }

    /// Where a tag is in the list of common ones, and not in the search box.
    #[track_caller]
    fn listed(&self, tag: &str) -> Pos2 {
        let heading = self.place("Common tags").unwrap();
        let found = self
            .texts
            .iter()
            .find(|(drawn, rect)| drawn == tag && rect.top() > heading.y);
        let found = found.unwrap_or_else(|| panic!("no {tag:?} in {:?}", self.texts));
        found.1.center()
    }

    #[track_caller]
    fn right_click(&mut self, tag: &str) {
        let at = self.listed(tag);
        self.press(at, PointerButton::Secondary);
        // The menu is measured in its first frame, and seen from the next.
        self.run(Vec::new());
    }

    fn press(&mut self, at: Pos2, which: PointerButton) {
        // Not soon enough after the last to be a double one.
        self.time += 1.0;
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: which,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.run(vec![Event::PointerMoved(at)]);
        self.run(vec![button(true)]);
        self.run(vec![button(false)]);
        self.run(Vec::new());
    }

    /// The tag's button that adds it to the search, or leaves it out.
    #[track_caller]
    fn refine(&mut self, tag: &str, button: &str) {
        // The lowest, as a past search may read the same.
        let found = self.texts.iter().filter(|(drawn, _)| drawn == tag);
        let line = found.map(|(_, rect)| rect.center().y).reduce(f32::max);
        let line = line.expect("the tag is listed");
        let at = self
            .texts
            .iter()
            .find(|(drawn, rect)| drawn == button && (rect.center().y - line).abs() < 8.0);
        let at = at.expect("the tag has the button").1.center();
        self.click_at(at);
    }

    /// Opens the list of saved searches, or closes it.
    fn bookmark(&mut self) {
        // The button has an icon, so it is found beside the sort picker.
        let picker = self.place("Folder order").expect("the sort picker");
        self.click_at(pos2(self.picker_left(picker) - 20.0, picker.y));
    }

    fn picker_left(&self, picker: Pos2) -> f32 {
        let found = self.texts.iter().find(|(drawn, _)| drawn == "Folder order");
        let left = found.map_or(picker.x, |(_, rect)| rect.left());
        left - self.ctx.global_style().spacing.button_padding.x
    }

    /// The past searches listed in the sidebar, the top one first.
    fn past(&self) -> Vec<String> {
        self.bar.past().map(str::to_owned).collect()
    }

    /// Types a search into the box and leaves it with Enter.
    #[track_caller]
    fn search(&mut self, text: &str) {
        self.run(vec![Event::Text("/".to_owned())]);
        self.key_with(Key::A, Modifiers::COMMAND);
        for letter in text.chars() {
            self.run(vec![Event::Text(letter.to_string())]);
        }
        self.leave();
        self.wait(|window| window.past().first().is_some_and(|past| past == text));
        self.run(Vec::new());
    }

    /// Esc closes the suggestions, if they are open, and Enter leaves the box.
    #[track_caller]
    fn leave(&mut self) {
        self.key(Key::Escape);
        self.key(Key::Enter);
        assert!(self.ctx.memory(|memory| memory.focused().is_none()));
    }

    fn key_with(&mut self, key: Key, modifiers: Modifiers) {
        self.run(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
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
fn a_tag_is_added_or_left_out() {
    let mut window = Window::new("sidebar-tags");
    window.click("solo");
    assert_eq!(window.bar.text(), "solo");
    window.refine("solo", "−");
    assert_eq!(window.bar.text(), "-solo");
    window.refine("solo", "+");
    assert_eq!(window.bar.text(), "solo");
}

#[test]
fn a_search_is_listed_once_it_is_run_and_the_latest_is_first() {
    let mut window = Window::new("sidebar-recent");
    assert!(window.place("None yet.").is_some());
    window.run(vec![Event::Text("/".to_owned())]);
    for letter in "solo".chars() {
        window.run(vec![Event::Text(letter.to_string())]);
    }
    // Not while it is typed, though the grid already follows.
    for _ in 0..20 {
        thread::sleep(Duration::from_millis(2));
        window.run(Vec::new());
    }
    assert_eq!(window.past(), [""; 0]);
    window.leave();
    window.wait(|window| window.past() == ["solo"]);
    window.search("smile");
    assert_eq!(window.past(), ["smile", "solo"]);
    // One with a mistake in it is not listed.
    window.run(vec![Event::Text("/".to_owned())]);
    window.run(vec![Event::Text(" nonsense".to_owned())]);
    window.leave();
    for _ in 0..50 {
        thread::sleep(Duration::from_millis(2));
        window.run(Vec::new());
    }
    assert_eq!(window.past(), ["smile", "solo"]);
}

#[test]
fn tags_clicked_on_the_way_are_not_listed() {
    let mut window = Window::new("sidebar-steps");
    window.click("solo");
    window.wait(|window| window.past() == ["solo"]);
    window.refine("smile", "+");
    window.wait(|window| window.past() == ["solo smile"]);
}

#[test]
fn a_past_search_is_run_and_keeps_its_place() {
    let mut window = Window::new("sidebar-past");
    window.search("solo");
    window.search("smile");
    window.click("solo");
    // The tag of that name is further down.
    assert_eq!(window.bar.text(), "solo");
    for _ in 0..20 {
        thread::sleep(Duration::from_millis(2));
        window.run(Vec::new());
    }
    assert_eq!(window.past(), ["smile", "solo"]);
    // A tag clicked from it leaves it listed.
    window.refine("smile", "+");
    window.wait(|window| window.past() == ["solo smile", "smile", "solo"]);
}

#[test]
fn a_past_search_clicked_from_the_box_is_the_one_run() {
    let mut window = Window::new("sidebar-past-typing");
    window.search("order:name");
    window.search("smile");
    // Still in the box, so that leaving it for the list adds to the list.
    window.run(vec![Event::Text("/".to_owned())]);
    window.key_with(Key::A, Modifiers::COMMAND);
    window.run(vec![Event::Text("solo".to_owned())]);
    for _ in 0..50 {
        thread::sleep(Duration::from_millis(2));
        window.run(Vec::new());
    }
    window.click("order:name");
    assert_eq!(window.bar.text(), "order:name");
    window.wait(|window| window.past() == ["solo", "smile", "order:name"]);
}

#[test]
fn clear_forgets_them_and_the_switch_only_hides_them() {
    let mut window = Window::new("sidebar-clear");
    window.search("order:name");
    window.recent = false;
    window.run(Vec::new());
    assert!(window.place("Recent searches").is_none());
    assert!(window.place("Common tags").is_some());
    window.recent = true;
    window.run(Vec::new());
    assert!(window.place("order:name").is_some());

    window.click("Clear");
    assert_eq!(window.past(), [""; 0]);
    assert!(window.place("None yet.").is_some());
    // The arrows in the box have nothing to go back to either.
    window.run(vec![Event::Text("/".to_owned())]);
    window.key_with(Key::A, Modifiers::COMMAND);
    window.key(Key::Backspace);
    window.key(Key::ArrowUp);
    assert_eq!(window.bar.text(), "");
    let file = window.dir.path().join("searches.txt");
    assert_eq!(std::fs::read_to_string(file).unwrap().trim(), "");
}

fn saved(window: &Window) -> Vec<String> {
    let searches = window.bar.saved_menu().searches();
    let searches = searches.iter();
    searches
        .map(|saved| format!("{}={}", saved.name, saved.search))
        .collect()
}

#[test]
fn a_saved_search_is_run_from_the_bookmark_button() {
    let mut window = Window::new("sidebar-saved");
    assert!(window.place("Alone").is_none());
    window.bookmark();
    window.until("Alone");
    window.click("Alone");
    assert_eq!(window.bar.text(), "solo order:name");
    assert!(!window.bar.saved_menu().is_open());
    window.wait(|window| window.past() == ["solo order:name"]);
}

#[test]
fn the_current_search_is_saved_under_a_typed_name() {
    let mut window = Window::new("sidebar-save");
    window.click("solo");
    window.bookmark();
    window.until("Save this search");
    window.click("Save this search");
    window.run(vec![Event::Text("Mine".to_owned())]);
    window.key(Key::Enter);
    window.wait(|window| saved(window) == ["Alone=solo order:name", "Mine=solo"]);
    assert!(window.bar.saved_menu().is_open());
}

#[test]
fn a_saved_search_is_replaced_renamed_and_deleted() {
    let mut window = Window::new("sidebar-manage");
    // Saving under a name in use offers to replace what it holds.
    window.click("solo");
    window.bookmark();
    window.until("Save this search");
    window.click("Save this search");
    window.run(vec![Event::Text("Alone".to_owned())]);
    window.click("Replace");
    window.wait(|window| saved(window) == ["Alone=solo"]);

    window.click("…");
    window.until("Rename");
    window.click("Rename");
    assert!(window.bar.saved_menu().is_open());
    window.run(Vec::new());
    window.run(vec![Event::Text(" again".to_owned())]);
    window.click("Rename");
    window.wait(|window| saved(window) == ["Alone again=solo"]);

    window.until("Alone again");
    window.click("…");
    window.until("Delete");
    window.click("Delete");
    window.until("Delete “Alone again”");
    window.click("Delete “Alone again”");
    window.wait(|window| saved(window).is_empty());
    window.until("None yet.");
    assert!(window.bar.saved_menu().is_open());
}

/// Whether an Esc was left for the grid, which would drop its selection.
fn escape_left(window: &Window) -> bool {
    window.ctx.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, Event::Key { .. }))
    })
}

#[test]
fn escape_leaves_the_name_box_and_then_the_list() {
    let mut window = Window::new("sidebar-escape");
    window.click("solo");
    window.bookmark();
    window.until("Save this search");
    window.click("Save this search");
    window.run(vec![Event::Text("Never".to_owned())]);
    window.key(Key::Escape);
    assert!(!window.bar.saved_menu().naming());
    assert!(window.bar.saved_menu().is_open());
    assert!(!escape_left(&window));
    window.key(Key::Escape);
    assert!(!window.bar.saved_menu().is_open());
    assert!(!escape_left(&window));
    assert_eq!(saved(&window).len(), 1);
}

#[test]
fn a_click_elsewhere_or_on_the_button_closes_the_list() {
    let mut window = Window::new("sidebar-close");
    window.bookmark();
    window.until("Alone");
    window.click_at(pos2(600.0, 500.0));
    assert!(!window.bar.saved_menu().is_open());
    window.bookmark();
    assert!(window.bar.saved_menu().is_open());
    window.bookmark();
    assert!(!window.bar.saved_menu().is_open());
}

#[test]
fn the_manage_button_beside_the_common_tags_asks_for_the_window() {
    let mut window = Window::new("sidebar-manage-button");
    let heading = window.place("Common tags").unwrap();
    let button = window.place("Manage").unwrap();
    assert!((heading.y - button.y).abs() < 4.0 && heading.x < button.x);
    window.click("Manage");
    assert_eq!(window.manage, Some(Manage::Tags));
}

#[test]
fn a_right_click_on_a_tag_offers_the_search_and_editing_it() {
    let mut window = Window::new("sidebar-menu");
    window.right_click("smile");
    window.click("Add to the search");
    assert_eq!(window.bar.text(), "smile");
    // Gone from the next frame on.
    window.run(Vec::new());
    assert!(window.place("Leave out of the search").is_none());

    window.right_click("smile");
    window.click("Leave out of the search");
    assert_eq!(window.bar.text(), "-smile");
    assert_eq!(window.manage, None);

    window.right_click("smile");
    window.click("Edit this tag…");
    assert_eq!(window.manage, Some(Manage::Tag("smile".to_owned())));
}

#[test]
fn the_menu_is_of_the_tag_last_clicked_and_opens_anywhere_on_its_row() {
    let mut window = Window::new("sidebar-menu-row");
    let (solo, smile) = (window.listed("solo"), window.listed("smile"));
    // The lower one first, as its menu opens below it.
    let (upper, lower, upper_name) = if solo.y < smile.y {
        (solo, smile, "solo")
    } else {
        (smile, solo, "smile")
    };
    window.press(lower, PointerButton::Secondary);
    window.run(Vec::new());
    // On the button that leaves the tag out, which is not pressed by this.
    let button = window
        .texts
        .iter()
        .find(|(text, rect)| text == "−" && (rect.center().y - upper.y).abs() < 6.0);
    let button = button.unwrap().1.center();
    window.press(button, PointerButton::Secondary);
    window.run(Vec::new());
    assert_eq!(window.bar.text(), "");
    window.click("Add to the search");
    assert_eq!(window.bar.text(), upper_name);
}

#[test]
fn a_tag_listed_only_because_another_implies_it_is_the_one_edited() {
    let mut window = Window::with("sidebar-menu-implied", |edit| {
        let people = edit.tag_for("people", Category::General)?;
        let solo = edit.tag_for("solo", Category::General)?;
        edit.add_implication(solo, people)
    });
    window.until("people");
    window.right_click("people");
    window.click("Edit this tag…");
    assert_eq!(window.manage, Some(Manage::Tag("people".to_owned())));
}
