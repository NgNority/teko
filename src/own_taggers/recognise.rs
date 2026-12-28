//! Works out how to use an ONNX file of the user's own, from the file itself
//! and from what lies beside it. What cannot be worked out is asked for, with
//! the likely answer filled in.
//!
//! Known without asking:
//!
//! - this app's own layout, with a `tagger.txt` beside the model;
//! - a `preprocess.json` beside it, as deepghs publishes taggers;
//! - SmilingWolf's WD taggers, which take their colours together, row by row,
//!   with `selected_tags.csv` beside them.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{self, Path, PathBuf};

use serde_json::Value as Json;

use super::onnx::{self, Signature, Value};
use crate::autotag::{SETTINGS, fields, settings_lines};

/// The list of tags that the WD taggers and many others come with.
const SELECTED_TAGS: &str = "selected_tags.csv";
const PREPROCESS: &str = "preprocess.json";
const THRESHOLDS: &str = "thresholds.csv";
/// A file larger than this is not a list of tags.
const LONGEST_LIST: u64 = 32 << 20;
/// The largest picture a model may take, on a side.
const LARGEST_SIDE: u64 = 4096;
/// The size to fill in where the model takes any.
const LIKELY_SIDE: u32 = 448;

/// What is to be asked.
#[derive(Debug, Default, PartialEq)]
pub struct Ask {
    /// Which file lists the tags, and those it might be, the likeliest first.
    pub tags: Option<Vec<PathBuf>>,
    pub colors: bool,
    pub padding: bool,
    pub size: bool,
}

/// What is known of a tagger.
#[derive(Debug)]
pub struct Found {
    pub model: PathBuf,
    /// The lines of its settings file, by key, with each file in full. What is
    /// asked for has the likely answer. `tags` is missing only if no file
    /// beside the model could be the list.
    pub settings: BTreeMap<String, String>,
    pub ask: Ask,
    /// Whether `sigmoid` is only a guess, to be set right by the first run.
    pub guess_sigmoid: bool,
}

/// What the model takes and gives, as far as a tagger is concerned.
#[derive(Debug, PartialEq)]
struct Shape {
    /// The width and height of its picture, `None` if any will do.
    side: Option<u32>,
    /// Whether it takes the colours of each pixel together.
    channels_last: bool,
    /// How many scores it gives, if it says.
    scores: Option<usize>,
    /// Whether its scores still need a sigmoid, by the name of the output.
    logits: bool,
}

/// The output that has the scores, as the tagger's process picks it.
fn output(signature: &Signature) -> &Value {
    ["prediction", "output", "logits"]
        .iter()
        .find_map(|name| signature.outputs.iter().find(|out| out.name == *name))
        .unwrap_or(&signature.outputs[0])
}

/// Whether the model takes one picture and gives a list of scores.
fn shape(signature: &Signature) -> Result<Shape, String> {
    let [input] = signature.inputs.as_slice() else {
        return Err(format!(
            "it takes {} things, and a tagger takes one picture",
            signature.inputs.len()
        ));
    };
    let not_a_picture = || "what it takes is not a picture".to_owned();
    let Some(&[_, a, b, c]) = input.shape.as_deref() else {
        return Err(not_a_picture());
    };
    let channels_last = c == Some(3) && a != Some(3);
    let (colours, height, width) = if channels_last { (c, a, b) } else { (a, b, c) };
    if colours != Some(3) {
        return Err(not_a_picture());
    }
    if input.element != Some(onnx::FLOAT) {
        return Err("it does not take 32-bit numbers, which is all the app can give".to_owned());
    }
    let side = match (height, width) {
        (Some(height), Some(width)) if height != width => {
            return Err(format!(
                "it takes pictures of {width} by {height}, and the app can only give squares"
            ));
        }
        (height, width) => height.or(width),
    };
    if side.is_some_and(|side| !(1..=LARGEST_SIDE).contains(&side)) {
        return Err(not_a_picture());
    }

    let out = output(signature);
    let not_scores = || "what it gives back is not a list of scores".to_owned();
    let scores = match out.shape.as_deref() {
        None => None,
        Some(&[_, scores]) if scores.is_none_or(|scores| scores > 1) => scores,
        Some(_) => return Err(not_scores()),
    };
    if out.element != Some(onnx::FLOAT) {
        return Err(not_scores());
    }
    Ok(Shape {
        side: side.map(|side| side as u32),
        channels_last,
        scores: scores.map(|scores| scores as usize),
        logits: out.name == "logits",
    })
}

