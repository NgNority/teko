//! Runs a made-up tagger through its process, as the app does. The process is
//! the test program itself, running [`stand_in`].

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use image::codecs::gif::GifEncoder;
use image::{Delay, Frame, Rgb, RgbImage, Rgba, RgbaImage};

use super::runner::Launch;
use super::wire::{self, Reply};
use super::{Device, Model, Prepared, Runner, SETTINGS, Scores, graphics_card, serve};
use crate::library::Rating;
use crate::own_taggers::{Ask, OwnStore, Run, recognise, try_tagger};
use crate::testing::TempDir;
use crate::thumbnail::Gate;

const STAND_IN: &str = "BOORU_MANAGER_STAND_IN";
const MARKER: &str = "BOORU_MANAGER_STAND_IN_MARKER";
const LONG: Duration = Duration::from_secs(600);

/// Not a test: what the tests start as the tagger's process. `STAND_IN` says
/// how it is to behave, and the last two arguments are those of the real one.
#[test]
#[ignore = "the other tests start it"]
fn stand_in() {
    let Ok(behaviour) = std::env::var(STAND_IN) else {
        return;
    };
    let args: Vec<_> = std::env::args_os().collect();
    let real = &args[args.len() - 2..];
    let graphics = real[1] == "graphics";
    let say = |reply: Reply| wire::write_reply(&mut std::io::stdout().lock(), &reply).unwrap();
    let take_picture = || wire::read_picture(&mut std::io::stdin().lock()).unwrap();
    match behaviour.as_str() {
        "no graphics card" if graphics => {
            say(Reply::NoDevice("there is no graphics card".to_owned()));
            std::process::exit(0);
        }
        "driver crashes loading" if graphics => {
            eprintln!("the driver gave up");
            std::process::abort();
        }
        "driver crashes running" if graphics => {
            say(Reply::Ready);
            take_picture();
            std::process::abort();
        }
        "hangs once" => {
            let marker = PathBuf::from(std::env::var_os(MARKER).unwrap());
            if !marker.exists() {
                say(Reply::Ready);
                take_picture();
                fs::write(marker, "").unwrap();
                loop {
                    thread::sleep(LONG);
                }
            }
        }
        _ => {}
    }
    let _ = serve::serve(real.iter().cloned());
    std::process::exit(0);
}

fn launch(behaviour: &str, marker: &Path) -> Launch {
    Launch {
        program: std::env::current_exe().unwrap(),
        args: [
            "autotag::tests::stand_in",
            "--exact",
            "--ignored",
            "--nocapture",
        ]
        .map(Into::into)
        .to_vec(),
        envs: vec![
            (STAND_IN, behaviour.to_owned()),
            (MARKER, marker.to_string_lossy().into_owned()),
        ],
    }
}

/// A tagger's folder with the made-up model in it.
struct Tiny(TempDir);

impl Tiny {
    fn new(label: &str) -> Self {
        Self::with(label, "tiny.onnx", "rgb", "red\ngreen\nblue\n")
    }

    fn with(label: &str, model: &str, colors: &str, colour_tags: &str) -> Self {
        let dir = TempDir::new(&format!("tagger-{label}"));
        let made: &[u8] = match model {
            "tiny.onnx" => include_bytes!("testdata/tiny.onnx"),
            "tiny-rows.onnx" => include_bytes!("testdata/tiny-rows.onnx"),
            _ => b"not a model",
        };
        fs::write(dir.path().join(model), made).unwrap();
        let mut tags = String::from("name,category\n");
        for name in colour_tags.lines() {
            tags += &format!("{name},0\n");
        }
        tags += "rating:g,9\nrating:e,9\n";
        fs::write(dir.path().join("tags.csv"), tags).unwrap();
        let settings = format!(
            "name = Tiny\nversion = 1\nmodel = {model}\ntags = tags.csv\nsize = 4\n\
             colors = {colors}\nmean = 0\nstd = 1\nresize = bilinear\nfit = stretch\n\
             sigmoid = yes\nthreshold = 0.5\n"
        );
        fs::write(dir.path().join(SETTINGS), settings).unwrap();
        Self(dir)
    }

    fn model(&self) -> Arc<Model> {
        Arc::new(Model::open(self.0.path()).unwrap())
    }

    fn runner(&self, behaviour: &str, first: Device, idle: Duration) -> Runner {
        let marker = self.0.path().join("marker");
        Runner::with(self.model(), launch(behaviour, &marker), first, idle)
    }

