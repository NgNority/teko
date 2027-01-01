//! Search: text in, an ordered list of pictures out.
//!
//! The syntax is Danbooru's: `long_hair -hat (cat_ears or dog_ears) *_hair
//! rating:q,e width:>=1920 order:filesize`. `docs/technical.md` lists all of it.
//!
//! [`Index::build`] reads the library into memory, and [`Index::search`] answers
//! from there without touching the database. After an edit, tell the index what
//! changed, so that it need not be built again:
//!
//! - [`Index::refresh`]: pictures whose tags, rating, stars, favourite or files
//!   changed, and new ones.
//! - [`Index::refresh_tags`]: tags renamed, deleted or moved to another
//!   category, and changed aliases or implications. After merging tags, refresh
//!   the pictures that were retagged as well.
//! - [`Index::refresh_files`]: folders added again, moved or removed.
//!
//! Only pictures with a file that is there are ever found. A picture with
//! several identical files is found once, whichever of them a filter matches.

mod bits;
mod filter;
mod index;
mod query;
mod sort;
#[cfg(test)]
pub(crate) mod speed;
#[cfg(test)]
mod tests;

pub use filter::{KEYS, values};
pub use index::{Counted, Index, Vocabulary, Word, most_common};
pub use query::{Problem, order_terms, with_term, with_terms};
pub use sort::{By, ORDERS, Order};

use jiff::tz::TimeZone;
use std::time::{SystemTime, UNIX_EPOCH};

/// Reads a search in which no word is a tag, to check the terms in it.
#[cfg(test)]
pub fn parse_for_test(text: &str, zone: &TimeZone, problems: &mut Vec<Problem>) {
    query::parse(text, &|_| false, zone, problems);
}

/// What a search depends on besides the library and its text.
pub struct Context {
    /// Seconds since 1970. `age:` counts back from here.
    pub now: i64,
    /// Where the days in `date:` and `added:` begin and end.
    pub zone: TimeZone,
    /// Shuffles `order:random`. The same seed gives the same order, so that
    /// searching again after an edit does not reshuffle what is on screen.
    pub seed: u64,
}

impl Context {
    /// The present moment in the system's time zone.
    pub fn now(seed: u64) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs() as i64);
        Self {
            now,
            zone: TimeZone::system(),
            seed,
        }
    }
}
