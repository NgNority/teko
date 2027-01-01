//! One video playing in the viewer, with its sound, round and round or once.
//!
//! A thread decodes a few frames ahead of what is on screen, and another does
//! the same for the sound and hands it to the speakers. The UI thread only
//! takes the frame that is due. A [`Run`] is the two of them from one place in
//! the video, and going somewhere else is starting another.

use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

use super::{Frames, Info, Wanted, sound};
use crate::thumbnail::Result;

/// The longest side of the frames. Larger videos are shrunk, as every frame
/// is copied several times on its way to the screen.
pub const LARGEST_SIDE: u32 = 2560;
/// How many decoded frames wait to be shown.
const AHEAD: usize = 6;
/// A frame due this soon is shown now, rather than woken for.
const EARLY: Duration = Duration::from_millis(4);
/// When the next frame is this overdue, the decoding has not kept up, and the
/// video waits for it.
const STARVED: Duration = Duration::from_millis(250);
/// After this long without being drawn, as a hidden window is not, the video
/// goes on from where the sound is.
const UNSEEN: Duration = Duration::from_millis(500);
/// How long the picture waits for the sound to be ready.
const SOUND_WAIT: Duration = Duration::from_millis(700);
/// A place asked for while the last is still on its way waits this long.
const SEEK_WAIT: Duration = Duration::from_millis(300);

/// Decoded sound waiting to be played.
#[derive(Default)]
struct Ring {
    /// Left and right in turn.
    samples: VecDeque<f32>,
    /// How many were asked for and not there, and so are skipped when they
    /// come, to stay in step with the picture.
    owed: usize,
    /// There is something to hear, or never will be.
    ready: bool,
}

#[derive(Default)]
struct Queue {
    /// Each with when it is due, counted from the start of the video and on
    /// through every time round.
    frames: VecDeque<(Duration, ColorImage)>,
    /// The UI found it empty, and is to be woken.
    waiting: bool,
    /// No more will come.
    over: bool,
    failed: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    room: Condvar,
    sound: Mutex<Ring>,
    heard: Condvar,
    stop: AtomicBool,
    /// The clock runs, so the sound is played.
    playing: AtomicBool,
    muted: Arc<AtomicBool>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Neither lock is held while anything that could panic is done.
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Where a run starts, and whether and how the video goes round.
#[derive(Clone, Copy)]
struct Course {
    /// How far into the video.
    from: Duration,
    /// The times round before this one, together.
    before: Duration,
    /// How long once through is. The video plays once if it is not known.
    length: Option<Duration>,
    looping: bool,
}

impl Course {
    fn at(time: Duration, length: Option<Duration>, looping: bool) -> Self {
        let from = match length {
            Some(length) if looping && !length.is_zero() => {
                Duration::from_nanos((time.as_nanos() % length.as_nanos()) as u64)
            }
            _ => time,
        };
        Self {
            from,
            before: time - from,
            length,
            looping,
        }
    }

    /// Moves to the start of the next time round. False if there is none.
    fn again(&mut self) -> bool {
        let Some(length) = self.length.filter(|_| self.looping) else {
            return false;
        };
        self.before += length;
        self.from = Duration::ZERO;
        !length.is_zero()
    }

    /// What is left of this time round.
    fn left(&self) -> Option<Duration> {
        Some(self.length?.saturating_sub(self.from))
    }
}

/// The threads of one run. Dropping it stops them.
struct Run {
    shared: Arc<Shared>,
    started: Instant,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Taken so that neither thread is between looking and waiting.
        drop(lock(&self.shared.queue));
        drop(lock(&self.shared.sound));
        self.shared.room.notify_all();
        self.shared.heard.notify_all();
    }
}

