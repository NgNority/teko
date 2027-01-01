//! The filters, such as `width:>1000`, and reading their values.
//!
//! Every number is compared as a whole number in a unit fine enough for it:
//! pixels, bytes, milliseconds, seconds or hundredths of a ratio.

use jiff::Span;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use crate::library::{Category, Kind, Rating};

/// The names that make `name:value` a filter rather than a tag.
pub const KEYS: [&str; 25] = [
    "rating", "is", "tagcount", "gentags", "chartags", "copytags", "arttags", "metatags", "width",
    "height", "mpixels", "ratio", "filesize", "filetype", "duration", "date", "added", "age",
    "folder", "name", "stars", "tagger", "tagged", "unsure", "order",
];

/// What may follow `key:`, to suggest, each with what it means. All that there
/// is for a filter that takes words, and examples for one that takes numbers or
/// dates.
pub fn values(key: &str) -> &'static [(&'static str, &'static str)] {
    match key {
        "rating" => &[
            ("g", "general"),
            ("s", "sensitive"),
            ("q", "questionable"),
            ("e", "explicit"),
        ],
        "is" => &[
            ("sfw", "rated g or s"),
            ("nsfw", "rated q or e"),
            ("animated", "moves"),
            ("favorite", "your favorites"),
        ],
        "filetype" => &[
            ("jpg", ""),
            ("png", ""),
            ("webp", ""),
            ("gif", ""),
            ("mp4", "video"),
            ("webm", "video"),
        ],
        "tagcount" => &[("0", "untagged"), ("<10", "few tags"), (">30", "many tags")],
        "gentags" | "chartags" | "copytags" | "arttags" | "metatags" => {
            &[("0", "none"), (">=1", "at least one")]
        }
        "width" => &[(">=1920", "that wide or more"), ("<1000", "narrower")],
        "height" => &[(">=1080", "that tall or more"), ("<1000", "shorter")],
        "mpixels" => &[(">4", "megapixels"), ("<1", "small")],
        "ratio" => &[
            ("16:9", "widescreen"),
            ("1:1", "square"),
            ("<1", "tall"),
            (">1", "wide"),
        ],
        "filesize" => &[(">2mb", "large"), ("<200kb", "small")],
        "duration" => &[(">5", "seconds"), ("<2", "short loops")],
        "date" => &[("2026", "a year"), ("2026-12", "a month")],
        "added" => &[(">=2026-12-01", "since a day"), ("2026-12", "a month")],
        "age" => &[
            ("<1d", "added today"),
            ("<1w", "this week"),
            ("<1mo", "this month"),
        ],
        "stars" => &[(">=4", "4 or 5 stars"), ("5", ""), ("0", "not rated")],
        // The names of the taggers are suggested too, which only the library
        // knows.
        "tagger" => &[
            ("any", "tagged automatically"),
            ("none", "not tagged automatically"),
        ],
        "tagged" => &[
            ("<1d", "tagged today"),
            ("<1w", "this week"),
            ("<1mo", "this month"),
        ],
        "unsure" => &[(">0", "tags that only just passed"), (">5", "many of them")],
        "folder" | "name" => &[],
        _ => &[],
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    Rating(Vec<Rating>),
    Animated,
    Favorite,
    /// How many tags, of one category or of all.
    TagCount(Option<Category>, Ranges),
    Width(Ranges),
    Height(Ranges),
    /// In pixels.
    Pixels(Ranges),
    /// Width over height, in hundredths.
    Ratio(Ranges),
    Filesize(Ranges),
    Kind(Vec<Kind>),
    /// In milliseconds.
    Duration(Ranges),
    /// The file's date, in seconds since 1970.
    Date(Ranges),
    Added(Ranges),
    /// Seconds since the picture was added.
    Age(Ranges),
    Stars(Ranges),
    Folder(Pattern),
    Name(Pattern),
    /// Whether a tagger has looked at it. Those of one name are
    /// [`super::query::Node::Tagger`].
    Looked(bool),
    /// Seconds since a tagger looked at it.
    Tagged(Ranges),
    /// How many of its automatic tags only just passed.
    Unsure(Ranges),
}

/// Lowercase text to find, in which `*` stands for any run of characters.
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern(String);

