//! Tagging by hand: the details panel, its keys, and undo.
//!
//! What can be done to a set of pictures, and taken back, is in [`change`]. It
//! is done on a thread of its own ([`worker`]), so that the window never waits
//! for the library. [`panel`] is what the user sees, with [`manager`], the
//! window for changing the tags themselves ([`rules`]).

mod change;
mod deleted_list;
mod manager;
mod merged;
mod merged_list;
mod panel;
mod rules;
#[cfg(test)]
pub mod tests;
mod typed;
mod worker;

pub use change::{Change, Summary, pictures_in, rating_name};
pub use panel::{ForSearch, Panel, RATINGS, Targets, rose};
pub use typed::{PREFIXES, split_category};
