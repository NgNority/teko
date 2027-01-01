//! What the library holds.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};

use super::RelativePath;

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub i64);

        impl ToSql for $name {
            fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
                self.0.to_sql(to)
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                value.as_i64().map(Self)
            }
        }
    )*};
}

ids!(
    /// A picture in this library. Another library numbers it differently: the
    /// hash is what two libraries share.
    PictureId,
    TagId,
    FolderId,
    /// A tagger that has looked at pictures in this library.
    TaggerId
);

/// What a picture is known by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContentHash(pub [u8; 32]);

impl ContentHash {
    pub fn of(contents: &[u8]) -> Self {
        Self(*blake3::hash(contents).as_bytes())
    }

    /// Reads the file a piece at a time.
    pub fn of_file(file: &Path) -> io::Result<Self> {
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(File::open(file)?)?;
        Ok(Self(*hasher.finalize().as_bytes()))
    }
}

impl ToSql for ContentHash {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        self.0.to_sql(to)
    }
}

impl FromSql for ContentHash {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        <[u8; 32]>::column_result(value).map(Self)
    }
}

/// An enum kept in the database as a short word.
macro_rules! words {
    ($(#[$doc:meta])* $name:ident { $($(#[$each:meta])* $variant:ident = $word:literal),* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $($(#[$each])* $variant),*
        }

        impl $name {
            /// How it is written in the database.
            pub fn word(self) -> &'static str {
                match self {
                    $(Self::$variant => $word),*
                }
            }
        }

        impl ToSql for $name {
            fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
                self.word().to_sql(to)
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                match value.as_str()? {
                    $($word => Ok(Self::$variant),)*
                    other => Err(unknown(stringify!($name), other)),
                }
            }
        }
    };
}

fn unknown(kind: &str, word: &str) -> FromSqlError {
    FromSqlError::Other(format!("unknown {kind} {word:?}").into())
}

words!(
    /// What sort of thing a tag names.
    Category {
        General = "general",
        Character = "character",
        Series = "series",
        Artist = "artist",
        Meta = "meta"
    }
);

words!(
    Rating {
        General = "g",
        Sensitive = "s",
        Questionable = "q",
        Explicit = "e"
    }
);

words!(
    /// The type of a file.
    Kind {
        Jpeg = "jpg",
        Png = "png",
        Webp = "webp",
        Gif = "gif",
        Mp4 = "mp4",
        Webm = "webm"
    }
);

/// Who put a tag or a rating on a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The user. Nothing else overrides it.
    Hand,
    /// A file that came with the picture, or another library.
    Import,
    /// An automatic tagger, by name.
    Tagger(String),
}

impl Source {
    /// A source only replaces what one of its own rank or lower has said.
    pub fn rank(&self) -> u8 {
        match self {
            Self::Hand => 2,
            Self::Import => 1,
            Self::Tagger(_) => 0,
        }
    }
}

impl ToSql for Source {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        match self {
            Self::Hand => "hand".to_sql(to),
            Self::Import => "import".to_sql(to),
            Self::Tagger(name) => format!("tagger:{name}").to_sql(to),
        }
    }
}

impl FromSql for Source {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "hand" => Ok(Self::Hand),
            "import" => Ok(Self::Import),
            other => match other.strip_prefix("tagger:") {
                Some(name) => Ok(Self::Tagger(name.to_owned())),
                None => Err(unknown("source", other)),
            },
        }
    }
}

/// A search kept under a name.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedSearch {
    pub name: String,
    /// As typed in the search bar.
    pub search: String,
}

/// The form a tag's name is kept in: lowercase, with `_` for each run of spaces.
/// `None` if it cannot be a tag, because search could not tell it from its own
/// syntax.
pub fn tag_name(typed: &str) -> Option<String> {
    let name = typed
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("_")
        .to_lowercase();
    let usable = !name.is_empty()
        && !name.starts_with(['-', '~'])
        && !name.contains(|c: char| c == '*' || c == ',' || c.is_control())
        && name != "or";
    usable.then_some(name)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub id: FolderId,
    /// Where it is on this computer.
    pub path: PathBuf,
}

/// A picture to add. What is here comes from the file's contents, so it is the
/// same for every copy of them.
#[derive(Clone, Debug, PartialEq)]
pub struct NewPicture {
    pub hash: ContentHash,
    /// In bytes.
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub kind: Kind,
    /// How long one loop of an animation lasts. `None` for a still.
    pub duration: Option<Duration>,
    /// When it first joined a library, in seconds since 1970. `None` is now.
    pub added: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub id: PictureId,
    pub hash: ContentHash,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub kind: Kind,
    pub duration: Option<Duration>,
    /// Seconds since 1970.
    pub added: i64,
    pub rating: Option<Rating>,
    /// Who set the rating, or took it off.
    pub rating_by: Option<Source>,
    /// From 0, for none, to 5.
    pub stars: u8,
    pub favorite: bool,
}

/// One file in an added folder.
#[derive(Clone, Debug, PartialEq)]
pub struct FileRecord {
    pub folder: FolderId,
    pub path: RelativePath,
    pub picture: PictureId,
    /// In bytes. With `modified`, tells whether the file needs reading again.
    pub size: u64,
    /// The file's date, in nanoseconds since 1970.
    pub modified: i64,
    /// Not found when last looked for.
    pub missing: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub id: TagId,
    pub name: String,
    pub category: Category,
}

/// What is recorded about one tag on one picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Tagging {
    pub source: Source,
    /// From 0 to 1.
    pub confidence: f32,
    /// Taken off by hand. The picture does not have the tag.
    pub removed: bool,
    /// Given by a tagger that was only just sure enough.
    pub unsure: bool,
}

/// A tag a picture has.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureTag {
    pub tag: Tag,
    pub source: Source,
    pub confidence: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alias {
    pub name: String,
    pub tag: TagId,
}

/// A picture with `tag` also counts as having `implies`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Implication {
    pub tag: TagId,
    pub implies: TagId,
}
