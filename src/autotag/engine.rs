//! Runs a model with ONNX Runtime, inside the tagger's process.

use super::{Device, Model};

/// Why a model could not be loaded.
#[derive(Debug)]
pub enum Unloaded {
    /// The tagger's folder cannot be used, on any device.
    Broken(String),
    /// It may work on another device.
    Device(String),
}

#[cfg(onnxruntime)]
pub use runtime::Engine;

#[cfg(onnxruntime)]
mod runtime {
    use std::thread;

    use ort::session::Session;
    use ort::session::builder::{AutoDevicePolicy, SessionBuilder};
    use ort::value::{TensorElementType, TensorRef, ValueType};

    use super::{Device, Model, Unloaded};
    use crate::autotag::graphics_card;

    /// A loaded model.
    pub struct Engine {
        session: Session,
        input: String,
        /// Which of the model's outputs has the scores.
        output: usize,
        /// Whether the picture goes in row by row with its colours together,
        /// and not a colour at a time.
        channels_last: bool,
    }

    /// On Windows the graphics card is reached through DirectML, which wants
    /// the card that is the fastest and no memory pattern.
    #[cfg(windows)]
    fn on_graphics(builder: SessionBuilder) -> Result<SessionBuilder, String> {
        use ort::ep::directml::PerformancePreference;

        let card = ort::ep::DirectML::default()
            .with_performance_preference(PerformancePreference::HighPerformance);
        builder
            .with_memory_pattern(false)
            .map_err(|error| error.to_string())?
            .with_execution_providers([card.build().error_on_failure()])
            .map_err(|error| error.to_string())
    }

    #[cfg(not(windows))]
    fn on_graphics(builder: SessionBuilder) -> Result<SessionBuilder, String> {
        builder
            .with_execution_providers([ort::ep::WebGPU::default().build().error_on_failure()])
            .map_err(|error| error.to_string())
    }

    /// Where to run.
    fn on(builder: SessionBuilder, device: Device) -> Result<SessionBuilder, String> {
        match device {
            // Both ways of reaching it would settle for a driver that draws
            // on the processor.
            Device::Graphics if !graphics_card() => Err("there is no graphics card".to_owned()),
            Device::Graphics => on_graphics(builder),
            // Unless told otherwise, `ort` lets ONNX Runtime choose by itself,
            // and on a Mac it then chooses CoreML. Some cores are left for the
            // app.
            Device::Processor => {
                let cores = thread::available_parallelism().map_or(1, |cores| cores.get());
                builder
                    .with_auto_device(AutoDevicePolicy::PreferCPU)
                    .map_err(|error| error.to_string())?
                    .with_intra_threads(cores.saturating_sub(2).max(1))
                    .map_err(|error| error.to_string())
            }
        }
    }

    fn session(model: &Model, device: Device) -> Result<Session, String> {
        let environment = ort::init()
            .with_telemetry(false)
            .build()
            .map_err(|error| error.to_string())?;
        let builder = Session::builder(&environment).map_err(|error| error.to_string())?;
        on(builder, device)?
            .commit_from_file(&model.file)
            .map_err(|error| error.to_string())
    }

    impl Engine {
        pub fn load(model: &Model, device: Device) -> Result<Self, Unloaded> {
            let session = session(model, device).map_err(Unloaded::Device)?;
            let broken = |why: String| Unloaded::Broken(format!("{}: {why}", model.file.display()));

            let inputs = session.inputs();
            let [input] = inputs else {
                return Err(broken(format!(
                    "a tagger takes one picture, not {} inputs",
                    inputs.len()
                )));
            };
            let shape: &[i64] = match input.dtype() {
                ValueType::Tensor {
                    ty: TensorElementType::Float32,
                    shape,
                    ..
                } => shape,
                other => return Err(broken(format!("the model takes {other}, not a picture"))),
            };
            let &[_, a, b, c] = shape else {
                return Err(broken(format!("the model takes {shape:?}, not a picture")));
            };
            let channels_last = c == 3 && a != 3;
            let (colours, height, width) = if channels_last { (c, a, b) } else { (a, b, c) };
            // A side of -1 may be any length.
            let side = i64::from(model.input.side);
            if colours != 3 || ![-1, side].contains(&height) || ![-1, side].contains(&width) {
                return Err(broken(format!(
                    "the model takes {shape:?}, not a picture of {side} by {side}"
                )));
            }
            let name = input.name().to_owned();

            // Some models give the numbers both with and without their
            // sigmoid, so what the settings say picks between them.
            let names = if model.sigmoid {
                ["logits", "output", "prediction"]
            } else {
                ["prediction", "output", "logits"]
            };
            let output = names
                .iter()
                .find_map(|&name| session.outputs().iter().position(|out| out.name() == name))
                .unwrap_or(0);
            let tags = model.labels.len();
            if let Some(ValueType::Tensor { shape, .. }) =
                session.outputs().get(output).map(|out| out.dtype())
                && let Some(&scores) = shape.last()
                && scores >= 0
                && scores as usize != tags
            {
                return Err(broken(model.wrong_length(scores as usize)));
            }

            Ok(Self {
                session,
                input: name,
                output,
                channels_last,
            })
        }

        pub fn channels_last(&self) -> bool {
            self.channels_last
        }

        /// The model's output for one picture of `side` by `side`, given as
        /// [`Self::channels_last`] says.
        pub fn run(&mut self, side: u32, values: &[f32]) -> Result<Vec<f32>, String> {
            let side = side as usize;
            let shape = if self.channels_last {
                [1, side, side, 3]
            } else {
                [1, 3, side, side]
            };
            let tensor =
                TensorRef::from_array_view((shape, values)).map_err(|error| error.to_string())?;
            let outputs = self
                .session
                .run(ort::inputs![self.input.as_str() => tensor])
                .map_err(|error| error.to_string())?;
            let (_, scores) = outputs[self.output]
                .try_extract_tensor::<f32>()
                .map_err(|error| error.to_string())?;
            Ok(scores.to_vec())
        }
    }
}

/// Where there is no ONNX Runtime to run a model with.
#[cfg(not(onnxruntime))]
pub struct Engine;

#[cfg(not(onnxruntime))]
impl Engine {
    pub fn load(_model: &Model, _device: Device) -> Result<Self, Unloaded> {
        Err(Unloaded::Broken(
            "automatic tagging is not available on this kind of computer".to_owned(),
        ))
    }

    pub fn channels_last(&self) -> bool {
        false
    }

    pub fn run(&mut self, _side: u32, _values: &[f32]) -> Result<Vec<f32>, String> {
        Err("there is nothing to run the model with".to_owned())
    }
}
