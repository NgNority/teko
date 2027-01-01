//! The way to the speakers: CoreAudio or WASAPI through `cpal` on a Mac and on
//! Windows, and the PulseAudio protocol elsewhere, which PipeWire speaks too.
//! Neither needs anything more installed to build.

use crate::thumbnail::Result;

/// Stereo sound going to the speakers until this is dropped.
pub struct Output {
    /// How many pairs of samples a second it takes.
    pub rate: u32,
    _stream: system::Stream,
}

/// Opens the default output. `fill` is asked on a thread of its own for the
/// next samples, left and right in turn, and fills all it is given.
pub fn open(fill: impl FnMut(&mut [f32]) + Send + 'static) -> Result<Output> {
    let (stream, rate) = system::open(fill)?;
    Ok(Output {
        rate,
        _stream: stream,
    })
}

#[cfg(any(target_os = "macos", windows))]
mod system {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{Device, FromSample, SampleFormat, SizedSample, StreamConfig};

    use crate::thumbnail::Result;

    pub type Stream = cpal::Stream;

    pub fn open(fill: impl FnMut(&mut [f32]) + Send + 'static) -> Result<(Stream, u32)> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("there is no way to play sound")?;
        let default = device.default_output_config()?;
        let config = default.config();
        let stream = match default.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, config, fill)?,
            SampleFormat::I16 => build::<i16>(&device, config, fill)?,
            SampleFormat::I32 => build::<i32>(&device, config, fill)?,
            SampleFormat::U16 => build::<u16>(&device, config, fill)?,
            other => return Err(format!("the speakers take {other} samples").into()),
        };
        stream.play()?;
        Ok((stream, config.sample_rate))
    }

    fn build<T: SizedSample + FromSample<f32>>(
        device: &Device,
        config: StreamConfig,
        mut fill: impl FnMut(&mut [f32]) + Send + 'static,
    ) -> Result<Stream> {
        let channels = usize::from(config.channels).max(1);
        let mut pairs = Vec::new();
        Ok(device.build_output_stream(
            config,
            move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                pairs.resize(out.len() / channels * 2, 0.0);
                fill(&mut pairs);
                for (frame, pair) in out.chunks_mut(channels).zip(pairs.as_chunks::<2>().0) {
                    // One speaker takes both sides, and any past two are left
                    // silent.
                    if let [only] = frame {
                        *only = T::from_sample((pair[0] + pair[1]) / 2.0);
                        continue;
                    }
                    for (number, sample) in frame.iter_mut().enumerate() {
                        *sample = T::from_sample(pair.get(number).copied().unwrap_or(0.0));
                    }
                }
            },
            |error| eprintln!("the sound: {error}"),
            None,
        )?)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use pulseaudio::{AsPlaybackSource, Client, PlaybackStream, protocol};

    use crate::thumbnail::Result;

    const RATE: u32 = 48_000;

    pub struct Stream {
        // The stream goes before the connection it is on.
        _stream: PlaybackStream,
        _client: Client,
    }

    pub fn open(mut fill: impl FnMut(&mut [f32]) + Send + 'static) -> Result<(Stream, u32)> {
        let client = Client::from_env(c"booru-manager")?;
        let params = protocol::PlaybackStreamParams {
            sample_spec: protocol::SampleSpec {
                format: protocol::SampleFormat::Float32Le,
                channels: 2,
                sample_rate: RATE,
            },
            channel_map: protocol::ChannelMap::stereo(),
            sink_name: Some(protocol::DEFAULT_SINK.to_owned()),
            buffer_attr: protocol::stream::BufferAttr {
                // A tenth of a second, or the server keeps seconds of it.
                target_length: RATE / 10 * 8,
                ..Default::default()
            },
            flags: protocol::stream::StreamFlags {
                adjust_latency: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut samples = Vec::new();
        let source = move |bytes: &mut [u8]| {
            samples.resize(bytes.len() / 8 * 2, 0.0);
            fill(&mut samples);
            for (to, sample) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(&samples) {
                *to = sample.to_le_bytes();
            }
            // Nothing written would end the stream.
            match samples.len() * 4 {
                0 => {
                    bytes.fill(0);
                    bytes.len()
                }
                written => written,
            }
        };
        let stream = futures::executor::block_on(
            client.create_playback_stream(params, source.as_playback_source()),
        )?;
        Ok((
            Stream {
                _stream: stream,
                _client: client,
            },
            RATE,
        ))
    }
}
