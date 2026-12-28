//! A tagger's folder: the model, its list of tags, and the settings file that
//! says how the two are used.
//!
//! The settings file, [`SETTINGS`], has one `key = value` to a line. A line
//! that starts with `#` is a note. Files are named relative to the folder.
//! The taggers that come with the app and the user's own are described alike.
//!
//! | Key | Value |
//! | --- | --- |
//! | `name` | What the tagger is called. The library records tags under it. |
//! | `version` | Which version of it this is. |
//! | `model` | The ONNX file. |
//! | `tags` | The list of tags, in the order of the model's scores. |
//! | `size` | The width and height of the picture the model takes. |
//! | `colors` | `rgb` or `bgr`, the order it takes them in. |
//! | `mean`, `std` | Each colour, from 0 to 1, is given as `(colour - mean) / std`. One number, or one each for red, green and blue. |
//! | `resize` | `bilinear` or `bicubic`. |
//! | `fit` | `pad` keeps the picture's shape and fills the rest of the square. `stretch` does not keep it. |
//! | `pad` | With `fit = pad`, the colour to fill with, from 0 to 255: one number for a grey, or red, green and blue. |
//! | `sigmoid` | `yes` if the model's scores still need a sigmoid, else `no`. |
//! | `threshold` | What a score must reach for the picture to get the tag. |
//! | `threshold.general` and so on | The same for one category: `general`, `character`, `series`, `artist` or `meta`. |
//! | `thresholds` | Instead, a file with one threshold for each tag, a line for a line of `tags`. |
//!
//! A list of tags whose name ends in `.csv` has a header with `name` and
//! `category` columns, numbered as Danbooru numbers them, with 9 for a rating.
//! Any other list has one general tag to a line.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use fast_image_resize::FilterType;

use crate::library::{Category, Rating, SCORE_FLOOR, TagScore};

/// The name of the settings file in a tagger's folder.
pub const SETTINGS: &str = "tagger.txt";
/// The largest picture a model may take, on a side.
const LARGEST_SIDE: u32 = 4096;
/// What an unknown tag must reach, where every tag has a threshold of its own.
const FALLBACK_THRESHOLD: f32 = 0.5;

/// What the error says, at its start, when the model's numbers are not scores.
pub const NOT_SCORES: &str = "the model's scores are not from 0 to 1";

const CATEGORIES: [Category; 5] = [
    Category::General,
    Category::Character,
    Category::Series,
    Category::Artist,
    Category::Meta,
];

/// What one of the model's scores is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Meaning {
    Tag(Category),
    Rating(Rating),
}

#[derive(Debug)]
pub(super) struct Label {
    pub name: String,
    pub meaning: Meaning,
}

/// How the model takes a picture.
#[derive(Debug)]
pub(super) struct Input {
    pub side: u32,
    pub bgr: bool,
    /// Red, green, blue.
    pub mean: [f32; 3],
    pub std: [f32; 3],
    pub filter: FilterType,
    /// The colour around a picture that keeps its shape. `None` stretches it.
    pub pad: Option<[u8; 3]>,
}

/// What a tagger said about one picture, ready for
/// [`crate::library::TaggerResult`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scores {
    /// Every tag that scored at least [`SCORE_FLOOR`], whatever its threshold.
    pub tags: Vec<TagScore>,
    /// How sure it was of each rating. Empty from a tagger that gives none.
    pub ratings: Vec<(Rating, f32)>,
}

/// A tagger's folder, read and checked. That the model and the list of tags
/// belong together is only known once the model is loaded.
#[derive(Debug)]
pub struct Model {
    folder: PathBuf,
    name: String,
    version: String,
    pub(super) file: PathBuf,
    pub(super) input: Input,
    pub(super) sigmoid: bool,
    /// The list of tags, for messages.
    pub(super) list: String,
    pub(super) labels: Vec<Label>,
    /// What a tag must reach, by name, where each has its own.
    each: HashMap<String, f32>,
    /// What a tag of each of [`CATEGORIES`] must reach otherwise.
    by_category: [f32; 5],
}

