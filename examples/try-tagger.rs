//! A trial of the automatic taggers (issue 65): runs one tagger over a folder of
//! pictures and reports its tags and what it cost. It is not part of the app,
//! and `docs/tagger-results.md` says what came of it.
//!
//! ```sh
//! cargo run --release --features try-tagger,webgpu --example try-tagger -- \
//!     pixai pixai/model_fp16.onnx pictures --on webgpu
//! ```
//!
//! On Windows use `directml` in place of `webgpu`, which does not link there
//! with Microsoft's build tools 14.44.

#[path = "../src/memory.rs"]
mod memory;

use std::error::Error;
use std::fs::File;
use std::io::{BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use fast_image_resize as fr;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage};
use ort::session::Session;
use ort::session::builder::{AutoDevicePolicy, SessionBuilder};
use ort::value::TensorRef;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const USAGE: &str = "\
Usage: try-tagger <tagger> <model.onnx> <folder> [options]

<tagger> is pixai, canary, ramplus or joytag. Its list of tags is read from the
folder the model is in.

  --on <where>      webgpu (default), coreml, directml or cpu
  --rounds <n>      go through the folder n times (1)
  --seconds <n>     go on for at least n seconds
  --pause <ms>      wait between pictures
  --tags <file>     write each picture's tags there, from the first round
  --threshold <x>   one threshold for every tag, in place of the tagger's own
  --units <which>   CoreML only: all (default), gpu or ane
  --profile <name>  write ONNX Runtime's profile, naming what ran where

Built with --features try-tagger and one or more of webgpu, coreml, directml.";

/// Names of the categories in the anime taggers' lists, by number.
const GENERAL: u8 = 0;
const STYLE: u8 = 1;
const COPYRIGHT: u8 = 3;
const CHARACTER: u8 = 4;
const META: u8 = 5;
const RATING: u8 = 9;

fn category_name(category: u8) -> &'static str {
    match category {
        GENERAL => "general",
        STYLE => "style",
        COPYRIGHT => "copyright",
        CHARACTER => "character",
        META => "meta",
        RATING => "rating",
        _ => "other",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tagger {
    Pixai,
    Canary,
    RamPlus,
    JoyTag,
}

/// How a tagger wants a picture made square.
#[derive(Clone, Copy)]
enum Fit {
    /// Keeps the shape, centred on a square of this grey level.
    Pad(u8),
    /// Stretches both sides to the square.
    Stretch,
}

struct Input {
    side: u32,
    fit: Fit,
    filter: fr::FilterType,
    mean: [f32; 3],
    std: [f32; 3],
    /// Whether the planes go in the order blue, green, red.
    bgr: bool,
}

impl Tagger {
    fn input(self) -> Input {
        use fr::FilterType::{Bilinear, CatmullRom};
        let half = [0.5; 3];
        match self {
            Tagger::Pixai => Input {
                side: 1008,
                fit: Fit::Pad(0),
                filter: Bilinear,
                mean: half,
                std: half,
                bgr: false,
            },
            // Blue first, as the WD taggers it was trained on from want. The
            // card of the ONNX copy says red first, and then an orange flower
            // is tagged blue_flower.
            Tagger::Canary => Input {
                side: 448,
                fit: Fit::Pad(255),
                filter: CatmullRom,
                mean: half,
                std: half,
                bgr: true,
            },
            Tagger::RamPlus => Input {
                side: 384,
                fit: Fit::Stretch,
                filter: Bilinear,
                mean: [0.485, 0.456, 0.406],
                std: [0.229, 0.224, 0.225],
                bgr: false,
            },
            Tagger::JoyTag => Input {
                side: 448,
                fit: Fit::Pad(255),
                filter: CatmullRom,
                mean: [0.481_454_66, 0.457_827_5, 0.408_210_73],
                std: [0.268_629_54, 0.261_302_6, 0.275_777_1],
                bgr: false,
            },
        }
    }

    /// Whether the model gives scores that still need a sigmoid.
    fn gives_logits(self) -> bool {
        self != Tagger::Pixai
    }
}

struct Tag {
    name: String,
    category: u8,
    threshold: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum On {
    WebGpu,
    CoreMl,
    DirectMl,
    Cpu,
}

struct Options {
    tagger: Tagger,
    model: PathBuf,
    folder: PathBuf,
    on: On,
    rounds: usize,
    seconds: f64,
    pause: Duration,
    tags: Option<PathBuf>,
    threshold: Option<f32>,
    units: String,
    profile: Option<String>,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options> {
    let tagger = match args.next().as_deref() {
        Some("pixai") => Tagger::Pixai,
        Some("canary") => Tagger::Canary,
        Some("ramplus") => Tagger::RamPlus,
        Some("joytag") => Tagger::JoyTag,
        _ => return Err("name a tagger".into()),
    };
    let model = args.next().ok_or("name the model file")?.into();
    let folder = args.next().ok_or("name a folder of pictures")?.into();
    let mut options = Options {
        tagger,
        model,
        folder,
        on: On::WebGpu,
        rounds: 1,
        seconds: 0.0,
        pause: Duration::ZERO,
        tags: None,
        threshold: None,
        units: "all".into(),
        profile: None,
    };
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--on" => {
                options.on = match value.as_str() {
                    "webgpu" => On::WebGpu,
                    "coreml" => On::CoreMl,
                    "directml" => On::DirectMl,
                    "cpu" => On::Cpu,
                    _ => return Err(format!("unknown way to run: {value}").into()),
                }
            }
            "--rounds" => options.rounds = value.parse()?,
            "--seconds" => options.seconds = value.parse()?,
            "--pause" => options.pause = Duration::from_millis(value.parse()?),
            "--tags" => options.tags = Some(value.into()),
            "--threshold" => options.threshold = Some(value.parse()?),
            "--units" => options.units = value,
            "--profile" => options.profile = Some(value),
            _ => return Err(format!("unknown option: {flag}").into()),
        }
    }
    Ok(options)
}

