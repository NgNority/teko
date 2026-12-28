//! The tagger's process: loads one model, and runs the pictures it is sent.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{self, ExitCode};
use std::sync::mpsc;
use std::thread;

use super::engine::{Engine, Unloaded};
use super::model::Input;
use super::wire::{self, Reply};
use super::{Device, Model, Prepared};

/// The first argument of the app when it is started as a tagger's process.
pub const ARGUMENT: &str = "--tagger-process";

/// Runs the tagger's process, whose arguments after [`ARGUMENT`] are the
/// tagger's folder and the device.
pub fn serve(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let folder = args.next().map(PathBuf::from);
    let device = args.next().and_then(|word| Device::from_word(&word));
    let (Some(folder), Some(device)) = (folder, device) else {
        eprintln!("{ARGUMENT} needs a tagger's folder and a device");
        return ExitCode::from(2);
    };
    let loaded = Model::open(&folder)
        .map_err(Unloaded::Broken)
        .and_then(|model| Ok((Engine::load(&model, device)?, model)));
    match converse(loaded, io::stdin(), &mut io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Says how loading went, then answers pictures until `input` ends.
fn converse(
    loaded: Result<(Engine, Model), Unloaded>,
    input: impl Read + Send + 'static,
    output: &mut impl Write,
) -> io::Result<()> {
    let (mut engine, model) = match loaded {
        Ok(loaded) => loaded,
        Err(Unloaded::Broken(why)) => return wire::write_reply(output, &Reply::Broken(why)),
        Err(Unloaded::Device(why)) => return wire::write_reply(output, &Reply::NoDevice(why)),
    };
    wire::write_reply(output, &Reply::Ready)?;

    // Read on a thread of its own, so that the end of the input is noticed
    // while a picture is being run: the app has then closed or died, and there
    // is nobody to answer.
    let (sender, pictures) = mpsc::sync_channel(0);
    thread::spawn(move || {
        let mut input = io::BufReader::new(input);
        while let Ok(picture) = wire::read_picture(&mut input) {
            if sender.send(picture).is_err() {
                break;
            }
        }
        process::exit(0);
    });
    for picture in pictures {
        let reply = match run(&mut engine, &model, &picture) {
            Ok(scores) => Reply::Scores(scores),
            Err(why) => Reply::Failed(why),
        };
        wire::write_reply(output, &reply)?;
    }
    Ok(())
}

/// The highest score of each tag in any frame.
fn run(engine: &mut Engine, model: &Model, picture: &Prepared) -> Result<Vec<f32>, String> {
    if picture.side != model.input.side || picture.frames().len() == 0 {
        return Err("the picture was prepared for another tagger".to_owned());
    }
    let mut values = Vec::new();
    let mut best: Vec<f32> = Vec::new();
    for frame in picture.frames() {
        fill(&model.input, engine.channels_last(), frame, &mut values);
        let scores = engine.run(picture.side, &values)?;
        if scores.len() != model.labels.len() {
            return Err(model.wrong_length(scores.len()));
        }
        best.resize(scores.len(), f32::MIN);
        for (best, score) in best.iter_mut().zip(scores) {
            let score = if model.sigmoid {
                1.0 / (1.0 + (-score).exp())
            } else {
                score
            };
            // Keeps a score that is not a number, to be reported.
            if score > *best || score.is_nan() {
                *best = score;
            }
        }
    }
    Ok(best)
}

/// Writes the model's numbers for one frame of red, green and blue.
fn fill(input: &Input, channels_last: bool, frame: &[u8], values: &mut Vec<f32>) {
    let pixels = frame.as_chunks::<3>().0;
    // Which colour of the frame goes in each of the model's three places.
    let order = if input.bgr { [2, 1, 0] } else { [0, 1, 2] };
    let value = |byte: u8, c: usize| (f32::from(byte) / 255.0 - input.mean[c]) / input.std[c];
    values.clear();
    if channels_last {
        for pixel in pixels {
            values.extend(order.map(|c| value(pixel[c], c)));
        }
    } else {
        for c in order {
            values.extend(pixels.iter().map(|pixel| value(pixel[c], c)));
        }
    }
}

#[cfg(test)]
mod tests {
    use fast_image_resize::FilterType;

    use super::*;

    #[test]
    fn the_numbers_go_in_as_the_model_takes_them() {
        let mut input = Input {
            side: 1,
            bgr: false,
            mean: [0.0, 0.5, 0.0],
            std: [1.0, 0.5, 0.25],
            filter: FilterType::Bilinear,
            pad: None,
        };
        // Two pixels: red and green, then blue.
        let frame = [255, 255, 0, 0, 0, 255];
        let mut values = Vec::new();
        fill(&input, false, &frame, &mut values);
        assert_eq!(values, [1.0, 0.0, 1.0, -1.0, 0.0, 4.0]);
        fill(&input, true, &frame, &mut values);
        assert_eq!(values, [1.0, 1.0, 0.0, 0.0, -1.0, 4.0]);
        input.bgr = true;
        fill(&input, false, &frame, &mut values);
        assert_eq!(values, [0.0, 4.0, 1.0, -1.0, 1.0, 0.0]);
    }
}
