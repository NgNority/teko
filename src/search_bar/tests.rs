use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::accesskit::{Node, NodeId, Role};
use eframe::egui::{PointerButton, Pos2, Rect, vec2};

use super::*;
use crate::library::{Category, ContentHash, Kind, Library, NewPicture, RelativePath, Source};
use crate::testing::TempDir;

/// The row alone in a window, driven by events. The library has `a.png`, tagged
/// `cat`, and `b.png`, tagged `cat_ears` and `dog`.
struct Window {
    ctx: egui::Context,
    bar: SearchBar,
    /// What the grid was last told to show: `None` for all.
    shown: Option<Vec<String>>,
    time: f64,
    /// What a screen reader was last told of.
    nodes: Vec<(NodeId, Node)>,
    _dir: TempDir,
}

impl Window {
    fn new(label: &str) -> Self {
        let dir = TempDir::new(label);
        let root = dir.path().join("pictures");
        let database = dir.path().join("library.db");
        let mut library = Library::open(&database).unwrap();
        let pictures = [("a.png", "cat"), ("b.png", "cat_ears dog")];
        library
            .edit(|edit| {
                let folder = edit.add_folder(&root)?;
                for (name, tags) in pictures {
                    let picture = edit.add_picture(&NewPicture {
                        hash: ContentHash::of(name.as_bytes()),
                        size: 100,
                        width: 10,
                        height: 10,
                        kind: Kind::Png,
                        duration: None,
                        added: None,
                    })?;
                    let path = RelativePath::new(Path::new(name)).unwrap();
                    edit.record_file(folder, &path, picture, 0)?;
                    for tag in tags.split(' ') {
                        let tag = edit.tag_for(tag, Category::General)?;
                        edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
                    }
                }
                Ok(())
            })
            .unwrap();

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut bar = SearchBar::new(database, Some(dir.path().join("searches.txt")), &ctx);
        bar.listing(Arc::new(Listing {
            files: pictures.map(|(name, _)| root.join(name)).into(),
            marks: Vec::new(),
        }));
        let mut window = Self {
            ctx,
            bar,
            shown: None,
            time: 0.0,
            nodes: Vec::new(),
            _dir: dir,
        };
        window.until(|window| window.bar.searcher.vocabulary().tags.len() == 3);
        window
    }

    fn run(&mut self, events: Vec<Event>) {
        self.time += 1.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        match self.bar.update() {
            Some(Change::All) => self.shown = None,
            Some(Change::Found { results, .. }) => {
                let names = results.files.iter();
                let names = names.map(|file| file.file_name().unwrap().to_string_lossy());
                self.shown = Some(names.map(|name| name.into_owned()).collect());
            }
            None => {}
        }
        let (bar, shown) = (&mut self.bar, &self.shown);
        let mut output = self.ctx.run_ui(input, |ui| {
            bar.show(ui, shown.as_ref().map(|shown| (shown.len(), false)));
        });
        // There is no GPU to give the font texture to.
        output.textures_delta.clear();
        if let Some(update) = output.platform_output.accesskit_update {
            self.nodes = update.nodes;
        }
    }

    /// The button called `name`.
    #[track_caller]
    fn button(&self, name: &str) -> &Node {
        let mut nodes = self.nodes.iter().map(|(_, node)| node);
        nodes
            .find(|node| node.role() == Role::Button && node.label() == Some(name))
            .unwrap_or_else(|| panic!("no button {name:?}"))
    }

    fn click(&mut self, name: &str) {
        let bounds = self
            .button(name)
            .bounds()
            .expect("a button without a place");
        let pos = Pos2::new(
            (bounds.x0 + bounds.x1) as f32 / 2.0,
            (bounds.y0 + bounds.y1) as f32 / 2.0,
        );
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.run(vec![Event::PointerMoved(pos)]);
        // Together, as frames here are a second apart and a press held that
        // long is not a click.
        self.run(vec![button(true), button(false)]);
        self.run(Vec::new());
    }

