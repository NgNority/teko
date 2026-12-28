//! The orders results can come in.

/// What may follow `order:`, apart from `_asc` and `_desc`.
pub const ORDERS: [&str; 14] = [
    "added",
    "date",
    "name",
    "filesize",
    "width",
    "height",
    "mpixels",
    "landscape",
    "portrait",
    "tagcount",
    "duration",
    "stars",
    "tagged",
    "random",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Added,
    Date,
    Name,
    Filesize,
    Width,
    Height,
    Pixels,
    /// Width over height: the widest or the tallest first.
    Shape,
    Tagcount,
    Duration,
    Stars,
    /// When a tagger last looked.
    Tagged,
    Random,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub by: By,
    /// Largest, newest or last first.
    pub descending: bool,
}

/// Newest added first, as on Danbooru.
impl Default for Order {
    fn default() -> Self {
        Self {
            by: By::Added,
            descending: true,
        }
    }
}

impl Order {
    /// Reads what follows `order:`. Names go from A, and everything else from
    /// the largest or newest, unless `_asc` or `_desc` says otherwise.
    pub fn parse(value: &str) -> Result<Self, String> {
        let shape = |descending| {
            Ok(Self {
                by: By::Shape,
                descending,
            })
        };
        match value {
            "landscape" => return shape(true),
            "portrait" => return shape(false),
            _ => {}
        }
        let (name, direction) = match value.rsplit_once('_') {
            Some((name, "asc")) => (name, Some(false)),
            Some((name, "desc")) => (name, Some(true)),
            _ => (value, None),
        };
        let by = match name {
            "added" => By::Added,
            "date" => By::Date,
            "name" => By::Name,
            "filesize" => By::Filesize,
            "width" => By::Width,
            "height" => By::Height,
            "mpixels" => By::Pixels,
            "tagcount" => By::Tagcount,
            "duration" => By::Duration,
            "stars" => By::Stars,
            "tagged" => By::Tagged,
            "random" if direction.is_none() => By::Random,
            _ => return Err(format!("there is no order called `{value}`")),
        };
        Ok(Self {
            by,
            descending: direction.unwrap_or(by != By::Name),
        })
    }
}
