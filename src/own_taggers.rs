//! Taggers of the user's own: an ONNX file they already have, with what lies
//! beside it. The files are used where they are.
//!
//! [`recognise`] works out how to use a model, [`trial`] shows what it says of
//! a picture, [`OwnStore`] keeps those that have been added, and [`Adding`] is
//! the window that goes through it all. Only ONNX files are taken, which cannot
//! run programs of their own choosing.

mod onnx;
mod recognise;
mod store;
mod trial;
mod window;

#[cfg(test)]
mod made_up;

#[cfg(all(test, onnxruntime))]
pub use recognise::{Ask, recognise};
pub use store::{ID, Own, OwnStore};
pub use trial::in_a_process;
#[cfg(all(test, onnxruntime))]
pub use trial::{Run, try_tagger};
pub use window::Adding;