impl Pattern {
    pub fn matches(&self, text: &str) -> bool {
        glob(&self.0, text)
    }
}

/// Whether the whole of `text` fits `pattern`, where `*` is any run.
pub fn glob(pattern: &str, text: &str) -> bool {
    let Some((first, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(mut text) = text.strip_prefix(first) else {
        return false;
    };
    let (middle, last) = rest.rsplit_once('*').unwrap_or(("", rest));
    for part in middle.split('*') {
        let Some(at) = text.find(part) else {
            return false;
        };
        text = &text[at + part.len()..];
    }
    text.ends_with(last)
}

/// The numbers a filter accepts: any of these spans, ends included.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ranges(Vec<(i64, i64)>);

impl Ranges {
    pub fn contains(&self, value: i64) -> bool {
        self.0
            .iter()
            .any(|&(from, to)| from <= value && value <= to)
    }
}

/// One number or date as typed.
#[derive(Clone, Copy)]
struct Value {
    /// What `>`, `<` and `..` count from.
    low: i64,
    high: i64,
    /// What the value alone accepts: `filesize:2mb` is not a single byte.
    equal: (i64, i64),
}

impl Value {
    fn exact(number: i64) -> Self {
        Self {
            low: number,
            high: number,
            equal: (number, number),
        }
    }
}

/// Reads `>x`, `>=x`, `<x`, `<=x`, `x..y`, `..y`, `x..` and `x,y`.
fn ranges(text: &str, value: impl Fn(&str) -> Result<Value, String>) -> Result<Ranges, String> {
    let above = |number: i64| number.saturating_add(1);
    let below = |number: i64| number.saturating_sub(1);
    let one = |part: &str| -> Result<(i64, i64), String> {
        Ok(if let Some(rest) = part.strip_prefix(">=") {
            (value(rest)?.low, i64::MAX)
        } else if let Some(rest) = part.strip_prefix("<=") {
            (i64::MIN, value(rest)?.high)
        } else if let Some(rest) = part.strip_prefix('>') {
            (above(value(rest)?.high), i64::MAX)
        } else if let Some(rest) = part.strip_prefix('<') {
            (i64::MIN, below(value(rest)?.low))
        } else if let Some((from, to)) = part.split_once("..") {
            match (from.is_empty(), to.is_empty()) {
                (true, true) => return Err("`..` needs a number on one side".to_owned()),
                (true, false) => (i64::MIN, value(to)?.high),
                (false, true) => (value(from)?.low, i64::MAX),
                (false, false) => {
                    let (mut from, mut to) = (value(from)?, value(to)?);
                    // Either way round means the same.
                    if from.low > to.low {
                        (from, to) = (to, from);
                    }
                    (from.low, to.high)
                }
            }
        } else {
            value(part)?.equal
        })
    };
    text.split(',')
        .map(one)
        .collect::<Result<_, _>>()
        .map(Ranges)
}

/// A number that is not negative, and how many digits follow its point.
fn number(text: &str) -> Result<(f64, i32), String> {
    let wrong = || format!("`{text}` is not a number");
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Err(wrong());
    }
    let value: f64 = text.parse().map_err(|_| wrong())?;
    if value > 1e15 {
        return Err(format!("`{text}` is too large"));
    }
    let decimals = text.split_once('.').map_or(0, |(_, after)| after.len());
    Ok((value, decimals.min(9) as i32))
}

fn whole(text: &str) -> Result<Value, String> {
    if text.contains('.') {
        return Err(format!("`{text}` is not a whole number"));
    }
    Ok(Value::exact(number(text)?.0 as i64))
}

/// A number with a unit. Alone, it accepts all that rounds to what was typed.
fn measure(text: &str, unit: impl Fn(&str) -> Option<f64>) -> Result<Value, String> {
    let end = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(text.len());
    let (digits, name) = text.split_at(end);
    let (value, decimals) = number(digits)?;
    let unit = unit(name).ok_or_else(|| format!("`{name}` is not a unit known here"))?;
    let exact = (value * unit).round() as i64;
    let half = unit * 0.5 / 10f64.powi(decimals);
    let from = (value * unit - half).ceil() as i64;
    // Up to but not including the next value that would round the other way.
    let to = (value * unit + half).ceil() as i64 - 1;
    Ok(Value {
        low: exact,
        high: exact,
        equal: (from.min(exact), to.max(exact)),
    })
}

fn filesize(text: &str) -> Result<Value, String> {
    measure(text, |unit| match unit {
        "" | "b" => Some(1.0),
        "k" | "kb" => Some(1024.0),
        "m" | "mb" => Some(1024.0 * 1024.0),
        "g" | "gb" => Some(1024.0 * 1024.0 * 1024.0),
        _ => None,
    })
}

fn duration(text: &str) -> Result<Value, String> {
    measure(text, |unit| match unit {
        "ms" => Some(1.0),
        "" | "s" => Some(1000.0),
        "m" | "mi" | "min" => Some(60_000.0),
        "h" => Some(3_600_000.0),
        _ => None,
    })
}

fn mpixels(text: &str) -> Result<Value, String> {
    measure(text, |unit| unit.is_empty().then_some(1_000_000.0))
}

/// `16:9`, `16/9` or `1.78`, in hundredths.
fn ratio(text: &str) -> Result<Value, String> {
    let ratio = match text.split_once([':', '/']) {
        Some((width, height)) => {
            let height = number(height)?.0;
            if height == 0.0 {
                return Err(format!("`{text}` divides by zero"));
            }
            number(width)?.0 / height
        }
        None => number(text)?.0,
    };
    Ok(Value::exact(hundredths(ratio)))
}

pub fn hundredths(ratio: f64) -> i64 {
    (ratio * 100.0).round() as i64
}

/// How long ago, such as `3d` or `2weeks`, in seconds. Alone, it accepts an
/// age that many whole units old.
fn age(text: &str) -> Result<Value, String> {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, name) = text.split_at(end);
    let unit: i64 = match name {
        "s" | "sec" | "secs" | "second" | "seconds" => 1,
        "mi" | "min" | "mins" | "minute" | "minutes" => 60,
        "h" | "hour" | "hours" => 3600,
        "d" | "day" | "days" => 86_400,
        "w" | "week" | "weeks" => 7 * 86_400,
        "mo" | "month" | "months" => 30 * 86_400,
        "y" | "year" | "years" => 365 * 86_400,
        _ => {
            return Err(format!(
                "`{text}` needs a unit: s, mi (minutes), h, d, w, mo (months) or y"
            ));
        }
    };
    let count = match whole(digits) {
        Ok(count) => count.low,
        Err(_) => return Err(format!("`{text}` is not an age, such as 3d or 2w")),
    };
    let from = count.saturating_mul(unit);
    Ok(Value {
        low: from,
        high: from,
        equal: (from, from.saturating_add(unit - 1)),
    })
}