    /// One on the processor that behaves.
    fn on_processor(&self) -> Runner {
        self.runner("serve", Device::Processor, LONG)
    }

    fn prepare(&self, runner: &Runner, name: &str, data: &[u8]) -> Prepared {
        let path = self.0.path().join(name);
        fs::write(&path, data).unwrap();
        runner.model().prepare(&path, &Gate::default()).unwrap()
    }

    fn red(&self, runner: &Runner) -> Prepared {
        let path = self.0.path().join("red.png");
        RgbImage::from_pixel(9, 5, Rgb([255, 0, 0]))
            .save(&path)
            .unwrap();
        runner.model().prepare(&path, &Gate::default()).unwrap()
    }
}

/// The names of the tags that pass, in order.
fn passing(runner: &Runner, scores: &Scores) -> Vec<String> {
    scores
        .tags
        .iter()
        .filter(|tag| tag.score >= runner.model().needed(&tag.name, tag.category))
        .map(|tag| tag.name.clone())
        .collect()
}

fn kill(process: u32) {
    let process = process.to_string();
    let status = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/F", "/PID", &process])
            .stdout(Stdio::null())
            .status()
    } else {
        Command::new("kill").args(["-9", &process]).status()
    };
    assert!(status.unwrap().success());
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(120), "{what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_picture_is_tagged_by_a_process_of_its_own_on_the_processor() {
    let tiny = Tiny::new("runs");
    let runner = tiny.on_processor();
    assert_eq!(runner.device(), None);
    let scores = runner.tag(&tiny.red(&runner)).unwrap();
    assert_eq!(runner.device(), Some(Device::Processor));
    assert_ne!(runner.process_id(), std::process::id());
    assert_eq!(passing(&runner, &scores), ["red"]);
    // Sigmoid of 1 × 8 − 4.
    assert!((scores.tags[0].score - 0.982).abs() < 0.001);
    let ratings: Vec<Rating> = scores.ratings.iter().map(|&(rating, _)| rating).collect();
    assert_eq!(ratings, [Rating::General, Rating::Explicit]);
    assert!(scores.ratings[1].1 > scores.ratings[0].1);

    // Loaded once, for all the pictures.
    let first = runner.process_id();
    runner.tag(&tiny.red(&runner)).unwrap();
    assert_eq!(runner.process_id(), first);
}

#[test]
fn the_colours_go_in_the_order_and_the_layout_the_model_takes() {
    for model in ["tiny.onnx", "tiny-rows.onnx"] {
        for (colors, expected) in [("rgb", "first"), ("bgr", "third")] {
            let tiny = Tiny::with(
                &format!("order-{model}-{colors}"),
                model,
                colors,
                "first\nsecond\nthird\n",
            );
            let runner = tiny.on_processor();
            let scores = runner.tag(&tiny.red(&runner)).unwrap();
            assert_eq!(passing(&runner, &scores), [expected], "{model} {colors}");
        }
    }
}

#[test]
fn an_animation_has_the_highest_score_of_its_frames() {
    let tiny = Tiny::new("frames");
    let runner = tiny.on_processor();
    let mut data = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut data);
        for colour in [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 0, 255]] {
            let image = RgbaImage::from_pixel(8, 8, Rgba(colour));
            let delay = Delay::from_numer_denom_ms(50, 1);
            encoder
                .encode_frame(Frame::from_parts(image, 0, 0, delay))
                .unwrap();
        }
    }
    let scores = runner.tag(&tiny.prepare(&runner, "a.gif", &data)).unwrap();
    assert_eq!(passing(&runner, &scores), ["red", "green"]);
}

#[test]
fn killing_the_process_in_the_middle_of_a_picture_is_an_error_and_the_next_starts_another() {
    let tiny = Tiny::new("killed");
    let runner = tiny.runner("hangs once", Device::Processor, LONG);
    let picture = tiny.red(&runner);
    let marker = tiny.0.path().join("marker");
    thread::scope(|scope| {
        let tagging = scope.spawn(|| runner.tag(&picture));
        until("the picture never arrived", || marker.exists());
        kill(runner.process_id());
        let error = tagging.join().unwrap().unwrap_err();
        assert!(error.contains("stopped unexpectedly"), "{error}");
    });
    let killed = runner.process_id();
    let scores = runner.tag(&picture).unwrap();
    assert_eq!(passing(&runner, &scores), ["red"]);
    assert_ne!(runner.process_id(), killed);
}