/// What the lines of a settings file say, by key.
pub fn settings_lines(text: &str) -> Result<std::collections::BTreeMap<String, String>, String> {
    Ok(Settings::read(text)?.values.into_iter().collect())
}

/// The settings file's lines, by key.
struct Settings {
    values: HashMap<String, String>,
}

impl Settings {
    fn read(text: &str) -> Result<Self, String> {
        let mut values = HashMap::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| format!("{SETTINGS}: \"{line}\" is not `key = value`"))?;
            let (key, value) = (key.trim().to_owned(), value.trim().to_owned());
            if values.insert(key.clone(), value).is_some() {
                return Err(format!("{SETTINGS} sets {key} twice"));
            }
        }
        Ok(Self { values })
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.values
            .get(key)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }

    fn need(&self, key: &str) -> Result<&str, String> {
        self.get(key)
            .ok_or_else(|| format!("{SETTINGS} does not say {key}"))
    }

    /// One of two words.
    fn either(&self, key: &str, one: &str, other: &str) -> Result<bool, String> {
        match self.need(key)? {
            value if value.eq_ignore_ascii_case(one) => Ok(true),
            value if value.eq_ignore_ascii_case(other) => Ok(false),
            value => Err(format!(
                "{SETTINGS}: {key} is {value}, not {one} or {other}"
            )),
        }
    }

    /// One number, which stands for all three, or three.
    fn three(&self, key: &str) -> Result<[f32; 3], String> {
        let value = self.need(key)?;
        let wrong = || format!("{SETTINGS}: {key} is {value}, not one number or three");
        let numbers: Vec<f32> = value
            .split([' ', ',', '\t'])
            .filter(|part| !part.is_empty())
            .map(|part| part.parse().ok().filter(|number: &f32| number.is_finite()))
            .collect::<Option<_>>()
            .ok_or_else(wrong)?;
        match numbers[..] {
            [all] => Ok([all; 3]),
            [r, g, b] => Ok([r, g, b]),
            _ => Err(wrong()),
        }
    }

    fn threshold(&self, key: &str) -> Result<Option<f32>, String> {
        self.get(key)
            .map(|value| {
                threshold(value).ok_or_else(|| {
                    format!("{SETTINGS}: {key} is {value}, not a number from 0 to 1")
                })
            })
            .transpose()
    }
}

fn threshold(value: &str) -> Option<f32> {
    let number: f32 = value.trim().parse().ok()?;
    (0.0..=1.0).contains(&number).then_some(number)
}

fn read(folder: &Path, name: &str) -> Result<String, String> {
    let path = folder.join(name);
    fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
}

