//! Frame timing: a clock that measures each frame, and summaries of many.

use std::time::Instant;

/// How long one frame took, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// From the start of the frame to the start of the next one. With vsync
    /// this is rarely shorter than the screen's refresh period.
    pub interval: f32,
    /// CPU time spent building and drawing the frame, without the wait for
    /// vsync. It does not include time the GPU spends on its own.
    pub work: f32,
}

/// Times frames. A frame is only measured once the next one starts, so each
/// [`Timing`] describes the frame before the one that is being built.
#[derive(Default)]
pub struct Clock {
    last: Option<(u64, Instant)>,
}

impl Clock {
    /// Call while building frame number `frame`. `work` is how many seconds of
    /// CPU time the previous frame took. A frame that is built in more than one
    /// pass is only counted once.
    pub fn tick(&mut self, frame: u64, now: Instant, work: Option<f32>) -> Option<Timing> {
        if self.last.is_some_and(|(last, _)| last == frame) {
            return None;
        }
        let (_, started) = self.last.replace((frame, now))?;
        Some(Timing {
            interval: now.duration_since(started).as_secs_f32() * 1000.0,
            work: work? * 1000.0,
        })
    }
}

/// The average and the slow end of a set of times.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    pub mean: f32,
    pub p95: f32,
    pub p99: f32,
    pub worst: f32,
}

impl Summary {
    /// `None` if there are no samples.
    pub fn of(samples: impl IntoIterator<Item = f32>) -> Option<Self> {
        let mut sorted: Vec<f32> = samples.into_iter().collect();
        sorted.sort_by(f32::total_cmp);
        let worst = *sorted.last()?;
        // Nearest rank: the smallest sample that at least this share of all
        // samples do not exceed.
        let percentile = |percent: usize| sorted[(sorted.len() * percent).div_ceil(100) - 1];
        Some(Self {
            mean: sorted.iter().sum::<f32>() / sorted.len() as f32,
            p95: percentile(95),
            p99: percentile(99),
            worst,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn percentiles_are_nearest_rank() {
        // 1 to 100 in a shuffled order.
        let summary = Summary::of((0..100).map(|i| ((i * 37) % 100 + 1) as f32)).unwrap();
        assert_eq!(
            summary,
            Summary {
                mean: 50.5,
                p95: 95.0,
                p99: 99.0,
                worst: 100.0
            }
        );
        let one = Summary::of([7.0]).unwrap();
        assert_eq!((one.p95, one.p99), (7.0, 7.0));
        assert_eq!(Summary::of([]), None);
    }

    #[test]
    fn a_frame_is_measured_when_the_next_one_starts() {
        let mut clock = Clock::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(clock.tick(0, at(0), None), None);
        let timing = clock.tick(1, at(16), Some(0.002)).unwrap();
        assert_eq!((timing.interval, timing.work), (16.0, 2.0));
        // A second pass of the same frame.
        assert_eq!(clock.tick(1, at(17), Some(0.002)), None);
        assert_eq!(clock.tick(2, at(36), Some(0.001)).unwrap().interval, 20.0);
    }
}