/// The fields of one line of a CSV file.
fn fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let field = fields.last_mut().expect("there is always one");
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(String::new()),
            _ => field.push(c),
        }
    }
    fields
}

/// The tags in the order of the model's scores.
fn read_tags(tagger: Tagger, folder: &Path) -> Result<Vec<Tag>> {
    let read = |name: &str| {
        let path = folder.join(name);
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let plain = |name: &str, threshold| Tag {
        name: name.trim().to_owned(),
        category: GENERAL,
        threshold,
    };
    Ok(match tagger {
        Tagger::Pixai | Tagger::Canary => {
            let text = read("selected_tags.csv")?;
            let mut lines = text.lines();
            let header = fields(lines.next().ok_or("the list of tags is empty")?);
            let column = |name: &str| {
                header
                    .iter()
                    .position(|field| field == name)
                    .ok_or_else(|| format!("the list of tags has no {name} column"))
            };
            let (name, category) = (column("name")?, column("category")?);
            lines
                .map(|line| {
                    let line = fields(line);
                    let category: u8 = line.get(category).ok_or("a short line")?.parse()?;
                    Ok(Tag {
                        name: line.get(name).ok_or("a short line")?.clone(),
                        category,
                        threshold: match (tagger, category) {
                            // The maker's own figure, for every tag.
                            (Tagger::Canary, _) => 0.6094,
                            (_, GENERAL | META) => 0.17,
                            (_, STYLE) => 0.15,
                            (_, COPYRIGHT) => 0.24,
                            (_, CHARACTER) => 0.27,
                            (_, RATING) => 0.41,
                            _ => return Err(format!("unknown category {category}").into()),
                        },
                    })
                })
                .collect::<Result<_>>()?
        }
        Tagger::RamPlus => {
            let names = read("ram_tag_list.txt")?;
            let thresholds = read("ram_tag_list_threshold.txt")?;
            if names.lines().count() != thresholds.lines().count() {
                return Err("the tags and thresholds differ in number".into());
            }
            names
                .lines()
                .zip(thresholds.lines())
                .map(|(name, threshold)| Ok(plain(name, threshold.trim().parse()?)))
                .collect::<Result<_>>()?
        }
        Tagger::JoyTag => read("top_tags.txt")?
            .lines()
            .filter(|name| !name.trim().is_empty())
            .map(|name| plain(name, 0.4))
            .collect(),
    })
}

/// The picture the right way up, on white where it is see-through.
fn open(path: &Path) -> Result<RgbImage> {
    let reader = ImageReader::new(BufReader::new(File::open(path)?)).with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    if !image.color().has_alpha() {
        return Ok(image.into_rgb8());
    }
    let image = image.into_rgba8();
    Ok(RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0;
        let over_white = |c: u8| {
            let a = u32::from(a);
            ((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8
        };
        image::Rgb([over_white(r), over_white(g), over_white(b)])
    }))
}

/// Writes the model's input for a picture: three planes of `side` by `side`.
fn prepare(input: &Input, picture: &RgbImage, into: &mut Vec<f32>) -> Result<()> {
    let side = input.side;
    let (width, height) = picture.dimensions();
    let (new_width, new_height) = match input.fit {
        Fit::Stretch => (side, side),
        Fit::Pad(_) => {
            let long = u64::from(width.max(height));
            let scaled = |s: u32| (u64::from(s) * u64::from(side) / long).max(1) as u32;
            (scaled(width), scaled(height))
        }
    };
    let source = fr::images::ImageRef::new(width, height, picture.as_raw(), fr::PixelType::U8x3)?;
    let mut small = fr::images::Image::new(new_width, new_height, fr::PixelType::U8x3);
    let options = fr::ResizeOptions::new().resize_alg(fr::ResizeAlg::Convolution(input.filter));
    fr::Resizer::new().resize(&source, &mut small, &options)?;

    let area = side as usize * side as usize;
    let level = match input.fit {
        Fit::Pad(level) => level,
        Fit::Stretch => 0,
    };
    let value = |byte: u8, c: usize| (f32::from(byte) / 255.0 - input.mean[c]) / input.std[c];
    let channel = |plane: usize| if input.bgr { 2 - plane } else { plane };
    into.clear();
    for c in 0..3 {
        into.resize(into.len() + area, value(level, c));
    }
    let left = ((side - new_width) / 2) as usize;
    let top = ((side - new_height) / 2) as usize;
    for (y, row) in small
        .buffer()
        .chunks_exact(new_width as usize * 3)
        .enumerate()
    {
        let at = (top + y) * side as usize + left;
        for (x, pixel) in row.as_chunks::<3>().0.iter().enumerate() {
            for plane in 0..3 {
                let c = channel(plane);
                into[plane * area + at + x] = value(pixel[c], c);
            }
        }
    }
    Ok(())
}

fn on_processor(builder: SessionBuilder, options: &Options) -> Result<SessionBuilder> {
    let builder = match options.on {
        // Unless told otherwise, `ort` lets ONNX Runtime choose by itself, and
        // on a Mac it then chooses CoreML.
        On::Cpu => builder
            .with_auto_device(AutoDevicePolicy::PreferCPU)
            .map_err(|error| error.to_string())?,
        #[cfg(feature = "webgpu")]
        On::WebGpu => builder
            .with_execution_providers([ort::ep::WebGPU::default().build().error_on_failure()])
            .map_err(|error| error.to_string())?,
        #[cfg(feature = "coreml")]
        On::CoreMl => {
            use ort::ep::coreml::{ComputeUnits, ModelFormat};
            let units = match options.units.as_str() {
                "all" => ComputeUnits::All,
                "gpu" => ComputeUnits::CPUAndGPU,
                "ane" => ComputeUnits::CPUAndNeuralEngine,
                other => return Err(format!("unknown units: {other}").into()),
            };
            let provider = ort::ep::CoreML::default()
                .with_model_format(ModelFormat::MLProgram)
                .with_compute_units(units);
            builder
                .with_execution_providers([provider.build().error_on_failure()])
                .map_err(|error| error.to_string())?
        }
        #[cfg(feature = "directml")]
        On::DirectMl => builder
            .with_memory_pattern(false)
            .map_err(|error| error.to_string())?
            .with_execution_providers([ort::ep::DirectML::default().build().error_on_failure()])
            .map_err(|error| error.to_string())?,
        #[allow(unreachable_patterns)]
        _ => return Err("this way to run was not built in; see --features".into()),
    };
    Ok(builder)
}

fn pictures(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut pictures = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase);
        let hidden = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with('.'));
        if !hidden
            && matches!(
                extension.as_deref(),
                Some("jpg" | "jpeg" | "png" | "gif" | "webp")
            )
        {
            pictures.push(path);
        }
    }
    pictures.sort();
    Ok(pictures)
}

