//! Automatic tagging. A tagger is a neural network that looks at a picture and
//! gives each tag it knows a score.
//!
//! [`Model::open`] reads a tagger's folder. [`Model::prepare`] turns a picture
//! file into what that tagger takes, on whichever thread asks. [`Runner::tag`]
//! gives the scores, from a process of its own: the app started again with
//! [`ARGUMENT`]. A crash in a graphics driver then cannot take the app down,
//! and the tagger's memory is given back when the process stops.
//!
//! Nothing here has a window or a database.

mod engine;
mod graphics;
mod model;
mod prepare;
mod runner;
mod serve;
#[cfg(all(test, onnxruntime))]
mod tests;
mod wire;

pub use graphics::{graphics_card, graphics_card_if_known, graphics_if_known};
pub use model::{Model, NOT_SCORES, SETTINGS, Scores, fields, settings_lines};
pub use prepare::Prepared;
pub use runner::{Device, Runner};
pub use serve::{ARGUMENT, serve};