impl Run {
    fn start(
        path: &Path,
        info: Info,
        time: Duration,
        looping: bool,
        muted: Arc<AtomicBool>,
        ctx: &egui::Context,
    ) -> Self {
        let shared = Arc::new(Shared {
            muted,
            ..Shared::default()
        });
        if !info.sound {
            lock(&shared.sound).ready = true;
        }
        let course = Course::at(time, info.duration, looping);
        let spawn = |name: &str, work: Box<dyn FnOnce() + Send>| {
            thread::Builder::new()
                .name(name.to_owned())
                .spawn(work)
                .expect("the system can start a thread");
        };
        let (theirs, file, wake) = (Arc::clone(&shared), path.to_owned(), ctx.clone());
        spawn(
            "video",
            Box::new(move || {
                let failed = panic::catch_unwind(AssertUnwindSafe(|| {
                    decode(&theirs, &file, &info, course, &wake)
                }));
                let mut queue = lock(&theirs.queue);
                queue.over = true;
                queue.failed |= !matches!(failed, Ok(Ok(())));
                drop(queue);
                wake.request_repaint();
            }),
        );
        if info.sound {
            let (theirs, file) = (Arc::clone(&shared), path.to_owned());
            spawn(
                "video sound",
                Box::new(move || {
                    // Without sound the picture still plays.
                    if let Err(error) = listen(&theirs, &file, course) {
                        eprintln!("no sound for {}: {error:?}", file.display());
                    }
                    lock(&theirs.sound).ready = true;
                }),
            );
        }
        Self {
            shared,
            started: Instant::now(),
        }
    }
}

/// Fills the queue with frames until the run is dropped.
fn decode(
    shared: &Shared,
    path: &Path,
    info: &Info,
    mut course: Course,
    ctx: &egui::Context,
) -> Result<()> {
    let size = super::within([info.width, info.height], LARGEST_SIDE);
    loop {
        let wanted = Wanted {
            from: course.from,
            length: course.left(),
            size,
            fps: info.fps,
            threads: 0,
        };
        let mut frames = Frames::start(path, info, wanted)?;
        let mut count = 0u32;
        while let Some(picture) = frames.next_frame()? {
            let picture = ColorImage::from_rgba_premultiplied(
                [picture.width() as usize, picture.height() as usize],
                picture.as_raw(),
            );
            let at = course.before + course.from + seconds_of(count, info.fps);
            count += 1;
            let mut queue = lock(&shared.queue);
            while queue.frames.len() >= AHEAD && !shared.stop.load(Ordering::SeqCst) {
                queue = shared
                    .room
                    .wait(queue)
                    .unwrap_or_else(|poison| poison.into_inner());
            }
            if shared.stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            queue.frames.push_back((at, picture));
            if std::mem::take(&mut queue.waiting) {
                ctx.request_repaint();
            }
        }
        // From the very start there must be something.
        if count == 0 && course.from.is_zero() {
            return Err("the video has no frames".into());
        }
        // A single picture is not decoded over and over.
        let still = count == 1 && course.from.is_zero();
        if still || !course.again() || shared.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
    }
}

fn seconds_of(count: u32, rate: f64) -> Duration {
    Duration::from_secs_f64(f64::from(count) / rate)
}

/// Plays the sound until the run is dropped.
fn listen(shared: &Arc<Shared>, path: &Path, mut course: Course) -> Result<()> {
    let theirs = Arc::clone(shared);
    let output = sound::open(move |out| give(&theirs, out))?;
    // How much is decoded ahead: half a second of both sides.
    let most = output.rate as usize;
    loop {
        // Exactly as long as the picture, so that the two stay in step however
        // many times they go round.
        let wanted = course
            .left()
            .map(|left| (left.as_secs_f64() * f64::from(output.rate)).round() as usize * 2);
        let mut sent = 0;
        let mut samples = super::Samples::start(path, course.from, output.rate)?;
        let mut piece = vec![0.0; 2048];
        while wanted.is_none_or(|wanted| sent < wanted) {
            let mut read = samples.fill(&mut piece)?;
            if let Some(wanted) = wanted {
                read = read.min(wanted - sent);
            }
            if read == 0 {
                break;
            }
            if !send(shared, &piece[..read], most) {
                return Ok(());
            }
            sent += read;
        }
        if sent == 0 && course.from.is_zero() {
            break;
        }
        // Sound that ends before the picture is quiet for the rest of it.
        let quiet = vec![0.0; 2048];
        while let Some(missing) = wanted.and_then(|wanted| wanted.checked_sub(sent))
            && missing > 0
        {
            let part = missing.min(quiet.len());
            if !send(shared, &quiet[..part], most) {
                return Ok(());
            }
            sent += part;
        }
        if !course.again() {
            break;
        }
    }
    // The output lasts as long as there is something of it to hear.
    let mut ring = lock(&shared.sound);
    ring.ready = true;
    while !shared.stop.load(Ordering::SeqCst) {
        ring = shared
            .heard
            .wait(ring)
            .unwrap_or_else(|poison| poison.into_inner());
    }
    Ok(())
}