#[test]
fn the_processor_is_used_where_the_graphics_card_cannot_load_the_model() {
    for behaviour in ["no graphics card", "driver crashes loading"] {
        let tiny = Tiny::new(&behaviour.replace(' ', "-"));
        let runner = tiny.runner(behaviour, Device::Graphics, LONG);
        let scores = runner.tag(&tiny.red(&runner)).unwrap();
        assert_eq!(passing(&runner, &scores), ["red"]);
        assert_eq!(runner.device(), Some(Device::Processor), "{behaviour}");
        let why = runner.why_not_graphics().unwrap();
        let says = if behaviour == "no graphics card" {
            "there is no graphics card"
        } else {
            "the driver gave up"
        };
        assert!(why.contains(says), "{why}");
    }
}

#[test]
fn a_computer_without_a_graphics_card_runs_the_tagger_on_the_processor() {
    let tiny = Tiny::new("card");
    let runner = tiny.runner("serve", Device::Graphics, LONG);
    let scores = runner.tag(&tiny.red(&runner)).unwrap();
    assert_eq!(passing(&runner, &scores), ["red"]);
    // With a card, it may still be given up for reasons of its own.
    if !graphics_card() {
        assert_eq!(runner.device(), Some(Device::Processor));
        let why = runner.why_not_graphics().unwrap();
        assert!(why.contains("there is no graphics card"), "{why}");
    }
}

#[test]
fn the_processor_is_used_after_the_graphics_card_crashes_twice() {
    let tiny = Tiny::new("crashes");
    let runner = tiny.runner("driver crashes running", Device::Graphics, LONG);
    let picture = tiny.red(&runner);
    assert!(runner.tag(&picture).is_err());
    assert_eq!(runner.why_not_graphics(), None);
    assert!(runner.tag(&picture).is_err());
    assert_eq!(runner.device(), Some(Device::Graphics));
    let scores = runner.tag(&picture).unwrap();
    assert_eq!(passing(&runner, &scores), ["red"]);
    assert_eq!(runner.device(), Some(Device::Processor));
    assert!(runner.why_not_graphics().is_some());
}

#[test]
fn an_idle_process_is_stopped_and_the_next_picture_starts_one() {
    let tiny = Tiny::new("idle");
    let runner = tiny.runner("serve", Device::Processor, Duration::from_millis(100));
    let picture = tiny.red(&runner);
    runner.tag(&picture).unwrap();
    let first = runner.process_id();
    until("the process was not stopped", || !runner.is_running());
    runner.tag(&picture).unwrap();
    assert_ne!(runner.process_id(), first);
}

#[test]
fn the_process_ends_when_the_app_does() {
    let tiny = Tiny::new("orphan");
    let launch = launch("serve", &tiny.0.path().join("marker"));
    let mut child = Command::new(launch.program)
        .args(launch.args)
        .arg(tiny.0.path())
        .arg("processor")
        .envs(launch.envs)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
    assert_eq!(wire::read_reply(&mut output).unwrap(), Reply::Ready);
    let mut input = child.stdin.take().unwrap();
    // Half a picture, as if the app died while sending it.
    input.write_all(&4u32.to_le_bytes()).unwrap();
    drop(input);
    until("the process went on", || {
        child.try_wait().unwrap().is_some()
    });
}

#[test]
fn a_folder_that_does_not_fit_together_is_an_error_that_says_why() {
    for (label, model, tags, says) in [
        (
            "short-list",
            "tiny.onnx",
            "red\n",
            "gives 5 scores, but tags.csv lists 3",
        ),
        ("not-a-model", "bad.onnx", "red\ngreen\nblue\n", "bad.onnx"),
    ] {
        let tiny = Tiny::with(label, model, "rgb", tags);
        let runner = tiny.on_processor();
        let error = runner.tag(&tiny.red(&runner)).unwrap_err();
        assert!(error.contains(says), "{error}");
        assert!(!runner.is_running());
    }
}

