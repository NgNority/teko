//! The window with a made-up model, and a made-up run of it.

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, Rect, Shape, vec2};

use super::super::made_up::onnx;
use super::*;
use crate::autotag::{NOT_SCORES, Scores};
use crate::library::{Category, Rating, TagScore};
use crate::testing::TempDir;

struct App {
    ctx: egui::Context,
    adding: Adding,
    store: OwnStore,
    dir: TempDir,
    time: f64,
    /// The words the last frame drew, and where.
    words: Vec<(String, Rect)>,
    added: Option<BTreeMap<String, String>>,
    /// Which dialogs of the system's were asked for.
    picks: usize,
    /// How often the tagger was run.
    runs: Arc<AtomicUsize>,
    /// What the run fails with.
    failure: Arc<Mutex<Option<String>>>,
}

fn scores() -> Scores {
    let tag = |name: &str, score| TagScore {
        name: name.to_owned(),
        category: Category::General,
        score,
    };
    Scores {
        tags: vec![tag("cloud", 0.2), tag("sky", 0.93)],
        ratings: vec![(Rating::General, 0.8), (Rating::Explicit, 0.1)],
    }
}

impl App {
    fn new(label: &str) -> Self {
        let dir = TempDir::new(&format!("own-window-{label}"));
        let picture = dir.path().join("sky.png");
        // Wider than high, to see that it is shown as it is.
        image::RgbImage::new(16, 8).save(&picture).unwrap();
        let runs = Arc::new(AtomicUsize::new(0));
        let failure: Arc<Mutex<Option<String>>> = Arc::default();
        let (counted, failing) = (runs.clone(), failure.clone());
        let mut adding = Adding::new(Arc::new(move |_, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            match failing.lock().unwrap().clone() {
                Some(why) => Err(why),
                None => Ok(scores()),
            }
        }));
        adding.selected = Some(picture);
        Self {
            ctx: egui::Context::default(),
            adding,
            store: OwnStore::new(&dir.path().join("taggers")),
            dir,
            time: 0.0,
            words: Vec::new(),
            added: None,
            picks: 0,
            runs,
            failure,
        }
    }

    /// A model in a folder of its own, with these files beside it.
    fn model(&self, input: &[u64], files: &[(&str, &str)]) -> PathBuf {
        let folder = self.dir.path().join("mine");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("painter.onnx");
        let model = onnx(&[("input", input)], &[("output", &[0, 2])]);
        fs::write(&path, model).unwrap();
        for (name, text) in files {
            fs::write(folder.join(name), text).unwrap();
        }
        path
    }

    fn run(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            let mut pick = None;
            let added = self.adding.window(ui.ctx(), &self.store, false, &mut pick);
            self.added = added.or(self.added.take());
            self.picks += usize::from(pick.is_some());
        });
        // There is no GPU to give the textures to.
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

    /// Frames until the trial that is wanted has ended.
    #[track_caller]
    fn settle(&mut self) {
        let start = Instant::now();
        loop {
            self.run(Vec::new());
            let waiting = self
                .adding
                .open
                .as_ref()
                .is_some_and(|open| open.wanted().is_some() && open.current().is_none());
            if !waiting {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "no trial");
            thread::sleep(Duration::from_millis(5));
        }
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn shows(&self, word: &str) -> bool {
        self.words.iter().any(|(text, _)| text == word)
    }

    #[track_caller]
    fn click(&mut self, word: &str) {
        let found = self.words.iter().find(|(text, _)| text == word);
        let at: Pos2 = found
            .unwrap_or_else(|| panic!("{word:?} is not shown: {:?}", self.words))
            .1
            .center();
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.time += 1.0;
        self.run(vec![Event::PointerMoved(at)]);
        self.run(vec![button(true)]);
        self.run(vec![button(false)]);
        self.run(Vec::new());
    }
}

/// As SmilingWolf's taggers are laid out.
const WD: [(&str, &str); 1] = [("selected_tags.csv", "name,category\nsky,0\ncloud,0\n")];
const ASKED: [&str; 4] = [
    "Which file lists the tags?",
    "Order of the colours",
    "What goes around a picture that is not square?",
    "What size of picture does it take?",
];