/// A file that could be the list of tags.
#[derive(Debug)]
struct List {
    path: PathBuf,
    count: usize,
    /// Whether it lists ratings, as the lists made from Danbooru do.
    ratings: bool,
}

/// What the file at `path` holds, if it could be a list of tags.
fn list(path: &Path) -> Option<List> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(extension.as_str(), "csv" | "txt") || path.file_name()? == SETTINGS {
        return None;
    }
    if fs::metadata(path).ok()?.len() > LONGEST_LIST {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text).trim_end();
    let mut lines = text.lines();
    let mut ratings = false;
    let count = if extension == "csv" {
        let header = fields(lines.next()?);
        let column = |name: &str| header.iter().position(|field| field.trim() == name);
        column("name")?;
        let category = column("category")?;
        // A file of thresholds by category has both too.
        if column("threshold").is_some() {
            return None;
        }
        lines
            .inspect(|line| {
                ratings |= fields(line).get(category).is_some_and(|c| c.trim() == "9");
            })
            .count()
    } else {
        // A file of numbers has a threshold for each tag, not the tags.
        if lines.clone().all(|line| line.trim().parse::<f32>().is_ok()) {
            return None;
        }
        lines.count()
    };
    (count > 0).then(|| List {
        path: path.to_owned(),
        count,
        ratings,
    })
}

/// The files in `folder` that could list the tags, those of the right length
/// first, then [`SELECTED_TAGS`], then by name.
fn lists(folder: &Path, scores: Option<usize>) -> Vec<List> {
    let mut lists: Vec<List> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| list(&entry.ok()?.path()))
        .collect();
    lists.sort_by_key(|list| {
        (
            scores.is_some_and(|scores| scores != list.count),
            !list.path.ends_with(SELECTED_TAGS),
            list.path.clone(),
        )
    });
    lists
}

/// The list to fill in, and whether that is sure enough not to ask.
fn which(lists: &[List], scores: Option<usize>) -> (Option<&List>, bool) {
    let first = lists.first();
    let sure = match scores {
        // Sorted so that one of the right length comes first, and among those
        // `selected_tags.csv`.
        Some(scores) => {
            let fit = lists.iter().filter(|list| list.count == scores).count();
            fit == 1 || first.is_some_and(|l| l.count == scores && l.path.ends_with(SELECTED_TAGS))
        }
        None => lists.len() == 1 || first.is_some_and(|l| l.path.ends_with(SELECTED_TAGS)),
    };
    (first, sure)
}

/// A file's name, for a message or a list to pick from.
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// What to call the tagger whose model is at `model`: the file's name, or that
/// of its folder where the file's says nothing.
fn name(model: &Path) -> String {
    let stem = model.file_stem().unwrap_or_default().to_string_lossy();
    if !stem.to_ascii_lowercase().starts_with("model") {
        return stem.into_owned();
    }
    let mut folder = model.parent();
    // Hugging Face's own cache: `models--owner--name/snapshots/<commit>`.
    if let Some(above) = folder.and_then(Path::parent)
        && above.ends_with("snapshots")
    {
        folder = above.parent();
    }
    let Some(folder) = folder.and_then(Path::file_name) else {
        return stem.into_owned();
    };
    let folder = folder.to_string_lossy();
    folder.rsplit("--").next().unwrap_or_default().to_owned()
}

/// A path as a settings file can hold it.
pub fn written(path: &Path) -> Result<String, String> {
    path.to_str()
        .filter(|text| text.trim() == *text && !text.contains(['\n', '\r']))
        .map(str::to_owned)
        .ok_or_else(|| {
            format!(
                "The name of {} has characters that the app cannot write down.",
                path.display()
            )
        })
}