/// `2026`, `2026-12` or `2026-12-27`, as the seconds it lasts.
fn date(text: &str, zone: &TimeZone) -> Result<Value, String> {
    let wrong = || format!("`{text}` is not a date such as 2026-12-27, 2026-12 or 2026");
    let mut parts = text.split(['-', '/']);
    let mut part = |length: std::ops::RangeInclusive<usize>| match parts.next() {
        None => Ok(None),
        Some(part) if length.contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()) => {
            part.parse::<i16>().map(Some).map_err(|_| wrong())
        }
        Some(_) => Err(wrong()),
    };
    let year = part(4..=4)?.ok_or_else(wrong)?;
    let month = part(1..=2)?;
    let day = part(1..=2)?;
    if parts.next().is_some() {
        return Err(wrong());
    }
    let first =
        Date::new(year, month.unwrap_or(1) as i8, day.unwrap_or(1) as i8).map_err(|_| wrong())?;
    let length = match (month, day) {
        (Some(_), Some(_)) => Span::new().days(1),
        (Some(_), None) => Span::new().months(1),
        _ => Span::new().years(1),
    };
    let next = first.checked_add(length).map_err(|_| wrong())?;
    let start = |date: Date| {
        date.to_zoned_datetime(zone.clone())
            .map(|start| start.timestamp().as_second())
            .map_err(|_| wrong())
    };
    let (from, to) = (start(first)?, start(next)? - 1);
    Ok(Value {
        low: from,
        high: to,
        equal: (from, to),
    })
}