#[test]
fn a_known_layout_is_tried_and_added_without_a_question() {
    let mut app = App::new("known");
    let model = app.model(&[0, 8, 8, 3], &WD);
    app.adding.picked_model(&model);
    app.settle();
    for words in [
        "painter.onnx",
        "On sky.png",
        "Rating: general  0.80",
        "sky",
        "0.93",
        "cloud",
        "0.20",
    ] {
        assert!(app.shows(words), "{words}: {:?}", app.words);
    }
    for question in ASKED {
        assert!(!app.shows(question), "{question}");
    }
    let shown = app.adding.open.as_ref().unwrap().shown.as_ref().unwrap();
    assert_eq!(shown.resolution(), [16, 8]);
    assert_eq!(app.added, None);
    app.click("Use this tagger");
    let added = app.added.take().unwrap();
    assert_eq!(added["name"], "painter");
    assert_eq!(added["colors"], "bgr");
    assert!(!app.adding.is_open());
    assert_eq!(app.runs.load(Ordering::SeqCst), 1);
    assert_eq!(app.store.save(added).unwrap().problem, None);
}

#[test]
fn only_what_is_unknown_is_asked_and_each_answer_is_tried() {
    let mut app = App::new("unknown");
    let model = app.model(&[1, 3, 8, 8], &[("names.txt", "sky\ncloud\n")]);
    app.adding.picked_model(&model);
    app.settle();
    assert!(app.shows("Order of the colours"));
    assert!(app.shows("What goes around a picture that is not square?"));
    assert!(!app.shows("Which file lists the tags?"));
    assert!(!app.shows("What size of picture does it take?"));
    assert_eq!(app.runs.load(Ordering::SeqCst), 1);

    app.click("Blue, green, red");
    app.settle();
    assert_eq!(app.runs.load(Ordering::SeqCst), 2);
    app.click("White");
    app.click("Nothing: it is stretched");
    app.settle();
    assert_eq!(app.runs.load(Ordering::SeqCst), 3);
    app.click("Use this tagger");
    let added = app.added.take().unwrap();
    assert_eq!(
        (added["colors"].as_str(), added["fit"].as_str()),
        ("bgr", "stretch")
    );
}

#[test]
fn one_that_does_not_run_cannot_be_chosen() {
    let mut app = App::new("broken");
    let model = app.model(&[0, 8, 8, 3], &WD);
    *app.failure.lock().unwrap() = Some("the model gives 3 scores".to_owned());
    app.adding.picked_model(&model);
    app.settle();
    assert!(app.shows("It did not work: the model gives 3 scores"));
    app.click("Use this tagger");
    assert_eq!(app.added, None);
    assert!(app.adding.is_open());
    app.click("Cancel");
    assert!(!app.adding.is_open());
    assert_eq!(app.added, None);
    assert!(app.store.list().is_empty());
}

#[test]
fn numbers_that_are_not_scores_are_tried_again_with_a_sigmoid() {
    let mut app = App::new("sigmoid");
    let model = app.model(&[0, 8, 8, 3], &WD);
    // Only until it has a sigmoid.
    let runs = app.runs.clone();
    app.adding.run = Arc::new(move |_, _| match runs.fetch_add(1, Ordering::SeqCst) {
        0 => Err(format!("{NOT_SCORES}: so it says")),
        _ => Ok(scores()),
    });
    app.adding.picked_model(&model);
    app.settle();
    assert_eq!(app.runs.load(Ordering::SeqCst), 2);
    app.click("Use this tagger");
    assert_eq!(app.added.unwrap()["sigmoid"], "yes");
}

#[test]
fn a_file_that_cannot_be_a_tagger_opens_nothing_and_says_why() {
    let mut app = App::new("refused");
    let path = app.dir.path().join("cat.onnx");
    fs::write(&path, b"meow").unwrap();
    app.adding.picked_model(&path);
    assert!(!app.adding.is_open());
    assert_eq!(app.adding.refused(), Some("cat.onnx is not an ONNX file."));
}

#[test]
fn a_picture_and_a_list_of_tags_can_be_chosen() {
    let mut app = App::new("choose");
    app.adding.selected = None;
    let model = app.model(&[0, 8, 8, 3], &[]);
    app.adding.picked_model(&model);
    app.settle();
    assert!(app.shows("Choose the file that lists the tags first."));
    app.click("Choose…");
    app.click("Choose a picture…");
    assert_eq!(app.picks, 2);
    assert_eq!(app.runs.load(Ordering::SeqCst), 0);

    let list = app.dir.path().join("elsewhere.txt");
    fs::write(&list, "sky\ncloud\n").unwrap();
    let picture = app.dir.path().join("sky.png");
    app.adding.take(Picked::Tags(list));
    app.adding.take(Picked::Picture(picture));
    app.settle();
    assert!(app.shows("elsewhere.txt"));
    assert!(app.shows("sky"));
    assert_eq!(app.runs.load(Ordering::SeqCst), 1);
}