/// One picture's tags on one line, the surest first in each category.
fn describe(tags: &[Tag], scores: &[f32], threshold: Option<f32>) -> String {
    let mut found: Vec<usize> = (0..tags.len())
        .filter(|&i| scores[i] > threshold.unwrap_or(tags[i].threshold))
        .collect();
    // A picture has one rating: the surest, whether or not it passes.
    found.retain(|&i| tags[i].category != RATING);
    found.extend(
        (0..tags.len())
            .filter(|&i| tags[i].category == RATING)
            .max_by(|&a, &b| scores[a].total_cmp(&scores[b])),
    );
    found.sort_by(|&a, &b| {
        (tags[a].category, scores[b])
            .partial_cmp(&(tags[b].category, scores[a]))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut line = String::new();
    let mut last = None;
    for i in found {
        let tag = &tags[i];
        if last != Some(tag.category) {
            last = Some(tag.category);
            line += &format!("\n  {}:", category_name(tag.category));
        }
        line += &format!(" {} {:.2},", tag.name, scores[i]);
    }
    line
}

/// The value that `share` of `times` are at most.
fn percentile(times: &mut [f64], share: f64) -> f64 {
    times.sort_by(f64::total_cmp);
    let at = ((times.len() as f64 * share).ceil() as usize).clamp(1, times.len());
    times[at - 1]
}

fn megabytes_now(peak: bool) -> String {
    memory::process().map_or_else(
        || "unknown".into(),
        |memory| memory::megabytes(if peak { memory.peak } else { memory.current }),
    )
}

fn run(options: &Options) -> Result<()> {
    let folder = options.model.parent().ok_or("the model has no folder")?;
    let tags = read_tags(options.tagger, folder)?;
    let pictures = pictures(&options.folder)?;
    if pictures.is_empty() {
        return Err("no pictures in that folder".into());
    }
    let input = options.tagger.input();

    let environment = ort::init().with_telemetry(false).build()?;
    let start = Instant::now();
    let mut builder = on_processor(Session::builder(&environment)?, options)?;
    if let Some(name) = &options.profile {
        builder = builder
            .with_profiling(name)
            .map_err(|error| error.to_string())?;
    }
    let mut session = builder.commit_from_file(&options.model)?;
    let load = start.elapsed().as_secs_f64();
    let loaded = megabytes_now(false);

    let input_name = session.inputs()[0].name().to_owned();
    let output = session
        .outputs()
        .iter()
        .position(|out| matches!(out.name(), "prediction" | "output" | "logits"))
        .unwrap_or(0);
    for outlet in session.inputs().iter().chain(session.outputs()) {
        println!("model: {} {}", outlet.name(), outlet.dtype());
    }

    let mut written = options.tags.as_ref().map(File::create).transpose()?;
    let shape = [1, 3, input.side as usize, input.side as usize];
    let mut values = Vec::new();
    let mut first = None;
    let (mut preparing, mut running) = (Vec::new(), Vec::new());
    let mut began = Instant::now();
    let mut round = 0;
    let mut failed = 0;
    while round < options.rounds || began.elapsed().as_secs_f64() < options.seconds {
        for path in &pictures {
            let start = Instant::now();
            let picture = match open(path) {
                Ok(picture) => picture,
                Err(error) => {
                    if round == 0 {
                        eprintln!("{}: {error}", path.display());
                        failed += 1;
                    }
                    continue;
                }
            };
            prepare(&input, &picture, &mut values)?;
            let prepared = start.elapsed().as_secs_f64();

            let start = Instant::now();
            let tensor = TensorRef::from_array_view((shape, &values[..]))?;
            let outputs = session.run(ort::inputs![input_name.as_str() => tensor])?;
            let (_, scores) = outputs[output].try_extract_tensor::<f32>()?;
            let mut scores = scores.to_vec();
            let ran = start.elapsed().as_secs_f64();

            if scores.len() != tags.len() {
                let (model, list) = (scores.len(), tags.len());
                return Err(format!("{model} scores for a list of {list} tags").into());
            }
            if options.tagger.gives_logits() {
                for score in &mut scores {
                    *score = 1.0 / (1.0 + (-*score).exp());
                }
            }
            if let (0, Some(file)) = (round, &mut written) {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                writeln!(
                    file,
                    "{name}{}",
                    describe(&tags, &scores, options.threshold)
                )?;
            }
            // The first picture also pays for setting up the graphics card,
            // so it is told apart from the rest.
            if first.is_none() {
                first = Some(ran);
                println!("ready");
                began = Instant::now();
            } else {
                preparing.push(prepared);
                running.push(ran);
            }
            std::thread::sleep(options.pause);
        }
        round += 1;
        if first.is_none() {
            return Err("no picture could be read".into());
        }
    }
    let elapsed = began.elapsed().as_secs_f64();
    if options.profile.is_some() {
        println!("profile: {}", session.end_profiling()?);
    }

    println!(
        "pictures: {} in the folder, {failed} unreadable",
        pictures.len()
    );
    println!("load: {load:.2} s");
    println!("first picture: {:.2} s", first.unwrap_or_default());
    if !running.is_empty() {
        let count = running.len();
        let mean = running.iter().sum::<f64>() / count as f64;
        println!(
            "run, {count} pictures: median {:.3} s, mean {mean:.3} s, p95 {:.3} s",
            percentile(&mut running, 0.5),
            percentile(&mut running, 0.95),
        );
        println!(
            "prepare: median {:.3} s, p95 {:.3} s",
            percentile(&mut preparing, 0.5),
            percentile(&mut preparing, 0.95),
        );
        println!("in all: {:.3} s a picture", elapsed / count as f64);
    }
    println!(
        "memory: {loaded} after loading, {} at peak",
        megabytes_now(true)
    );
    Ok(())
}

fn main() -> ExitCode {
    let options = match parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