/// The fields of one line of a CSV file.
pub fn fields(line: &str) -> Vec<String> {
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

fn rating(name: &str) -> Option<Rating> {
    let name = name.to_ascii_lowercase();
    Some(match name.strip_prefix("rating:").unwrap_or(&name) {
        "g" | "general" | "safe" => Rating::General,
        "s" | "sensitive" => Rating::Sensitive,
        "q" | "questionable" => Rating::Questionable,
        "e" | "explicit" => Rating::Explicit,
        _ => return None,
    })
}

/// Danbooru's numbers for categories. PixAI calls 1 "style", and lists artists
/// there.
fn meaning(name: &str, number: &str) -> Result<Meaning, String> {
    Ok(Meaning::Tag(match number.trim() {
        "0" => Category::General,
        "1" => Category::Artist,
        "3" => Category::Series,
        "4" => Category::Character,
        "5" => Category::Meta,
        "9" => {
            return rating(name)
                .map(Meaning::Rating)
                .ok_or_else(|| format!("{name} is not a rating that is known"));
        }
        other => return Err(format!("{name} is in the unknown category {other}")),
    }))
}

/// The labels in a list of tags, in the order of the model's scores.
fn labels(list: &str, text: &str) -> Result<Vec<Label>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines: Vec<&str> = text.lines().collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    let labels = if list.to_ascii_lowercase().ends_with(".csv") {
        let mut lines = lines.into_iter();
        let header = fields(lines.next().unwrap_or_default());
        let column = |name: &str| {
            header
                .iter()
                .position(|field| field.trim() == name)
                .ok_or_else(|| format!("{list} has no {name} column"))
        };
        let (name, category) = (column("name")?, column("category")?);
        lines
            .enumerate()
            .map(|(number, line)| {
                let line = fields(line);
                let (Some(name), Some(category)) = (line.get(name), line.get(category)) else {
                    return Err(format!("{list}: line {} is cut short", number + 2));
                };
                Ok(Label {
                    name: name.clone(),
                    meaning: meaning(name, category).map_err(|why| format!("{list}: {why}"))?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?
    } else {
        // An empty line still has its place among the scores.
        lines
            .into_iter()
            .map(|line| Label {
                name: line.trim().to_owned(),
                meaning: Meaning::Tag(Category::General),
            })
            .collect()
    };
    if labels.is_empty() {
        return Err(format!("{list} lists no tags"));
    }
    Ok(labels)
}

impl Model {
    /// Reads the tagger in `folder`.
    pub fn open(folder: &Path) -> Result<Self, String> {
        let settings = Settings::read(&read(folder, SETTINGS)?)?;

        let file = folder.join(settings.need("model")?);
        if !file.is_file() {
            return Err(format!("{} is missing", file.display()));
        }
        let side = settings.need("size")?;
        let side = side
            .parse()
            .ok()
            .filter(|side| (1..=LARGEST_SIDE).contains(side))
            .ok_or_else(|| format!("{SETTINGS}: size is {side}, not a width in pixels"))?;
        let std = settings.three("std")?;
        if std.contains(&0.0) {
            return Err(format!("{SETTINGS}: std cannot be 0"));
        }
        let filter = if settings.either("resize", "bilinear", "bicubic")? {
            FilterType::Bilinear
        } else {
            FilterType::CatmullRom
        };
        let pad = if settings.either("fit", "pad", "stretch")? {
            let colour = settings.three("pad")?;
            if colour.iter().any(|c| !(0.0..=255.0).contains(c)) {
                return Err(format!("{SETTINGS}: pad is a colour from 0 to 255"));
            }
            Some(colour.map(|c| c.round() as u8))
        } else {
            None
        };
        let input = Input {
            side,
            bgr: settings.either("colors", "bgr", "rgb")?,
            mean: settings.three("mean")?,
            std,
            filter,
            pad,
        };

        let list = settings.need("tags")?.to_owned();
        let labels = labels(&list, &read(folder, &list)?)?;

        let mut each = HashMap::new();
        let mut by_category = [FALLBACK_THRESHOLD; 5];
        if let Some(name) = settings.get("thresholds") {
            let text = read(folder, name)?;
            let lines: Vec<&str> = text.trim_end().lines().collect();
            if lines.len() != labels.len() {
                return Err(format!(
                    "{name} has {} thresholds, but {list} lists {} tags",
                    lines.len(),
                    labels.len()
                ));
            }
            for (number, (label, line)) in labels.iter().zip(lines).enumerate() {
                let needed = threshold(line).ok_or_else(|| {
                    format!("{name}: line {} is not a number from 0 to 1", number + 1)
                })?;
                // Of a tag listed twice, the easier to reach.
                each.entry(label.name.clone())
                    .and_modify(|other: &mut f32| *other = other.min(needed))
                    .or_insert(needed);
            }
        } else {
            let all = settings.threshold("threshold")?;
            for (category, needed) in CATEGORIES.into_iter().zip(&mut by_category) {
                let key = format!("threshold.{}", category.word());
                match settings.threshold(&key)?.or(all) {
                    Some(set) => *needed = set,
                    None if labels
                        .iter()
                        .any(|label| label.meaning == Meaning::Tag(category)) =>
                    {
                        return Err(format!("{SETTINGS} does not say threshold or {key}"));
                    }
                    None => {}
                }
            }
        }

        Ok(Self {
            folder: folder.to_owned(),
            name: settings.need("name")?.to_owned(),
            version: settings.need("version")?.to_owned(),
            file,
            input,
            sigmoid: settings.either("sigmoid", "yes", "no")?,
            list,
            labels,
            each,
            by_category,
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    /// What a score must reach for a picture to get the tag, for
    /// [`crate::library::Edit::record_results`].
    pub fn needed(&self, name: &str, category: Category) -> f32 {
        if let Some(&needed) = self.each.get(name) {
            return needed;
        }
        CATEGORIES
            .iter()
            .position(|&c| c == category)
            .map_or(FALLBACK_THRESHOLD, |at| self.by_category[at])
    }

    /// Makes sense of the model's scores, one for each label.
    pub(super) fn scores(&self, raw: &[f32]) -> Result<Scores, String> {
        if raw.len() != self.labels.len() {
            return Err(self.wrong_length(raw.len()));
        }
        if raw.iter().any(|score| !(0.0..=1.0).contains(score)) {
            return Err(format!("{NOT_SCORES}: {SETTINGS} may need `sigmoid = yes`"));
        }
        let mut scores = Scores::default();
        for (label, &score) in self.labels.iter().zip(raw) {
            match label.meaning {
                Meaning::Rating(rating) => scores.ratings.push((rating, score)),
                Meaning::Tag(category) if score >= SCORE_FLOOR && !label.name.is_empty() => {
                    scores.tags.push(TagScore {
                        name: label.name.clone(),
                        category,
                        score,
                    });
                }
                Meaning::Tag(_) => {}
            }
        }
        Ok(scores)
    }

    pub(super) fn wrong_length(&self, scores: usize) -> String {
        format!(
            "the model gives {scores} scores, but {} lists {} tags",
            self.list,
            self.labels.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    const TINY: &str = "\
# A note.
name = Tiny
version = 1
model = tiny.onnx
tags = tags.csv
size = 4
colors = rgb
mean = 0
std = 1
resize = bilinear
fit = pad
pad = 255
sigmoid = yes
threshold = 0.5
threshold.character = 0.9
";
    const TAGS: &str = "tag_id,name,category,count\n\
        0,sky,0,5\n1,\"a,b\",4,1\n2,some_artist,1,1\n3,rating:q,9,1\n4,general,9,1\n";

    fn open(label: &str, settings: &str, tags: &str) -> Result<Model, String> {
        let dir = TempDir::new(label);
        fs::write(dir.path().join(SETTINGS), settings).unwrap();
        fs::write(dir.path().join("tags.csv"), tags).unwrap();
        fs::write(dir.path().join("tags.txt"), "one\ntwo\n").unwrap();
        fs::write(dir.path().join("each.txt"), "0.25\n1.0\n").unwrap();
        fs::write(dir.path().join("tiny.onnx"), "").unwrap();
        Model::open(dir.path())
    }

    #[test]
    fn reads_the_settings_and_the_tags() {
        let model = open("model", TINY, TAGS).unwrap();
        assert_eq!((model.name(), model.version()), ("Tiny", "1"));
        assert_eq!(model.input.side, 4);
        assert_eq!(model.input.pad, Some([255; 3]));
        let meanings: Vec<Meaning> = model.labels.iter().map(|label| label.meaning).collect();
        assert_eq!(
            meanings,
            [
                Meaning::Tag(Category::General),
                Meaning::Tag(Category::Character),
                Meaning::Tag(Category::Artist),
                Meaning::Rating(Rating::Questionable),
                Meaning::Rating(Rating::General),
            ]
        );
        assert_eq!(model.labels[1].name, "a,b");
        assert_eq!(model.needed("sky", Category::General), 0.5);
        assert_eq!(model.needed("a,b", Category::Character), 0.9);
    }

    #[test]
    fn a_plain_list_can_have_a_threshold_for_each_tag() {
        let settings = TINY.replace("tags.csv", "tags.txt").replace(
            "threshold = 0.5\nthreshold.character = 0.9",
            "thresholds = each.txt",
        );
        let model = open("model-each", &settings, TAGS).unwrap();
        assert_eq!(model.needed("one", Category::General), 0.25);
        assert_eq!(model.needed("two", Category::General), 1.0);
        assert_eq!(model.needed("gone", Category::General), FALLBACK_THRESHOLD);
    }

    #[test]
    fn keeps_every_score_that_a_threshold_could_reach() {
        let model = open("model-scores", TINY, TAGS).unwrap();
        let scores = model.scores(&[0.2, 0.05, 1.0, 0.0, 0.7]).unwrap();
        let tags: Vec<(&str, f32)> = scores
            .tags
            .iter()
            .map(|tag| (tag.name.as_str(), tag.score))
            .collect();
        assert_eq!(tags, [("sky", 0.2), ("some_artist", 1.0)]);
        assert_eq!(
            scores.ratings,
            [(Rating::Questionable, 0.0), (Rating::General, 0.7)]
        );

        let short = model.scores(&[0.2]).unwrap_err();
        assert!(
            short.contains("1 scores, but tags.csv lists 5 tags"),
            "{short}"
        );
        for wrong in [2.5, -1.0, f32::NAN] {
            let error = model.scores(&[wrong, 0.0, 0.0, 0.0, 0.0]).unwrap_err();
            assert!(error.contains("sigmoid"), "{error}");
        }
    }

    #[test]
    fn says_what_is_missing_or_does_not_fit() {
        let without = |key: &str| {
            TINY.lines()
                .filter(|line| !line.starts_with(key))
                .collect::<Vec<_>>()
                .join("\n")
        };
        for key in [
            "name", "version", "model", "tags", "size", "colors", "mean", "std", "resize", "fit",
            "pad", "sigmoid",
        ] {
            let error = open("model-missing", &without(key), TAGS).unwrap_err();
            assert!(error.contains(&format!("does not say {key}")), "{error}");
        }
        let error = open("model-threshold", &without("threshold ="), TAGS).unwrap_err();
        assert!(error.contains("threshold.general"), "{error}");

        for (from, to, says) in [
            ("size = 4", "size = 0", "size is 0"),
            ("colors = rgb", "colors = red", "not bgr or rgb"),
            ("std = 1", "std = 0", "std cannot be 0"),
            ("mean = 0", "mean = 0 1", "not one number or three"),
            ("pad = 255", "pad = 300", "from 0 to 255"),
            ("threshold = 0.5", "threshold = 2", "from 0 to 1"),
            (
                "model = tiny.onnx",
                "model = gone.onnx",
                "gone.onnx is missing",
            ),
            ("tags = tags.csv", "tags = gone.csv", "gone.csv"),
            ("name = Tiny", "name Tiny", "not `key = value`"),
            (
                "name = Tiny",
                "name = Tiny\nname = Other",
                "sets name twice",
            ),
            (
                "tags = tags.csv",
                "tags = tags.csv\nthresholds = each.txt",
                "2 thresholds, but tags.csv lists 5",
            ),
        ] {
            let error = open("model-wrong", &TINY.replace(from, to), TAGS).unwrap_err();
            assert!(error.contains(says), "{to}: {error}");
        }
        for (tags, says) in [
            ("", "no name column"),
            ("name,category\n", "lists no tags"),
            ("name,category\nsky\n", "cut short"),
            ("name,category\nsky,7\n", "unknown category 7"),
            ("name,category\nmaybe,9\n", "not a rating"),
        ] {
            let error = open("model-tags", TINY, tags).unwrap_err();
            assert!(error.contains(says), "{tags:?}: {error}");
        }
        let nowhere = TempDir::new("model-nowhere");
        let error = Model::open(nowhere.path()).unwrap_err();
        assert!(error.contains(SETTINGS), "{error}");
    }
}