    #[track_caller]
    fn until(&mut self, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < Duration::from_secs(60), "timed out");
            thread::sleep(Duration::from_millis(2));
            self.run(Vec::new());
        }
    }

    fn typed(&mut self, text: &str) {
        for letter in text.chars() {
            self.run(vec![Event::Text(letter.to_string())]);
        }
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

    fn focused(&self) -> bool {
        self.ctx
            .memory(|memory| memory.has_focus(Id::unique(FIELD)))
    }

    fn shows(&mut self, names: &[&str]) {
        self.until(|window| {
            window
                .shown
                .as_ref()
                .is_some_and(|shown| shown.iter().eq(names.iter()))
        });
    }
}

#[test]
fn a_slash_focuses_and_typing_searches() {
    let mut window = Window::new("bar-typing");
    assert!(!window.focused());
    // The key that brings the slash also brings its text.
    window.run(vec![Event::Text("/".to_owned())]);
    assert!(window.focused());
    assert_eq!(window.bar.text, "");

    window.typed("dog");
    window.shows(&["b.png"]);
    // A slash typed into the field is only a slash.
    window.typed("/");
    assert_eq!(window.bar.text, "dog/");
}

#[test]
fn a_suggestion_is_taken_with_enter_and_the_next_enter_leaves() {
    let mut window = Window::new("bar-suggest");
    window.run(vec![Event::Text("/".to_owned())]);
    window.typed("ca");
    assert!(window.bar.open);
    // `cat` and `cat_ears`, each on one picture: down goes to the second.
    window.key(Key::ArrowDown);
    window.key(Key::Enter);
    assert_eq!(window.bar.text, "cat_ears ");
    assert!(window.focused() && !window.bar.open);
    window.shows(&["b.png"]);

    window.key(Key::Enter);
    assert!(!window.focused());
    let left = window.ctx.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, Event::Key { .. }))
    });
    assert!(!left, "the grid would have had the Enter too");
}

#[test]
fn up_and_down_go_through_past_searches() {
    let mut window = Window::new("bar-history");
    window.bar.history.push("cat");
    window.bar.history.push("dog");
    window.run(vec![Event::Text("/".to_owned())]);
    window.key(Key::ArrowUp);
    assert_eq!(window.bar.text, "dog");
    window.shows(&["b.png"]);
    // Nothing is suggested for it, so the arrows carry on.
    window.run(Vec::new());
    assert!(!window.bar.open);
    window.key(Key::ArrowUp);
    assert_eq!(window.bar.text, "cat");
    window.shows(&["a.png"]);
    window.key(Key::ArrowDown);
    window.key(Key::ArrowDown);
    assert_eq!(window.bar.text, "");
    window.until(|window| window.shown.is_none());
}

#[test]
fn the_button_empties_the_box_and_remembers_what_was_in_it() {
    let mut window = Window::new("bar-clear");
    window.run(Vec::new());
    assert!(window.button("Clear search").is_disabled());

    window.run(vec![Event::Text("/".to_owned())]);
    window.typed("dog");
    window.shows(&["b.png"]);
    assert!(!window.button("Clear search").is_disabled());

    window.click("Clear search");
    assert_eq!(window.bar.text, "");
    window.until(|window| window.shown.is_none());
    // Ready for the next search, with the last one an arrow away.
    assert!(window.focused());
    assert!(window.button("Clear search").is_disabled());
    assert_eq!(window.bar.past().collect::<Vec<_>>(), ["dog"]);
    window.key(Key::ArrowUp);
    assert_eq!(window.bar.text, "dog");
    window.shows(&["b.png"]);
}

