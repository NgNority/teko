//! These need FFmpeg, and pass without testing anything where there is none.
//! The files in `testdata` are made by `testdata/make.sh`.

use std::fs;
use std::io::Cursor;
use std::thread;
use std::time::Instant;

use eframe::egui;
use image::{Rgba, RgbaImage};

use super::*;
use crate::preview;
use crate::testing::TempDir;
use crate::thumbnail::{self, Gate};
use session::Session;

const SECOND: Duration = Duration::from_secs(1);

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/video/testdata")
        .join(name)
}

/// Says so where there is no FFmpeg to test with.
pub fn no_ffmpeg() -> bool {
    let missing = tools().is_err();
    if missing {
        eprintln!("skipped: {NOT_FOUND}");
    }
    missing
}

fn is(pixel: &Rgba<u8>, colour: [u8; 3]) -> bool {
    pixel.0[..3]
        .iter()
        .zip(colour)
        .all(|(&got, wanted)| got.abs_diff(wanted) < 40)
}

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];

#[test]
fn a_video_says_what_it_is() {
    if no_ffmpeg() {
        return;
    }
    for (name, size, seconds, sound) in [
        ("halves.mp4", (64, 48), 2, true),
        ("halves.webm", (64, 48), 2, true),
        ("av1.mp4", (64, 64), 1, false),
        // Recorded on its side.
        ("turned.mp4", (48, 64), 2, false),
    ] {
        let info = probe(&fixture(name)).unwrap();
        assert_eq!((info.width, info.height), size, "{name}");
        let off = info.duration.unwrap().abs_diff(SECOND * seconds);
        assert!(off < Duration::from_millis(50), "{name}: {off:?}");
        assert_eq!(info.fps, 10.0, "{name}");
        assert_eq!(info.sound, sound, "{name}");
    }
}

