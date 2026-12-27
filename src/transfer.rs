//! Moving a library to another computer, on any of the three systems.
//!
//! An export is either one SQLite file, a copy of the library, or a folder
//! holding that file and a copy of every picture. In the second kind the file
//! keeps its folders relative to itself, as `pictures/<name>`, which is how the
//! two are told apart.
//!
//! An import merges the export into the library. Files are first matched by
//! their place inside their folder, on trust, and the thread that looks after
//! the folders then reads them all. One that was moved or renamed is known by
//! its contents.

mod export;
mod import;
mod names;
#[cfg(test)]
mod speed;
#[cfg(test)]
mod tests;
mod window;

pub use window::Transfer;

/// Where the folders of an export with pictures are, relative to its file.
const PICTURES: &str = "pictures";
