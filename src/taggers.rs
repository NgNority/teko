//! The taggers the app offers, and getting them onto this computer.
//!
//! A tagger is a folder holding its model, its list of tags and `tagger.txt`,
//! which says how to use them. Each downloaded one has a folder of its own in
//! `taggers`, beside the library.
//!
//! A download builds up in `<id>.partial` and is renamed to `<id>` only once
//! every file has arrived and matches its checksum, so a folder under a
//! tagger's own name is always complete.
//!
//! This is the only part of the app that uses the internet, and only when asked
//! to download. It sends plain requests for the files and nothing else.

mod download;
mod list;
mod space;
mod store;
#[cfg(test)]
mod tests;

pub use download::{Download, Failure, State};
pub use list::{BUILT_IN, File, Kind, Tagger};
pub use store::{Downloaded, Store};

/// A size as the settings give it, to a tenth of a gigabyte: "1 GB", "0.7 GB".
/// Anything there is counts as at least "0.1 GB".
pub fn gigabytes(bytes: u64) -> String {
    let mut tenths = (bytes + 50_000_000) / 100_000_000;
    if bytes > 0 {
        tenths = tenths.max(1);
    }
    match tenths % 10 {
        0 => format!("{} GB", tenths / 10),
        rest => format!("{}.{rest} GB", tenths / 10),
    }
}
