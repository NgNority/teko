//! Reads videos with FFmpeg, which runs as a program of its own: `ffprobe`
//! says what a file is, and `ffmpeg` decodes it into plain pixels and samples
//! that are read from a pipe. A damaged file can then never take the app down.
//!
//! The packages carry a small FFmpeg beside the app (`assets/ffmpeg`).
//! Built from source, the app finds the one installed on the computer.

use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use image::RgbaImage;
use serde_json::Value;

use crate::thumbnail::Result;

pub mod session;
mod sound;

#[cfg(test)]
pub mod tests;

/// The names videos end with.
pub const EXTENSIONS: [&str; 2] = ["mp4", "webm"];
/// The formats FFmpeg may take a file for. Others, such as lists of other
/// files, are refused whatever the file is named.
const FORMATS: &str = "mov,matroska";
/// The most frames a second that are decoded.
const FASTEST: f64 = 60.0;
/// Says where `ffmpeg` and `ffprobe` are, ahead of everywhere else.
const FOLDER_VARIABLE: &str = "BOORU_MANAGER_FFMPEG";
const NOT_FOUND: &str = "FFmpeg, which reads videos, was not found";

pub fn is_video(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// Where the two programs are.
pub struct Tools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
}

/// Looked for once. An app opened from the Finder or a desktop menu has a
/// short `PATH`, so the usual places are looked in too.
pub fn tools() -> Result<&'static Tools> {
    static TOOLS: OnceLock<Option<Tools>> = OnceLock::new();
    let found = TOOLS.get_or_init(|| {
        let beside = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.to_owned()));
        let path = std::env::var_os("PATH").unwrap_or_default();
        let usual = cfg!(unix).then(|| ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"]);
        let folders = std::env::var_os(FOLDER_VARIABLE)
            .map(PathBuf::from)
            .into_iter()
            .chain(beside)
            .chain(std::env::split_paths(&path))
            .chain(usual.into_iter().flatten().map(PathBuf::from));
        find(folders)
    });
    Ok(found.as_ref().ok_or(NOT_FOUND)?)
}

/// The first of `folders` that holds both programs.
fn find(folders: impl Iterator<Item = PathBuf>) -> Option<Tools> {
    let suffix = std::env::consts::EXE_SUFFIX;
    folders
        // An empty part of `PATH` would mean wherever the app was started.
        .filter(|folder| folder.is_absolute())
        .map(|folder| Tools {
            ffmpeg: folder.join(format!("ffmpeg{suffix}")),
            ffprobe: folder.join(format!("ffprobe{suffix}")),
        })
        .find(|tools| tools.ffmpeg.is_file() && tools.ffprobe.is_file())
}

/// A command for one of the programs, which reads nothing but files.
fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.args(["-v", "error"]).stdin(Stdio::null());
    // Without it, Windows shows a console window for each.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    command
}

/// What goes before the name of the input, which is given last.
fn input(command: &mut Command, path: &Path) {
    command.args(["-protocol_whitelist", "file,pipe"]);
    command.args(["-format_whitelist", FORMATS]);
    // Said to be a file, so that no name is taken to mean anything else.
    let mut name = OsString::from("file:");
    name.push(path);
    command.arg("-i").arg(name);
}

/// What is known about a video without decoding it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    /// Width and height as it is shown.
    pub width: u32,
    pub height: u32,
    /// `None` if the file does not say and it cannot be worked out.
    pub duration: Option<Duration>,
    /// Frames a second, no more than [`FASTEST`].
    pub fps: f64,
    pub sound: bool,
    /// The file does not say how its colours are stored.
    unsaid_colours: bool,
}

pub fn probe(path: &Path) -> Result<Info> {
    let mut command = command(&tools()?.ffprobe);
    command.args(["-of", "json", "-show_entries"]);
    command.arg(
        "stream=codec_type,width,height,avg_frame_rate,r_frame_rate,duration,\
         sample_aspect_ratio,color_space:stream_disposition=attached_pic:\
         stream_side_data=rotation:format=duration",
    );
    input(&mut command, path);
    let output = command.output()?;
    if !output.status.success() {
        return Err("it cannot be read as a video".into());
    }
    let mut info = described(&serde_json::from_slice(&output.stdout)?)?;
    // Recordings made in a browser do not say how long they are.
    if info.duration.is_none() {
        info.duration =
            last_packet(path)?.map(|last| last + Duration::from_secs_f64(1.0 / info.fps));
    }
    Ok(info)
}