/// Reads what is at `model` and beside it. An error says why it cannot be a
/// tagger.
pub fn recognise(model: &Path) -> Result<Found, String> {
    let model = path::absolute(model).map_err(|error| error.to_string())?;
    let called = file_name(&model);
    let signature = onnx::signature(&model).map_err(|error| match error.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => {
            format!("{called} is not an ONNX file.")
        }
        _ => format!("{called} could not be read: {error}."),
    })?;
    let shape = shape(&signature).map_err(|why| format!("{called} is not a tagger: {why}."))?;
    let folder = model.parent().unwrap_or(Path::new("."));

    let mut found = if folder.join(SETTINGS).is_file() {
        described(folder, &model)?
    } else {
        worked_out(folder, &model, &shape)?
    };
    let settings = &mut found.settings;
    settings.insert("model".to_owned(), written(&model)?);
    settings
        .entry("name".to_owned())
        .or_insert_with(|| name(&model));
    settings
        .entry("version".to_owned())
        .or_insert_with(|| "own".to_owned());
    Ok(found)
}

/// This app's own layout: the settings file says it all.
fn described(folder: &Path, model: &Path) -> Result<Found, String> {
    let file = folder.join(SETTINGS);
    let text =
        fs::read_to_string(&file).map_err(|error| format!("{}: {error}.", file.display()))?;
    let mut settings = settings_lines(&text)?;
    for key in ["tags", "thresholds"] {
        if let Some(value) = settings.get_mut(key)
            && !value.is_empty()
        {
            *value = written(&folder.join(value.as_str()))?;
        }
    }
    Ok(Found {
        model: model.to_owned(),
        settings,
        ask: Ask::default(),
        guess_sigmoid: false,
    })
}

/// How a `preprocess.json` says to make the model's picture.
#[derive(Debug, Default, PartialEq)]
struct Preprocess {
    side: Option<u32>,
    mean: Option<[f64; 3]>,
    std: Option<[f64; 3]>,
    bicubic: bool,
    /// `None` if it says something the app cannot do, such as cropping.
    fit: Option<Fit>,
}

#[derive(Debug, PartialEq)]
enum Fit {
    Stretch,
    Pad([u8; 3]),
}

fn three(value: &Json) -> Option<[f64; 3]> {
    match value.as_array()?.as_slice() {
        [r, g, b] => Some([r.as_f64()?, g.as_f64()?, b.as_f64()?]),
        _ => None,
    }
}

/// The colour that a `pad_to_size` stage fills with.
fn colour(value: Option<&Json>) -> Option<[u8; 3]> {
    match value {
        None => Some([255; 3]),
        Some(Json::String(name)) => match name.to_ascii_lowercase().as_str() {
            "white" | "#fff" | "#ffffff" => Some([255; 3]),
            "black" | "#000" | "#000000" => Some([0; 3]),
            "gray" | "grey" => Some([128; 3]),
            _ => None,
        },
        Some(value) => three(value).map(|colour| colour.map(|c| c.clamp(0.0, 255.0) as u8)),
    }
}

/// A side given as one number, or as the height and width of a square.
fn side(value: Option<&Json>) -> Option<u32> {
    let value = value?;
    let number = match value.as_array().map(Vec::as_slice) {
        Some([height, width]) if height == width => height,
        Some(_) => return None,
        None => value,
    };
    let side = number.as_u64()?;
    (1..=LARGEST_SIDE).contains(&side).then_some(side as u32)
}

/// The stages that deepghs writes, after torchvision's.
fn preprocess(json: &Json) -> Option<Preprocess> {
    let mut read = Preprocess::default();
    let (mut padded, mut cropped, mut stretched) = (None, false, false);
    for stage in json.get("stages")?.as_array()? {
        let kind = stage.get("type")?.as_str()?;
        match kind {
            "resize" => {
                // One number keeps the shape, which then has to be cut or
                // filled to a square.
                stretched = stage.get("size").is_some_and(Json::is_array);
                read.side = side(stage.get("size")).or(read.side);
                let how = stage.get("interpolation").and_then(Json::as_str);
                read.bicubic = !matches!(how, Some("bilinear"));
            }
            "center_crop" => {
                cropped = true;
                read.side = side(stage.get("size")).or(read.side);
            }
            "normalize" => {
                read.mean = stage.get("mean").and_then(three);
                read.std = stage.get("std").and_then(three);
            }
            kind if kind.starts_with("pad") => {
                padded = colour(stage.get("background_color"));
                read.side = side(stage.get("size")).or(read.side);
            }
            _ => {}
        }
    }
    read.fit = match padded {
        Some(colour) => Some(Fit::Pad(colour)),
        None if stretched && !cropped => Some(Fit::Stretch),
        None => None,
    };
    Some(read)
}