#[test]
fn what_ffprobe_says_is_read() {
    let told = |video: &str| {
        let text = format!(
            r#"{{"streams": [
                {{"codec_type": "video", "width": 600, "height": 600,
                  "disposition": {{"attached_pic": 1}}}},
                {{"codec_type": "video", {video}}},
                {{"codec_type": "audio"}}
            ], "format": {{"duration": "N/A"}}}}"#
        );
        described(&serde_json::from_str(&text).unwrap())
    };
    // The cover is not the film, and pixels that are not square stretch it.
    let info = told(
        r#""width": 720, "height": 480, "sample_aspect_ratio": "8:9",
           "avg_frame_rate": "0/0", "r_frame_rate": "30000/1001""#,
    )
    .unwrap();
    assert_eq!((info.width, info.height), (640, 480));
    assert!((info.fps - 29.97).abs() < 0.001);
    assert_eq!((info.duration, info.sound), (None, true));

    let info = told(r#""width": 64, "height": 32, "avg_frame_rate": "240/1""#).unwrap();
    assert_eq!(info.fps, 60.0);
    assert!(told(r#""width": 0, "height": 32"#).is_err());
}

#[test]
fn frames_are_read_in_turn_and_from_any_place() {
    if no_ffmpeg() {
        return;
    }
    for name in ["halves.mp4", "halves.webm"] {
        let path = fixture(name);
        let info = probe(&path).unwrap();
        let wanted = |from, size| Wanted {
            from,
            length: None,
            size,
            fps: info.fps,
            threads: 0,
        };
        let read = |wanted| {
            let mut frames = Frames::start(&path, &info, wanted).unwrap();
            std::iter::from_fn(|| frames.next_frame().unwrap()).collect::<Vec<_>>()
        };
        let all = read(wanted(Duration::ZERO, [64, 48]));
        assert_eq!(all.len(), 20, "{name}");
        assert!(is(all[0].get_pixel(30, 20), RED), "{name}");
        assert!(is(all[19].get_pixel(30, 20), BLUE), "{name}");
        let rest = read(wanted(SECOND * 3 / 2, [32, 24]));
        assert_eq!((rest.len(), rest[0].dimensions()), (5, (32, 24)), "{name}");
        assert!(is(rest[0].get_pixel(3, 3), BLUE), "{name}");
    }
}

#[test]
fn the_sound_is_read_as_stereo_samples() {
    if no_ffmpeg() {
        return;
    }
    for name in ["halves.mp4", "halves.webm"] {
        let mut samples = Samples::start(&fixture(name), SECOND, 8000).unwrap();
        let mut all = Vec::new();
        let mut piece = [0.0; 1000];
        loop {
            let read = samples.fill(&mut piece).unwrap();
            if read == 0 {
                break;
            }
            all.extend_from_slice(&piece[..read]);
        }
        // One second is left, of two samples each time.
        assert!(all.len().abs_diff(16_000) < 800, "{name}: {}", all.len());
        let loudest = all.iter().fold(0.0f32, |most, &at| most.max(at.abs()));
        assert!((0.05..=1.0).contains(&loudest), "{name}: {loudest}");
    }
}

#[test]
fn a_video_has_a_thumbnail_and_a_preview() {
    if no_ffmpeg() {
        return;
    }
    let made = thumbnail::make(&fixture("halves.mp4"), &Gate::default()).unwrap();
    assert_eq!((made.width(), made.height()), (64, 48));
    assert!(!made.color().has_alpha());
    assert!(is(made.to_rgba8().get_pixel(30, 20), RED));

    for (name, cap, frames, length) in [
        ("halves.mp4", 20, 2, 2000),
        ("halves.webm", 5, 2, 2000),
        // A WebP that moves goes the way of GIFs.
        ("moving.webp", 20, 2, 400),
    ] {
        let mut out = Cursor::new(Vec::new());
        preview::make(&fixture(name), &Gate::default(), cap, &|| false, &mut out).unwrap();
        out.set_position(0);
        let shown = preview::play(&mut preview::Reader::new(out).unwrap());
        // Frames that change nothing only make the one before stay longer.
        assert_eq!(shown.len(), frames, "{name}");
        assert_eq!(
            shown.iter().map(|frame| frame.0).sum::<u64>(),
            length,
            "{name}"
        );
        assert!(is(shown[0].1.get_pixel(10, 10), RED), "{name}");
    }
}

#[test]
fn only_videos_are_read_as_videos() {
    if no_ffmpeg() {
        return;
    }
    let dir = TempDir::new("video-refused");
    // A list of other files, which FFmpeg would follow.
    let other = fixture("halves.mp4");
    let list = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\n{}\n#EXT-X-ENDLIST\n",
        other.display()
    );
    for (name, data) in [
        ("empty.mp4", ""),
        ("text.webm", "text"),
        ("list.mp4", &list),
    ] {
        let path = dir.path().join(name);
        fs::write(&path, data).unwrap();
        assert!(probe(&path).is_err(), "{name}");
        assert!(thumbnail::make(&path, &Gate::default()).is_err(), "{name}");
    }
    assert!(probe(&dir.path().join("missing.mp4")).is_err());
    // A name that looks like something else is still a file's.
    let path = dir.path().join("-i concat;a %d.mp4");
    fs::copy(&other, &path).unwrap();
    assert_eq!(probe(&path).unwrap().width, 64);
}

/// Draws the session until `done` says so, and returns how long that took.
fn watch(session: &mut Session, ctx: &egui::Context, done: impl Fn(&Session) -> bool) -> Duration {
    let start = Instant::now();
    loop {
        let texture = session.update(Instant::now()).unwrap();
        // There is no GPU to give the textures to.
        ctx.tex_manager().write().take_delta().clear();
        if texture.is_some() && done(session) {
            return start.elapsed();
        }
        assert!(start.elapsed() < SECOND * 60, "timed out");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_video_plays_round_and_round_and_can_be_paused_and_sought() {
    if no_ffmpeg() {
        return;
    }
    let path = fixture("halves.mp4");
    let info = probe(&path).unwrap();
    let ctx = egui::Context::default();
    // Muted, so that a computer with speakers stays quiet.
    let mut session = Session::start(path, info, true, true, ctx.clone());
    watch(&mut session, &ctx, |session| {
        session.position(Instant::now()) > SECOND / 2
    });
    // Past the end and into the second time round.
    watch(&mut session, &ctx, |session| {
        session.position(Instant::now()) < SECOND / 2
    });

    session.toggle_pause(Instant::now());
    let at = session.position(Instant::now());
    thread::sleep(Duration::from_millis(200));
    assert_eq!(session.position(Instant::now()), at);

    session.seek(SECOND * 3 / 2);
    assert_eq!(session.position(Instant::now()), SECOND * 3 / 2);
    // Still paused there.
    for _ in 0..40 {
        watch(&mut session, &ctx, |_| true);
    }
    assert_eq!(session.position(Instant::now()), SECOND * 3 / 2);
    // Not the very end, which is the start.
    session.seek(SECOND * 9);
    assert!(session.position(Instant::now()) < SECOND * 2);
    session.toggle_pause(Instant::now());
    watch(&mut session, &ctx, |session| {
        session.position(Instant::now()) < SECOND
    });
}

#[test]
fn a_video_that_does_not_loop_stops_at_its_end() {
    if no_ffmpeg() {
        return;
    }
    let path = fixture("halves.mp4");
    let info = probe(&path).unwrap();
    let length = info.duration.unwrap();
    let ctx = egui::Context::default();
    let mut session = Session::start(path, info, true, false, ctx.clone());
    watch(&mut session, &ctx, Session::paused);
    // It stays there, with the end as its place.
    thread::sleep(Duration::from_millis(200));
    watch(&mut session, &ctx, |_| true);
    assert!(session.paused());
    assert_eq!(session.position(Instant::now()), length);

    // Play starts it over, and it stops again.
    session.toggle_pause(Instant::now());
    watch(&mut session, &ctx, |session| {
        !session.paused() && session.position(Instant::now()) < SECOND / 2
    });
    watch(&mut session, &ctx, Session::paused);

    // Told to loop while it stands at the end, it goes on.
    session.set_looping(true, Instant::now());
    watch(&mut session, &ctx, |session| {
        !session.paused() && session.position(Instant::now()) > SECOND / 2
    });
    watch(&mut session, &ctx, |session| {
        session.position(Instant::now()) < SECOND / 2
    });

    // Told to stop looping on the way, in its second time round, it ends this
    // one.
    let before = session.position(Instant::now());
    session.set_looping(false, Instant::now());
    assert!(session.position(Instant::now()) >= before);
    watch(&mut session, &ctx, Session::paused);
    assert_eq!(session.position(Instant::now()), length);
    // Still one that was paused stays where it is.
    session.toggle_pause(Instant::now());
    watch(&mut session, &ctx, |session| !session.paused());
    session.toggle_pause(Instant::now());
    let at = session.position(Instant::now());
    session.set_looping(true, Instant::now());
    for _ in 0..40 {
        watch(&mut session, &ctx, |_| true);
    }
    assert!(session.paused());
    assert_eq!(session.position(Instant::now()), at);
}

#[test]
fn an_animated_webp_is_told_from_a_still_one() {
    assert!(crate::moving::is_animated_webp(&fixture("moving.webp")));
    let frames = crate::moving::frames(&fixture("moving.webp")).unwrap();
    assert_eq!(frames.size, [32, 16]);
    let delays: Vec<u64> = frames.map(|frame| frame.unwrap().delay).collect();
    assert_eq!(delays, [200, 200]);

    let dir = TempDir::new("video-still-webp");
    let path = dir.path().join("still.webp");
    RgbaImage::from_pixel(8, 4, Rgba([1, 2, 3, 255]))
        .save(&path)
        .unwrap();
    assert!(!crate::moving::is_animated_webp(&path));
    assert_eq!(crate::moving::frames(&path).unwrap().count(), 1);
}