/// Reads what `ffprobe` printed.
fn described(output: &Value) -> Result<Info> {
    let streams = output["streams"].as_array().ok_or("no streams")?;
    let kind = |stream: &Value, kind: &str| stream["codec_type"] == kind;
    // The picture on the cover of a film is not the film.
    let video = streams
        .iter()
        .find(|stream| kind(stream, "video") && stream["disposition"]["attached_pic"] != 1)
        .ok_or("the file has no picture")?;
    let side = |name: &str| {
        video[name]
            .as_u64()
            .and_then(|side| u32::try_from(side).ok())
            .filter(|&side| side > 0 && side <= 16_384)
    };
    let (Some(mut width), Some(mut height)) = (side("width"), side("height")) else {
        return Err("the video has no size".into());
    };
    // Pixels that are not square stretch the picture.
    if let Some((wide, high)) = ratio(&video["sample_aspect_ratio"], ':') {
        width = (f64::from(width) * wide / high)
            .round()
            .clamp(1.0, 16_384.0) as u32;
    }
    let turned = video["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|data| data["rotation"].as_f64())
        .any(|degrees| (degrees.abs() % 180.0 - 90.0).abs() < 1.0);
    if turned {
        (width, height) = (height, width);
    }
    let fps = ["avg_frame_rate", "r_frame_rate"]
        .iter()
        .find_map(|name| ratio(&video[*name], '/'))
        .map_or(30.0, |(frames, seconds)| {
            (frames / seconds).clamp(1.0, FASTEST)
        });
    let seconds = |value: &Value| {
        let seconds: f64 = value.as_str()?.parse().ok()?;
        (seconds > 0.0 && seconds < 1e7).then(|| Duration::from_secs_f64(seconds))
    };
    let duration = seconds(&output["format"]["duration"]).or_else(|| seconds(&video["duration"]));
    Ok(Info {
        width,
        height,
        duration,
        fps,
        sound: streams.iter().any(|stream| kind(stream, "audio")),
        unsaid_colours: video["color_space"]
            .as_str()
            .is_none_or(|space| space == "unknown"),
    })
}

/// Two numbers with `between` them, neither of them 0.
fn ratio(value: &Value, between: char) -> Option<(f64, f64)> {
    let (first, second) = value.as_str()?.split_once(between)?;
    let (first, second): (f64, f64) = (first.parse().ok()?, second.parse().ok()?);
    (first > 0.0 && second > 0.0).then_some((first, second))
}

/// When the last frame of the file starts, found by reading through it.
fn last_packet(path: &Path) -> Result<Option<Duration>> {
    let mut command = command(&tools()?.ffprobe);
    command.args(["-select_streams", "V:0", "-of", "csv=p=0"]);
    command.args(["-show_entries", "packet=pts_time"]);
    input(&mut command, path);
    let output = command.output()?;
    let last = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim_end_matches(',').parse::<f64>().ok())
        .filter(|&seconds| (0.0..1e7).contains(&seconds))
        .fold(None, |last: Option<f64>, at| {
            Some(last.map_or(at, |last| last.max(at)))
        });
    Ok(last.map(Duration::from_secs_f64))
}

/// `width` and `height` made no longer than `longest` on either side.
pub fn within([width, height]: [u32; 2], longest: u32) -> [u32; 2] {
    let long = width.max(height);
    if long <= longest {
        return [width, height];
    }
    let side = |side: u32| {
        let side = (u64::from(side) * u64::from(longest) + u64::from(long) / 2) / u64::from(long);
        (side as u32).max(1)
    };
    [side(width), side(height)]
}

/// What to decode of a video.
#[derive(Clone, Copy, Debug)]
pub struct Wanted {
    pub from: Duration,
    /// All that follows if `None`.
    pub length: Option<Duration>,
    /// Width and height of the frames.
    pub size: [u32; 2],
    /// How many frames to give for each second, whatever the file has.
    pub fps: f64,
    /// How many threads decode. 0 lets FFmpeg choose.
    pub threads: u8,
}

/// A program whose output is being read. It is stopped when this is dropped.
struct Running {
    child: Child,
    out: ChildStdout,
}

impl Running {
    fn start(mut command: Command) -> io::Result<Self> {
        command.stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = command.spawn()?;
        let out = child.stdout.take().expect("asked for a pipe");
        Ok(Self { child, out })
    }