#[test]
fn clearing_leaves_past_searches_in_their_order() {
    let mut window = Window::new("bar-clear-past");
    let ctx = window.ctx.clone();
    window.bar.history.push("cat");
    window.bar.history.push("dog");
    window.bar.run_past(&ctx, "cat".to_owned());
    window.shows(&["a.png"]);
    window.click("Clear search");
    window.until(|window| window.shown.is_none());
    assert_eq!(window.bar.past().collect::<Vec<_>>(), ["dog", "cat"]);
}

#[test]
fn a_mistake_keeps_what_was_shown() {
    let mut window = Window::new("bar-mistake");
    window.run(vec![Event::Text("/".to_owned())]);
    window.typed("dog");
    window.shows(&["b.png"]);
    window.typed(" nonsense");
    window.until(|window| window.bar.answered == window.bar.number);
    assert_eq!(window.shown.as_deref(), Some(&["b.png".to_owned()][..]));
    assert_eq!(
        window.bar.problems[0].message,
        "there is no tag called `nonsense`"
    );
}

#[test]
fn several_tags_added_at_once_are_one_past_search() {
    let mut window = Window::new("bar-several");
    let ctx = window.ctx.clone();
    // With nothing searched for.
    window.bar.refine_all(&ctx, "cat_ears -cat");
    assert_eq!(window.bar.text, "cat_ears -cat");
    window.shows(&["b.png"]);
    assert_eq!(window.bar.past().collect::<Vec<_>>(), ["cat_ears -cat"]);

    // With one of them there already.
    window.bar.refine_all(&ctx, "cat_ears dog");
    assert_eq!(window.bar.text, "cat_ears -cat dog");
    window.until(|window| window.bar.past().count() == 2);
    // Nothing new, so nothing happens.
    let number = window.bar.number;
    window.bar.refine_all(&ctx, "dog -cat");
    assert_eq!(window.bar.number, number);
    // One step of the arrows each.
    window.run(vec![Event::Text("/".to_owned())]);
    window.key(Key::ArrowUp);
    assert_eq!(window.bar.text, "cat_ears -cat");
}

#[test]
fn the_order_is_written_into_the_search() {
    assert_eq!(with_order("", Some("name")), "order:name");
    assert_eq!(
        with_order("cat ORDER:date -dog", Some("width_asc")),
        "cat -dog order:width_asc"
    );
    assert_eq!(with_order("cat order:random", None), "cat");
    assert_eq!(
        with_order("name:\"an order:x\" order:name", None),
        "name:\"an order:x\""
    );

    let turn = |value, order: &str| turned(value, Order::parse(order).unwrap());
    assert_eq!(turn("added", "added"), "added_asc");
    assert_eq!(turn("added", "added_asc"), "added_desc");
    assert_eq!(turn("name", "name"), "name_desc");
    assert_eq!(turn("landscape", "landscape"), "portrait");
    assert_eq!(turn("landscape", "portrait"), "landscape");
    for (_, value) in SORTS {
        assert!(Order::parse(value).is_ok(), "{value}");
    }
}

#[test]
fn the_box_says_how_many_were_found() {
    let mut window = Window::new("bar-count");
    let ctx = window.ctx.clone();
    assert_eq!(window.bar.count(None, 800.0), None);
    window.bar.put(&ctx, "dog".to_owned());
    window.shows(&["b.png"]);
    let says = |window: &Window, count, stale, width| window.bar.count(Some((count, stale)), width);
    assert_eq!(says(&window, 1, false, 800.0).as_deref(), Some("1 result"));
    assert_eq!(
        says(&window, 12_000, true, 800.0).as_deref(),
        Some("12,000 results, Enter to search again")
    );
    // A narrow box has room for the number only.
    assert_eq!(
        says(&window, 12_000, true, 200.0).as_deref(),
        Some("12,000")
    );
    // Nor is there a number beside a mistake.
    window.bar.put(&ctx, "no_such_tag".to_owned());
    window.until(|window| !window.bar.wrong().is_empty());
    assert_eq!(says(&window, 1, false, 800.0), None);
}
