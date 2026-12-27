//! The line of live numbers at the bottom of the window.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::memory::{self, megabytes};
use crate::stats::{Summary, Timing};

/// How many frames the averages and worst times are taken over.
const FRAMES: usize = 120;
/// The app only draws when something happens, so a longer gap than this between
/// two frames means it was idle and not slow.
const IDLE: f32 = 250.0;
/// How often the numbers change, so that they can be read.
const REFRESH: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct Readout {
    recent: VecDeque<(Timing, bool)>,
    text: String,
    written: Option<Instant>,
}

impl Readout {
    /// `waited` says that the app slept until the next GIF frame was due, so
    /// that the length of the frame says nothing about speed.
    pub fn record(&mut self, timing: Timing, waited: bool) {
        if self.recent.len() == FRAMES {
            self.recent.pop_front();
        }
        self.recent.push_back((timing, waited));
    }

    /// `textures` is the bytes of texture memory the app has allocated, and
    /// `moving` the number of GIFs that are moving.
    pub fn text(&mut self, now: Instant, textures: u64, moving: usize) -> &str {
        if self
            .written
            .is_none_or(|written| now.duration_since(written) >= REFRESH)
        {
            self.written = Some(now);
            self.text = self.compose(textures, moving);
        }
        &self.text
    }

    fn compose(&self, textures: u64, moving: usize) -> String {
        let busy = self
            .recent
            .iter()
            .filter(|(timing, waited)| !waited && timing.interval <= IDLE);
        let frames = match (
            Summary::of(busy.map(|(timing, _)| timing.interval)),
            // Work is meaningful however long the app sat idle afterwards.
            Summary::of(self.recent.iter().map(|(timing, _)| timing.work)),
        ) {
            (Some(interval), Some(work)) => format!(
                "{:.0} fps    frame {:.1} ms, worst {:.1}    work {:.1} ms, worst {:.1}",
                1000.0 / interval.mean,
                interval.mean,
                interval.worst,
                work.mean,
                work.worst,
            ),
            (None, Some(work)) => {
                format!("– fps    work {:.1} ms, worst {:.1}", work.mean, work.worst)
            }
            _ => "– fps".to_owned(),
        };
        let memory = memory::process()
            .map_or_else(|| "unknown".to_owned(), |memory| megabytes(memory.current));
        let moving = match moving {
            0 => String::new(),
            count => format!("    GIFs moving {count}"),
        };
        format!(
            "{frames}    memory {memory}    textures {}{moving}",
            megabytes(textures)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(interval: f32, work: f32) -> Timing {
        Timing { interval, work }
    }

    #[test]
    fn time_spent_idle_does_not_count_against_the_frame_rate() {
        let mut readout = Readout::default();
        readout.record(timing(10.0, 1.0), false);
        readout.record(timing(30_000.0, 3.0), false);
        // Asleep until a GIF frame was due.
        readout.record(timing(100.0, 1.5), true);
        readout.record(timing(10.0, 2.0), false);
        let text = readout.text(Instant::now(), 2_500_000, 3);
        assert!(
            text.starts_with("100 fps    frame 10.0 ms, worst 10.0    work 1.9 ms, worst 3.0"),
            "{text}"
        );
        assert!(text.ends_with("textures 2.5 MB    GIFs moving 3"), "{text}");
    }

    #[test]
    fn only_the_latest_frames_are_kept() {
        let mut readout = Readout::default();
        readout.record(timing(100.0, 50.0), false);
        for _ in 0..FRAMES {
            readout.record(timing(20.0, 1.0), false);
        }
        let text = readout.text(Instant::now(), 0, 0);
        assert!(text.starts_with("50 fps"), "{text}");
        assert!(text.contains("work 1.0 ms, worst 1.0"), "{text}");
    }
}