    /// Fills `buffer`, or as much of it as there still is. Returns how much.
    fn fill(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buffer.len() {
            match self.out.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(filled)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // It may have finished already.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The frames of a video, one after the other.
pub struct Frames {
    running: Running,
    size: [u32; 2],
}

impl Frames {
    pub fn start(path: &Path, info: &Info, wanted: Wanted) -> Result<Self> {
        let mut command = command(&tools()?.ffmpeg);
        command.arg("-nostdin");
        if wanted.threads > 0 {
            command.args(["-threads", &wanted.threads.to_string()]);
        }
        if !wanted.from.is_zero() {
            command.args(["-ss", &seconds(wanted.from)]);
        }
        input(&mut command, path);
        command.args(["-map", "0:V:0", "-an", "-sn"]);
        let [width, height] = wanted.size;
        // A video that does not say is taken as browsers take it: large ones
        // by the rules for HD.
        let colours = if info.unsaid_colours && info.height >= 720 {
            ":in_color_matrix=bt709"
        } else {
            ""
        };
        command.arg("-vf").arg(format!(
            "fps={}:start_time=0,scale={width}:{height}{colours},setsar=1",
            wanted.fps
        ));
        if let Some(length) = wanted.length {
            command.args(["-t", &seconds(length)]);
        }
        command.args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);
        Ok(Self {
            running: Running::start(command)?,
            size: wanted.size,
        })
    }

    /// The next frame, or `None` after the last one.
    pub fn next_frame(&mut self) -> io::Result<Option<RgbaImage>> {
        let [width, height] = self.size;
        let mut pixels = vec![0; width as usize * height as usize * 4];
        if self.running.fill(&mut pixels)? < pixels.len() {
            return Ok(None);
        }
        Ok(RgbaImage::from_raw(width, height, pixels))
    }
}

/// The sound of a video, as stereo samples, left and right in turn.
pub struct Samples {
    running: Running,
    bytes: Vec<u8>,
}

impl Samples {
    pub fn start(path: &Path, from: Duration, rate: u32) -> Result<Self> {
        let mut command = command(&tools()?.ffmpeg);
        command.arg("-nostdin");
        if !from.is_zero() {
            command.args(["-ss", &seconds(from)]);
        }
        input(&mut command, path);
        command.args(["-map", "0:a:0", "-vn", "-sn", "-ac", "2"]);
        command.args(["-ar", &rate.to_string()]);
        command.args(["-c:a", "pcm_f32le", "-f", "f32le", "pipe:1"]);
        Ok(Self {
            running: Running::start(command)?,
            bytes: Vec::new(),
        })
    }

    /// Fills `samples`, or as much of it as there still is. Returns how many.
    pub fn fill(&mut self, samples: &mut [f32]) -> io::Result<usize> {
        self.bytes.resize(samples.len() * 4, 0);
        let read = self.running.fill(&mut self.bytes)? / 4;
        let all = self.bytes.as_chunks::<4>().0;
        for (sample, bytes) in samples.iter_mut().zip(all).take(read) {
            *sample = f32::from_le_bytes(*bytes);
        }
        Ok(read)
    }
}

fn seconds(duration: Duration) -> String {
    format!("{:.6}", duration.as_secs_f64())
}

/// One frame of the file, no larger than `longest` on either side.
pub fn frame_at(path: &Path, info: &Info, at: Duration, longest: u32) -> Result<RgbaImage> {
    let wanted = Wanted {
        from: at,
        length: None,
        size: within([info.width, info.height], longest),
        fps: info.fps,
        threads: 2,
    };
    let mut frames = Frames::start(path, info, wanted)?;
    if let Some(frame) = frames.next_frame()? {
        return Ok(frame);
    }
    // Some files cannot be started part of the way through.
    if !at.is_zero() {
        return frame_at(path, info, Duration::ZERO, longest);
    }
    Err("the video could not be decoded".into())
}

/// The frame that stands for the file: a second in, or a tenth of the way
/// through a short one, as many videos fade in from black.
pub fn poster(path: &Path, longest: u32) -> Result<RgbaImage> {
    let info = probe(path)?;
    let at = info.duration.map_or(Duration::ZERO, |length| {
        (length / 10).min(Duration::from_secs(1))
    });
    frame_at(path, &info, at, longest)
}
