//! A repeatable scroll test: the grid moves by itself in a fixed pattern while
//! every frame is timed, and a summary is written at the end.
//!
//! The pattern follows the clock and not the frame count, so a fast and a slow
//! machine show the same files at the same moments.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::grid::Extent;
use crate::loader::Progress;
use crate::memory::megabytes;
use crate::preview::is_gif;
use crate::stats::{Summary, Timing};

/// Seconds spent on the first screen before anything is recorded, while the
/// window opens and the first files load.
const WARM_UP: f32 = 2.0;
/// How many screens a second are scrolled past in the browse phase.
const BROWSE_SPEED: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Move {
    /// Hold still on the screen with the most GIFs.
    Gifs,
    /// Scroll down from the top at a reading pace.
    Browse,
    /// Sweep from the top to the bottom of the folder and back.
    Fling,
}

/// The pattern, with the length of each part in seconds.
const PHASES: [(&str, Move, f32); 4] = [
    ("gifs", Move::Gifs, 8.0),
    ("browse", Move::Browse, 10.0),
    ("fling", Move::Fling, 8.0),
    // Again, to see what is left loaded after the whole folder has gone past.
    ("gifs again", Move::Gifs, 4.0),
];

/// What to do with the frame that is being built.
#[derive(Debug, PartialEq)]
pub enum Step {
    ScrollTo(f32),
    Done,
}

struct Run {
    started: Instant,
    /// Scroll offset of the screen with the most GIFs.
    gifs_at: f32,
    /// Part of the pattern that the frame before this one belonged to, or
    /// `None` if that frame was not to be recorded.
    last_phase: Option<usize>,
    samples: [Vec<Timing>; PHASES.len()],
    /// Cells drawn in each phase, and how many of them had their picture.
    cells: [Cells; PHASES.len()],
    peak_textures: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Cells {
    pictured: u64,
    drawn: u64,
}

impl Cells {
    /// The share of cells that had their picture, in percent.
    fn share(self) -> Option<f64> {
        (self.drawn > 0).then_some(100.0 * self.pictured as f64 / self.drawn as f64)
    }
}

/// What a summary says about the run, besides the timings.
pub struct Setup {
    pub folder: PathBuf,
    pub files: usize,
    pub gifs: usize,
    pub window: [f32; 2],
    pub scale: f32,
    pub cell: f32,
    pub graphics: String,
    pub peak_memory: Option<u64>,
    pub thumbnails: Progress,
    pub previews: Progress,
    pub preview_fps: u8,
}

pub struct Bench {
    /// Where the summary goes.
    pub output: PathBuf,
    run: Option<Run>,
}

impl Bench {
    pub fn new(output: PathBuf) -> Self {
        Self { output, run: None }
    }

    /// Call once or more for every frame once the grid has been drawn.
    /// `timing` is that of the previous frame, and `textures` is the bytes of
    /// texture memory in use.
    pub fn step(
        &mut self,
        now: Instant,
        timing: Option<Timing>,
        textures: u64,
        files: &[PathBuf],
        extent: Extent,
    ) -> Step {
        let run = self.run.get_or_insert_with(|| Run {
            started: now,
            gifs_at: extent.offset_of_row(row_with_most_gifs(files, extent)),
            last_phase: None,
            samples: Default::default(),
            cells: Default::default(),
            peak_textures: 0,
        });
        run.peak_textures = run.peak_textures.max(textures);
        if let Some(timing) = timing
            && let Some(phase) = run.last_phase
        {
            run.samples[phase].push(timing);
        }

        let mut time = now.duration_since(run.started).as_secs_f32() - WARM_UP;
        if time < 0.0 {
            return Step::ScrollTo(run.gifs_at);
        }
        for (phase, &(_, movement, length)) in PHASES.iter().enumerate() {
            if time < length {
                // A second pass of a frame must not move it to another phase.
                if timing.is_some() {
                    run.last_phase = Some(phase);
                }
                return Step::ScrollTo(offset(movement, time, length, run.gifs_at, extent));
            }
            time -= length;
        }
        Step::Done
    }

    /// Call once a frame after the grid is drawn, with how many of the cells
    /// on screen had their picture.
    pub fn cells(&mut self, pictured: usize, drawn: usize) {
        if let Some(run) = &mut self.run
            && let Some(phase) = run.last_phase
        {
            run.cells[phase].pictured += pictured as u64;
            run.cells[phase].drawn += drawn as u64;
        }
    }

