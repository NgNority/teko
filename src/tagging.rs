//! Tagging by hand: the details panel, its keys, and undo.
//!
//! What can be done to a set of pictures, and taken back, is in [`change`]. It
//! is done on a thread of its own ([`worker`]), so that the window never waits
//! for the library. [`panel`] is what the user sees.

mod change;
mod panel;
#[cfg(test)]
mod tests;
mod typed;
mod worker;

pub use panel::{Panel, Targets};
pub use typed::{PREFIXES, split_category};