/// Reads a comma-separated list of words.
fn words<T: Copy>(
    text: &str,
    word: impl Fn(&str) -> Option<T>,
    known: &str,
) -> Result<Vec<T>, String> {
    text.split(',')
        .map(|part| word(part).ok_or_else(|| format!("`{part}` is not one of {known}")))
        .collect()
}

fn pattern(text: &str) -> Result<String, String> {
    let text = match text.strip_prefix('"') {
        Some(quoted) => quoted
            .strip_suffix('"')
            .ok_or("this quote is never closed")?,
        None => text,
    };
    if text.is_empty() {
        return Err("there is nothing to look for".to_owned());
    }
    Ok(text.replace('\\', "/"))
}

/// The filter `key:value`, both lowercase. `key` is one of [`KEYS`] other than
/// `order`.
pub fn parse(key: &str, value: &str, zone: &TimeZone) -> Result<Filter, String> {
    if value.is_empty() {
        return Err(format!("`{key}:` needs a value"));
    }
    let count = |category| ranges(value, whole).map(|ranges| Filter::TagCount(category, ranges));
    Ok(match key {
        "rating" => Filter::Rating(words(
            value,
            |word| match word {
                "g" | "general" => Some(Rating::General),
                "s" | "sensitive" => Some(Rating::Sensitive),
                "q" | "questionable" => Some(Rating::Questionable),
                "e" | "explicit" => Some(Rating::Explicit),
                _ => None,
            },
            "g, s, q and e",
        )?),
        "is" => match value {
            "sfw" => Filter::Rating(vec![Rating::General, Rating::Sensitive]),
            "nsfw" => Filter::Rating(vec![Rating::Questionable, Rating::Explicit]),
            "animated" => Filter::Animated,
            "favorite" | "favourite" => Filter::Favorite,
            _ => {
                return Err(format!(
                    "`{value}` is not one of sfw, nsfw, animated and favorite"
                ));
            }
        },
        "tagcount" => count(None)?,
        "gentags" => count(Some(Category::General))?,
        "chartags" => count(Some(Category::Character))?,
        "copytags" => count(Some(Category::Series))?,
        "arttags" => count(Some(Category::Artist))?,
        "metatags" => count(Some(Category::Meta))?,
        "width" => Filter::Width(ranges(value, whole)?),
        "height" => Filter::Height(ranges(value, whole)?),
        "mpixels" => Filter::Pixels(ranges(value, mpixels)?),
        "ratio" => Filter::Ratio(ranges(value, ratio)?),
        "filesize" => Filter::Filesize(ranges(value, filesize)?),
        "filetype" => Filter::Kind(words(
            value,
            |word| match word {
                "jpg" | "jpeg" => Some(Kind::Jpeg),
                "png" => Some(Kind::Png),
                "webp" => Some(Kind::Webp),
                "gif" => Some(Kind::Gif),
                "mp4" => Some(Kind::Mp4),
                "webm" => Some(Kind::Webm),
                _ => None,
            },
            "jpg, png, webp, gif, mp4 and webm",
        )?),
        "duration" => Filter::Duration(ranges(value, duration)?),
        "date" => Filter::Date(ranges(value, |text| date(text, zone))?),
        "added" => Filter::Added(ranges(value, |text| date(text, zone))?),
        "age" => Filter::Age(ranges(value, age)?),
        "stars" => Filter::Stars(ranges(value, whole)?),
        // Found anywhere in the folder's path.
        "folder" => Filter::Folder(Pattern(format!("*{}*", pattern(value)?))),
        // Found anywhere in the name, unless `*` says where.
        "name" => {
            let text = pattern(value)?;
            Filter::Name(Pattern(if text.contains('*') {
                text
            } else {
                format!("*{text}*")
            }))
        }
        "tagger" => match value {
            "any" => Filter::Looked(true),
            "none" => Filter::Looked(false),
            _ => return Err(format!("`{value}` is not any or none")),
        },
        "tagged" => Filter::Tagged(ranges(value, age)?),
        "unsure" => Filter::Unsure(ranges(value, whole)?),
        _ => return Err(format!("there is no filter called `{key}`")),
    })
}