/// Adds `piece` once there is room. False if the run is over.
fn send(shared: &Shared, piece: &[f32], most: usize) -> bool {
    let mut ring = lock(&shared.sound);
    while ring.samples.len() >= most && !shared.stop.load(Ordering::SeqCst) {
        ring = shared
            .heard
            .wait(ring)
            .unwrap_or_else(|poison| poison.into_inner());
    }
    if shared.stop.load(Ordering::SeqCst) {
        return false;
    }
    ring.samples.extend(piece);
    ring.ready = true;
    true
}

/// What the speakers ask for next.
fn give(shared: &Shared, out: &mut [f32]) {
    out.fill(0.0);
    if !shared.playing.load(Ordering::SeqCst) || shared.stop.load(Ordering::SeqCst) {
        return;
    }
    let muted = shared.muted.load(Ordering::Relaxed);
    let mut ring = lock(&shared.sound);
    let late = ring.owed.min(ring.samples.len());
    ring.samples.drain(..late);
    ring.owed -= late;
    let there = out.len().min(ring.samples.len());
    for (to, sample) in out.iter_mut().zip(ring.samples.drain(..there)) {
        if !muted {
            *to = sample.clamp(-1.0, 1.0);
        }
    }
    ring.owed += out.len() - there;
    drop(ring);
    shared.heard.notify_all();
}

/// How far the video has got, counted on through every time round.
#[derive(Default)]
struct Clock {
    at: Duration,
    /// `None` while it stands still.
    since: Option<Instant>,
}

impl Clock {
    fn time(&self, now: Instant) -> Duration {
        self.at
            + self
                .since
                .map_or(Duration::ZERO, |since| now.saturating_duration_since(since))
    }

    fn stop(&mut self, now: Instant) {
        self.at = self.time(now);
        self.since = None;
    }
}

pub struct Session {
    path: PathBuf,
    info: Info,
    ctx: egui::Context,
    run: Run,
    clock: Clock,
    texture: Option<TextureHandle>,
    /// When the frame on screen of this run was due. `None` until it has one.
    shown: Option<Duration>,
    /// A place to go to once the run has shown something.
    sought: Option<Duration>,
    paused: bool,
    /// Whether it goes round, or stops at the end.
    looping: bool,
    /// One that does not go round has got to its end.
    ended: bool,
    muted: Arc<AtomicBool>,
    drawn: Option<Instant>,
}

impl Session {
    /// `ctx` is redrawn when there is a new frame to show.
    pub fn start(
        path: PathBuf,
        info: Info,
        muted: bool,
        looping: bool,
        ctx: egui::Context,
    ) -> Self {
        let muted = Arc::new(AtomicBool::new(muted));
        let run = Run::start(
            &path,
            info,
            Duration::ZERO,
            looping,
            Arc::clone(&muted),
            &ctx,
        );
        Self {
            path,
            info,
            ctx,
            run,
            clock: Clock::default(),
            texture: None,
            shown: None,
            sought: None,
            paused: false,
            looping,
            ended: false,
            muted,
            drawn: None,
        }
    }

    /// Whether the picture stands still until it is told to go on: paused, or
    /// at the end.
    pub fn paused(&self) -> bool {
        self.paused || self.ended
    }