    /// The text of the summary file.
    pub fn summary(&self, setup: &Setup) -> String {
        let empty = Default::default();
        let (samples, cells, textures) = match &self.run {
            Some(run) => (&run.samples, run.cells, run.peak_textures),
            None => (&empty, Default::default(), 0),
        };
        let mut text = String::new();
        // Writing to a string cannot fail.
        let _ = write_summary(&mut text, setup, samples, cells, textures);
        text
    }
}

fn write_summary(
    text: &mut String,
    setup: &Setup,
    samples: &[Vec<Timing>; PHASES.len()],
    cells: [Cells; PHASES.len()],
    textures: u64,
) -> std::fmt::Result {
    let build = if cfg!(debug_assertions) {
        "debug (too slow to judge speed by)"
    } else {
        "release"
    };
    writeln!(text, "booru-manager benchmark")?;
    writeln!(text, "folder:    {}", Path::new(&setup.folder).display())?;
    writeln!(
        text,
        "files:     {}, of which {} GIFs",
        setup.files, setup.gifs
    )?;
    let [width, height] = setup.window;
    writeln!(
        text,
        "window:    {width:.0} x {height:.0} points at scale {}, cells of {:.0} points",
        setup.scale, setup.cell
    )?;
    writeln!(
        text,
        "system:    {} {}, {build} build",
        std::env::consts::OS,
        std::env::consts::ARCH
    )?;
    writeln!(text, "graphics:  {}", setup.graphics)?;

    writeln!(text)?;
    writeln!(
        text,
        "Times are in milliseconds. \"Frame\" is the time from one frame to the next,"
    )?;
    writeln!(
        text,
        "which vsync holds at the screen's refresh period or more. \"Work\" is the CPU"
    )?;
    writeln!(
        text,
        "time spent on a frame, without that wait. GPU time is not measured."
    )?;
    writeln!(
        text,
        "\"Shown\" is the share of cells on screen that had their picture."
    )?;
    writeln!(text)?;
    writeln!(
        text,
        "{:28}{:^29}  {:^29}",
        "", "------------ frame ----------", "------------ work -----------"
    )?;
    write!(text, "{:12}{:>8}{:>8}", "phase", "frames", "fps")?;
    for _ in 0..2 {
        write!(text, "  {:>7}{:>7}{:>7}{:>8}", "avg", "p95", "p99", "worst")?;
    }
    writeln!(text, "{:>8}", "shown")?;

    let all: Vec<Timing> = samples.iter().flatten().copied().collect();
    let rows = PHASES
        .iter()
        .zip(samples)
        .zip(cells)
        .map(|((&(name, ..), samples), cells)| (name, samples.as_slice(), cells))
        .chain([("all", all.as_slice(), total(cells))]);
    for (name, samples, cells) in rows {
        write!(text, "{name:12}{:>8}", samples.len())?;
        let frame = Summary::of(samples.iter().map(|timing| timing.interval));
        let work = Summary::of(samples.iter().map(|timing| timing.work));
        let (Some(frame), Some(work)) = (frame, work) else {
            writeln!(text, "  no frames were drawn")?;
            continue;
        };
        write!(text, "{:>8.1}", 1000.0 / frame.mean)?;
        for times in [frame, work] {
            write!(
                text,
                "  {:>7.2}{:>7.2}{:>7.2}{:>8.2}",
                times.mean, times.p95, times.p99, times.worst
            )?;
        }
        match cells.share() {
            Some(share) => writeln!(text, "{share:>7.1}%")?,
            None => writeln!(text)?,
        }
    }

    writeln!(text)?;
    let memory = setup
        .peak_memory
        .map_or_else(|| "unknown".to_owned(), megabytes);
    writeln!(text, "peak memory:          {memory}")?;
    writeln!(text, "peak texture memory:  {}", megabytes(textures))?;

    let thumbnails = setup.thumbnails;
    writeln!(
        text,
        "thumbnails:           {} of {} ready: {} made, {} from the cache, {} failed",
        thumbnails.ready(),
        thumbnails.total,
        thumbnails.made,
        thumbnails.reused,
        thumbnails.failed
    )?;
    match thumbnails.finished_after {
        Some(time) => writeln!(text, "all thumbnails after: {:.1} s", time.as_secs_f32())?,
        None => writeln!(text, "all thumbnails after: not finished")?,
    }
    let previews = setup.previews;
    if previews.total == 0 {
        return Ok(());
    }
    writeln!(
        text,
        "GIF previews:         {} of {} ready: {} made, {} from the cache, {} failed, at up to {} fps",
        previews.ready(),
        previews.total,
        previews.made,
        previews.reused,
        previews.failed,
        setup.preview_fps
    )?;
    match previews.finished_after {
        Some(time) => writeln!(text, "all previews after:   {:.1} s", time.as_secs_f32()),
        None => writeln!(text, "all previews after:   not finished"),
    }
}

fn total(cells: [Cells; PHASES.len()]) -> Cells {
    cells.iter().fold(Cells::default(), |sum, cells| Cells {
        pictured: sum.pictured + cells.pictured,
        drawn: sum.drawn + cells.drawn,
    })
}

/// Where the grid is `time` seconds into a phase that lasts `length` seconds.
fn offset(movement: Move, time: f32, length: f32, gifs_at: f32, extent: Extent) -> f32 {
    let end = extent.max_offset();
    match movement {
        Move::Gifs => gifs_at,
        Move::Browse => (time * BROWSE_SPEED * extent.view_height).min(end),
        Move::Fling => {
            // 0 to 1 over the first half, and back again over the second.
            let there_and_back = 1.0 - (2.0 * time / length - 1.0).abs();
            end * there_and_back.clamp(0.0, 1.0)
        }
    }
}

/// The first row of the screenful that holds the most GIFs, or the top row if
/// there are none.
fn row_with_most_gifs(files: &[PathBuf], extent: Extent) -> usize {
    let per_row: Vec<usize> = files
        .chunks(extent.columns)
        .map(|row| row.iter().filter(|path| is_gif(path)).count())
        .collect();
    // Only rows that show whole.
    let screen = ((extent.view_height / extent.pitch) as usize).clamp(1, per_row.len().max(1));

    let mut best = (0, 0);
    for (row, window) in per_row.windows(screen).enumerate() {
        let gifs = window.iter().sum();
        if gifs > best.1 {
            best = (row, gifs);
        }
    }
    best.0
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const EXTENT: Extent = Extent {
        columns: 4,
        rows: 100,
        pitch: 100.0,
        view_height: 400.0,
    };

    fn files(count: usize, gifs: std::ops::Range<usize>) -> Vec<PathBuf> {
        (0..count)
            .map(|i| {
                let extension = if gifs.contains(&i) { "GIF" } else { "png" };
                PathBuf::from(format!("{i}.{extension}"))
            })
            .collect()
    }

    #[test]
    fn the_pause_is_on_the_screen_with_the_most_gifs() {
        assert_eq!(row_with_most_gifs(&files(400, 0..0), EXTENT), 0);
        assert_eq!(row_with_most_gifs(&files(400, 0..40), EXTENT), 0);
        // Sixteen GIFs fill rows 50 to 53, and nothing else does better.
        assert_eq!(row_with_most_gifs(&files(400, 200..216), EXTENT), 50);
        // Fewer files than a screen.
        assert_eq!(row_with_most_gifs(&files(3, 2..3), EXTENT), 0);
        assert_eq!(row_with_most_gifs(&[], EXTENT), 0);
    }

    #[test]
    fn the_pattern_is_fixed_by_the_clock() {
        let files = files(400, 200..216);
        let start = Instant::now();
        let mut bench = Bench::new(PathBuf::new());
        let mut at = |seconds| {
            let now = start + Duration::from_secs_f32(seconds);
            bench.step(now, None, 0, &files, EXTENT)
        };
        // 100 rows of 100 points, seen through 400 points, less the last gap.
        let end = EXTENT.max_offset();
        assert_eq!(at(0.0), Step::ScrollTo(5000.0));
        assert_eq!(at(9.0), Step::ScrollTo(5000.0));
        assert_eq!(at(10.0), Step::ScrollTo(0.0));
        assert_eq!(at(15.0), Step::ScrollTo(2000.0));
        assert_eq!(at(20.0), Step::ScrollTo(0.0));
        assert_eq!(at(24.0), Step::ScrollTo(end));
        assert_eq!(at(27.0), Step::ScrollTo(end / 4.0));
        assert_eq!(at(28.0), Step::ScrollTo(5000.0));
        assert_eq!(at(32.0), Step::Done);
    }

    #[test]
    fn frames_are_counted_in_the_phase_they_were_drawn_in() {
        let start = Instant::now();
        let mut bench = Bench::new(PathBuf::new());
        let files = files(400, 0..8);
        // One frame a second. The timing passed with each is that of the one
        // before.
        for second in 0..=32 {
            let timing = Timing {
                interval: 1000.0,
                work: second as f32,
            };
            let now = start + Duration::from_secs(second);
            let step = bench.step(now, Some(timing), second, &files, EXTENT);
            bench.cells(3, 4);
            assert_eq!(step == Step::Done, second == 32);
        }
        let run = bench.run.as_ref().unwrap();
        let counts = run.samples.each_ref().map(Vec::len);
        assert_eq!(counts, [8, 10, 8, 4]);
        // The frame drawn at 2 s, the first after the warm-up, is timed at 3 s.
        assert_eq!(run.samples[0][0].work, 3.0);
        assert_eq!(run.peak_textures, 32);

        let summary = bench.summary(&Setup {
            folder: PathBuf::from("library"),
            files: 400,
            gifs: 8,
            window: [1280.0, 800.0],
            scale: 2.0,
            cell: 128.0,
            graphics: "a graphics card".to_owned(),
            peak_memory: Some(123_400_000),
            thumbnails: Progress {
                total: 400,
                made: 300,
                reused: 99,
                failed: 1,
                finished_after: Some(Duration::from_millis(2_500)),
            },
            previews: Progress {
                total: 8,
                made: 7,
                reused: 0,
                failed: 0,
                finished_after: None,
            },
            preview_fps: 20,
        });
        for line in [
            "files:     400, of which 8 GIFs",
            "all               30     1.0",
            "peak memory:          123.4 MB",
            "400 of 400 ready: 300 made, 99 from the cache, 1 failed",
            "all thumbnails after: 2.5 s",
            "7 of 8 ready: 7 made, 0 from the cache, 0 failed, at up to 20 fps",
            "all previews after:   not finished",
            "75.0%",
        ] {
            assert!(summary.contains(line), "no {line:?} in\n{summary}");
        }
    }
}
