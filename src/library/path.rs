//! Paths as the database keeps them: as text when they are text, and otherwise
//! as the bytes the system gave, so that no file is left out for its name.

use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

use rusqlite::types::{Assign, FromSql, FromSqlResult, ToSql, ValueRef};

/// Where a file is inside an added folder, with `/` between the parts on every
/// system.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RelativePath(OsString);

impl RelativePath {
    /// `None` unless `path` is a plain relative path: no root, `.` or `..`. On
    /// Windows, a name that is not valid Unicode is refused too.
    pub fn new(path: &Path) -> Option<Self> {
        let mut joined = OsString::new();
        for part in path.components() {
            let Component::Normal(name) = part else {
                return None;
            };
            if cfg!(windows) && name.to_str().is_none() {
                return None;
            }
            if !joined.is_empty() {
                joined.push("/");
            }
            joined.push(name);
        }
        (!joined.is_empty()).then_some(Self(joined))
    }

    /// The path with `/` separators.
    pub fn as_os_str(&self) -> &OsStr {
        &self.0
    }

    /// Where the file is when its folder is at `folder`.
    pub fn under(&self, folder: &Path) -> PathBuf {
        let mut full = folder.to_owned();
        full.extend(Path::new(&self.0));
        full
    }
}

impl ToSql for RelativePath {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        to_value(&self.0).to_sql(to)
    }
}

impl FromSql for RelativePath {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        from_value(value).map(Self)
    }
}

pub(super) fn to_value(path: &OsStr) -> ValueRef<'_> {
    match path.to_str() {
        Some(text) => ValueRef::Text(text.as_bytes()),
        None => ValueRef::Blob(path.as_encoded_bytes()),
    }
}

pub(super) fn from_value(value: ValueRef<'_>) -> FromSqlResult<OsString> {
    match value {
        ValueRef::Blob(bytes) => Ok(from_bytes(bytes)),
        text => Ok(text.as_str()?.into()),
    }
}

#[cfg(unix)]
fn from_bytes(bytes: &[u8]) -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(bytes.to_vec())
}

/// Bytes are only stored by systems whose names need not be text. Elsewhere the
/// name is shown as near as it can be.
#[cfg(not(unix))]
fn from_bytes(bytes: &[u8]) -> OsString {
    String::from_utf8_lossy(bytes).into_owned().into()
}

/// A folder's location, made absolute.
pub(super) fn location(folder: &Path) -> std::io::Result<OsString> {
    // Collecting the parts drops a separator at the end, so that a folder is
    // the same however it was typed.
    let absolute: PathBuf = std::path::absolute(folder)?.components().collect();
    Ok(absolute.into_os_string())
}