/// Not a test: prints what real taggers say, to hold against their makers'
/// examples.
///
/// ```sh
/// BOORU_MANAGER_TAGGERS=<folder of taggers' folders> \
/// BOORU_MANAGER_PICTURES=<folder of pictures> \
///     cargo test --release real_taggers -- --ignored --nocapture
/// ```
///
/// With `BOORU_MANAGER_DEVICE=processor`, without the graphics card.
#[test]
#[ignore = "needs taggers that are downloaded"]
fn real_taggers() {
    let folder = |name: &str| {
        let folder = std::env::var_os(name).unwrap_or_else(|| panic!("set {name}"));
        let mut entries: Vec<PathBuf> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| !path.file_name().unwrap().to_string_lossy().starts_with('.'))
            .collect();
        entries.sort();
        entries
    };
    let first = match std::env::var("BOORU_MANAGER_DEVICE").as_deref() {
        Ok("processor") => Device::Processor,
        _ => Device::Graphics,
    };
    let pictures = folder("BOORU_MANAGER_PICTURES");
    // Downloads keep a lock file beside each tagger's folder.
    let taggers = folder("BOORU_MANAGER_TAGGERS");
    for tagger in taggers.into_iter().filter(|path| path.is_dir()) {
        let model = Arc::new(Model::open(&tagger).unwrap());
        let runner = Runner::with(model, launch("serve", &tagger), first, LONG);
        for path in &pictures {
            let name = path.file_name().unwrap().to_string_lossy();
            let start = Instant::now();
            let picture = match runner.model().prepare(path, &Gate::default()) {
                Ok(picture) => picture,
                Err(error) => {
                    println!("{name}: {error}");
                    continue;
                }
            };
            let prepared = start.elapsed();
            let start = Instant::now();
            let mut scores = runner.tag(&picture).unwrap();
            let ran = start.elapsed();
            println!(
                "\n{} | {name} | {:?} | prepared in {prepared:.2?}, run in {ran:.2?}",
                runner.model().name(),
                runner.device().unwrap(),
            );
            if let Some(why) = runner.why_not_graphics() {
                println!("  not on the graphics card: {why}");
            }
            scores.tags.sort_by(|a, b| b.score.total_cmp(&a.score));
            for tag in &scores.tags {
                if tag.score >= runner.model().needed(&tag.name, tag.category) {
                    println!("  {} {} {:.3}", tag.category.word(), tag.name, tag.score);
                }
            }
            if let Some((rating, score)) = scores.ratings.iter().max_by(|a, b| a.1.total_cmp(&b.1))
            {
                println!("  rating {rating:?} {score:.3}");
            }
        }
    }
}

/// Not a test: adds taggers from files downloaded by hand, as the settings do,
/// and prints what each says of the pictures. Fails if one would ask a question.
///
/// ```sh
/// BOORU_MANAGER_MODELS=<a/model.onnx:b/model.onnx> \
/// BOORU_MANAGER_PICTURES=<folder of pictures> \
///     cargo test --release taggers_by_hand -- --ignored --nocapture
/// ```
///
/// With `BOORU_MANAGER_DEVICE=processor`, without the graphics card.
#[test]
#[ignore = "needs taggers that are downloaded"]
fn taggers_by_hand() {
    let set = |name: &str| std::env::var_os(name).unwrap_or_else(|| panic!("set {name}"));
    let first = match std::env::var("BOORU_MANAGER_DEVICE").as_deref() {
        Ok("processor") => Device::Processor,
        _ => Device::Graphics,
    };
    let data = TempDir::new("by-hand");
    let store = OwnStore::new(data.path());
    let marker = data.path().join("marker");
    let run: Run = Arc::new(move |model, picture| {
        let launch = launch("serve", &marker);
        let runner = Runner::with(Arc::clone(model), launch, first, LONG);
        let scores = runner.tag(picture);
        println!("  on the {:?}", runner.device().unwrap());
        if let Some(why) = runner.why_not_graphics() {
            println!("  not on the graphics card: {why}");
        }
        scores
    });
    for model in std::env::split_paths(&set("BOORU_MANAGER_MODELS")) {
        let found = recognise(&model).unwrap();
        assert_eq!(found.ask, Ask::default(), "{}", model.display());
        for entry in fs::read_dir(set("BOORU_MANAGER_PICTURES")).unwrap() {
            let picture = entry.unwrap().path();
            println!("\n{} | {}", model.display(), picture.display());
            let start = Instant::now();
            let tried =
                try_tagger(&store, &found.settings, found.guess_sigmoid, &picture, &run).unwrap();
            println!("  in {:.2?}", start.elapsed());
            for tag in tried.tags.iter().filter(|tag| tag.passes) {
                println!("  {} {} {:.3}", tag.category.word(), tag.name, tag.score);
            }
            if let Some((rating, score)) = tried.rating {
                println!("  rating {rating:?} {score:.3}");
            }
        }
        let added = store.save(found.settings).unwrap();
        assert_eq!(added.problem, None);
        println!("added as {}", added.name);
    }
}