/// The thresholds by category that deepghs writes, as lines of a settings
/// file.
fn thresholds(text: &str) -> Vec<(String, String)> {
    let mut lines = text.lines();
    let header = fields(lines.next().unwrap_or_default());
    let column = |name: &str| header.iter().position(|field| field.trim() == name);
    let (Some(category), Some(threshold)) = (column("category"), column("threshold")) else {
        return Vec::new();
    };
    lines
        .filter_map(|line| {
            let line = fields(line);
            let word = match line.get(category)?.trim() {
                "0" => "general",
                "1" => "artist",
                "3" => "series",
                "4" => "character",
                "5" => "meta",
                _ => return None,
            };
            let value = line.get(threshold)?.trim();
            let number: f32 = value.parse().ok()?;
            (0.0..=1.0)
                .contains(&number)
                .then(|| (format!("threshold.{word}"), value.to_owned()))
        })
        .collect()
}

fn numbers(three: [f64; 3]) -> String {
    let [r, g, b] = three;
    format!("{r} {g} {b}")
}

/// Fills in what can be told from the files, and asks for the rest.
fn worked_out(folder: &Path, model: &Path, shape: &Shape) -> Result<Found, String> {
    let preprocess = fs::read_to_string(folder.join(PREPROCESS))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .and_then(|json| preprocess(&json));
    let lists = lists(folder, shape.scores);
    let (list, sure) = which(&lists, shape.scores);
    // SmilingWolf's: the only ones that take rows of whole pixels and list
    // their tags this way.
    let wd = preprocess.is_none()
        && shape.channels_last
        && lists.iter().any(|list| list.path.ends_with(SELECTED_TAGS));

    let mut settings = BTreeMap::new();
    let mut set = |key: &str, value: String| settings.insert(key.to_owned(), value);
    let mut ask = Ask {
        tags: (!sure).then(|| lists.iter().map(|list| list.path.clone()).collect()),
        ..Ask::default()
    };
    if let Some(list) = list {
        set("tags", written(&list.path)?);
    }

    let said = preprocess.as_ref();
    let side = shape.side.or(said.and_then(|said| said.side));
    ask.size = side.is_none();
    set("size", side.unwrap_or(LIKELY_SIDE).to_string());

    // As the makers of each give a picture to their models: the WD taggers the
    // numbers from 0 to 255 as they are, and others from -1 to 1.
    let (colors, mean, std) = if let Some(said) = said {
        let mean = said.mean.unwrap_or([0.0; 3]);
        ("rgb", numbers(mean), numbers(said.std.unwrap_or([1.0; 3])))
    } else if shape.channels_last {
        ask.colors = !wd;
        ("bgr", "0".to_owned(), (1.0 / 255.0).to_string())
    } else {
        ask.colors = true;
        // Lists with ratings are mostly those of the WD family, which takes
        // blue first.
        let danbooru = list.is_some_and(|list| list.ratings);
        let colors = if danbooru { "bgr" } else { "rgb" };
        (colors, "0.5".to_owned(), "0.5".to_owned())
    };
    set("colors", colors.to_owned());
    set("mean", mean);
    set("std", std);
    let bicubic = said.is_none_or(|said| said.bicubic);
    set(
        "resize",
        if bicubic { "bicubic" } else { "bilinear" }.to_owned(),
    );

    let fit = match said {
        Some(said) => said.fit.as_ref(),
        None => None,
    };
    ask.padding = fit.is_none() && !wd;
    if fit == Some(&Fit::Stretch) {
        set("fit", "stretch".to_owned());
    } else {
        let [r, g, b] = match fit {
            Some(&Fit::Pad(colour)) => colour,
            _ => [255; 3],
        };
        set("fit", "pad".to_owned());
        set("pad", format!("{r} {g} {b}"));
    }

    set(
        "sigmoid",
        if shape.logits { "yes" } else { "no" }.to_owned(),
    );
    set("threshold", "0.35".to_owned());
    set("threshold.character", "0.85".to_owned());
    if let Ok(text) = fs::read_to_string(folder.join(THRESHOLDS)) {
        for (key, value) in thresholds(&text) {
            set(&key, value);
        }
    }

    Ok(Found {
        model: model.to_owned(),
        settings,
        ask,
        guess_sigmoid: !shape.logits,
    })
}

#[cfg(test)]
mod tests;