    /// Goes round from now on, or stops at the end. One that has stopped there
    /// starts over when it is to go round.
    pub fn set_looping(&mut self, looping: bool, now: Instant) {
        if looping == self.looping {
            return;
        }
        let place = match self.sought {
            None if self.ended => Duration::ZERO,
            _ => self.position(now),
        };
        self.looping = looping;
        // The frames and the sound that are decoded ahead are for the other
        // way, so they are decoded again. One of unknown length plays once
        // either way.
        if self.info.duration.is_some() {
            self.seek(place);
        }
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn duration(&self) -> Option<Duration> {
        self.info.duration
    }

    /// How far into the video the picture is.
    pub fn position(&self, now: Instant) -> Duration {
        let time = self.sought.unwrap_or_else(|| self.clock.time(now));
        match self.info.duration {
            Some(length) if !length.is_zero() && time >= length => {
                if self.looping {
                    Course::at(time, Some(length), true).from
                } else {
                    length
                }
            }
            _ => time,
        }
    }

    pub fn toggle_pause(&mut self, now: Instant) {
        // At the end, there is only starting over.
        if self.ended {
            (self.paused, self.ended) = (false, false);
            self.seek(Duration::ZERO);
            return;
        }
        self.paused = !self.paused;
        if self.paused {
            self.clock.stop(now);
            self.run.shared.playing.store(false, Ordering::SeqCst);
        }
        self.ctx.request_repaint();
    }

    /// Goes to `place`, which is no later than the end.
    pub fn seek(&mut self, place: Duration) {
        self.sought = Some(self.no_later_than_the_last_frame(place));
        self.ctx.request_repaint();
    }

    /// Not the very end, which is the start, or for one that does not go round
    /// has nothing to show.
    fn no_later_than_the_last_frame(&self, place: Duration) -> Duration {
        let last = self
            .info
            .duration
            .map(|length| length.saturating_sub(Duration::from_secs_f64(1.0 / self.info.fps)));
        last.map_or(place, |last| place.min(last))
    }

    fn restart(&mut self, time: Duration) {
        // Time counts on through every time round, but only while it does.
        let time = if self.looping {
            time
        } else {
            self.no_later_than_the_last_frame(time)
        };
        self.run = Run::start(
            &self.path,
            self.info,
            time,
            self.looping,
            Arc::clone(&self.muted),
            &self.ctx,
        );
        self.clock = Clock {
            at: time,
            since: None,
        };
        self.shown = None;
    }

    /// Takes the frame that is due, and returns the texture with the picture.
    /// `Err` if the video cannot be played.
    pub fn update(&mut self, now: Instant) -> Result<Option<egui::TextureId>> {
        let unseen = self
            .drawn
            .replace(now)
            .is_some_and(|drawn| now.saturating_duration_since(drawn) > UNSEEN);
        if let Some(place) = self.sought
            && (self.shown.is_some() || now.saturating_duration_since(self.run.started) > SEEK_WAIT)
        {
            self.sought = None;
            self.restart(place);
        } else if unseen && self.clock.since.is_some() {
            let time = self.clock.time(now);
            self.restart(time);
        }

        let shared = Arc::clone(&self.run.shared);
        let mut queue = lock(&shared.queue);
        let mut due = None;
        // The first frame of a run is shown at once.
        if self.shown.is_none()
            && let Some(first) = queue.frames.pop_front()
        {
            due = Some(first);
        }
        let time = self.clock.time(now);
        while self.clock.since.is_some()
            && queue
                .frames
                .front()
                .is_some_and(|(at, _)| *at <= time + EARLY)
        {
            due = queue.frames.pop_front();
        }
        if let Some((at, picture)) = due {
            self.shown = Some(at);
            match &mut self.texture {
                Some(texture) => texture.set(picture, TextureOptions::LINEAR),
                None => {
                    let texture = self
                        .ctx
                        .load_texture("video", picture, TextureOptions::LINEAR);
                    self.texture = Some(texture);
                }
            }
            shared.room.notify_all();
        }
        if queue.failed && self.shown.is_none() {
            return Err("it cannot be read as a video".into());
        }
        let next = queue.frames.front().map(|(at, _)| *at);
        let over = queue.over;
        queue.waiting = next.is_none() && !over;
        drop(queue);

        let running = !self.paused && self.shown.is_some();
        // Once through is all there is to one that does not go round. It stops
        // when its length has gone by, so that the last frame has its time and
        // the sound is heard out, or at once if a run had nothing to show.
        let length = self.info.duration.filter(|_| !self.looping);
        let ended = over
            && next.is_none()
            && (self.info.duration.is_none()
                || self.shown.is_none()
                || length.is_some_and(|length| self.clock.time(now) >= length));
        self.ended = ended;
        let overdue = next.is_none()
            && !over
            && self
                .shown
                .is_some_and(|shown| self.clock.time(now) > shown + STARVED);
        if self.clock.since.is_some() && (!running || ended || overdue) {
            self.clock.stop(now);
        } else if self.clock.since.is_none() && running && !ended && next.is_some() {
            let waited = now.saturating_duration_since(self.run.started) > SOUND_WAIT;
            if lock(&shared.sound).ready || waited {
                self.clock.since = Some(now);
            } else {
                self.ctx.request_repaint_after(Duration::from_millis(10));
            }
        }
        // At the end the sound goes on for what the speakers have yet to ask
        // for, which may be half a second.
        shared.playing.store(
            self.clock.since.is_some() || (ended && running),
            Ordering::SeqCst,
        );

        if self.sought.is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(30));
        }
        if self.clock.since.is_some() {
            // The thread wakes the window if there is nothing yet.
            if let Some(next) = next {
                let wait = next.saturating_sub(self.clock.time(now));
                self.ctx.request_repaint_after(wait);
            } else if self.info.duration.is_some() {
                // A still picture goes on being timed, and one that stops at
                // the end is drawn again there.
                let tenth = Duration::from_millis(100);
                let left = length.map(|length| length.saturating_sub(self.clock.time(now)));
                self.ctx
                    .request_repaint_after(left.map_or(tenth, |left| left.min(tenth)));
            }
        }
        Ok(self.texture.as_ref().map(TextureHandle::id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_course_goes_round() {
        let mut course = Course::at(SECOND * 7, Some(SECOND * 3), true);
        assert_eq!((course.from, course.before), (SECOND, SECOND * 6));
        assert_eq!(course.left(), Some(SECOND * 2));
        assert!(course.again());
        assert_eq!((course.from, course.before), (Duration::ZERO, SECOND * 9));

        let mut once = Course::at(SECOND * 7, None, true);
        assert_eq!((once.from, once.left()), (SECOND * 7, None));
        assert!(!once.again());

        let mut once = Course::at(SECOND * 2, Some(SECOND * 3), false);
        assert_eq!((once.from, once.before), (SECOND * 2, Duration::ZERO));
        assert_eq!(once.left(), Some(SECOND));
        assert!(!once.again());
    }

    #[test]
    fn the_speakers_skip_what_came_too_late() {
        let shared = Shared::default();
        let mut out = [9.0; 4];
        // Nothing is taken while the clock stands.
        assert!(send(&shared, &[0.1, 0.2], 10));
        give(&shared, &mut out);
        assert_eq!(out, [0.0; 4]);

        shared.playing.store(true, Ordering::SeqCst);
        give(&shared, &mut out);
        assert_eq!(out, [0.1, 0.2, 0.0, 0.0]);
        // The two that were missing are left out.
        assert!(send(&shared, &[0.3, 0.4, 0.5, 2.0], 10));
        give(&shared, &mut out);
        assert_eq!(out, [0.5, 1.0, 0.0, 0.0]);

        shared.muted.store(true, Ordering::SeqCst);
        assert!(send(&shared, &[0.6; 8], 10));
        give(&shared, &mut out);
        assert_eq!(out, [0.0; 4]);
        // Muted sound still goes by, or it would be behind when it comes back.
        assert_eq!(lock(&shared.sound).samples.len(), 2);
    }
}
