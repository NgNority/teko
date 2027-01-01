use std::fs;
use std::io::Cursor;
use std::time::Duration;

use image::{Rgb, RgbImage, Rgba, RgbaImage};

use super::*;
use crate::testing::{TempDir, with_orientation};

/// What was put on it: the files, and the image that went with them.
type Put = (Vec<PathBuf>, Option<Vec<u8>>);

struct Recording(Sender<Put>);

impl Clipboard for Recording {
    fn put(&mut self, contents: &Contents) -> Result<(), String> {
        let image = contents.image.as_ref().map(|image| image.png.clone());
        self.0.send((contents.files.clone(), image)).unwrap();
        Ok(())
    }
}

struct Refusing;

impl Clipboard for Refusing {
    fn put(&mut self, _: &Contents) -> Result<(), String> {
        Err("it is busy".to_owned())
    }
}

fn copier() -> (Copier, Receiver<Put>) {
    let (sender, put) = mpsc::channel();
    (Copier::onto(Arc::new(Mutex::new(Recording(sender)))), put)
}

fn wait<T>(receiver: &Receiver<T>) -> T {
    receiver.recv_timeout(Duration::from_secs(20)).unwrap()
}

fn save(dir: &TempDir, name: &str, image: impl Into<DynamicImage>) -> PathBuf {
    let path = dir.path().join(name);
    image.into().save(&path).unwrap();
    path
}

fn copy(files: &[PathBuf]) -> Put {
    let (copier, put) = copier();
    copier.copy(files.to_vec(), &egui::Context::default());
    wait(&put)
}

#[test]
fn the_line_says_how_many_it_copies() {
    assert_eq!(label(1, What::Pictures), "Copy picture");
    assert_eq!(label(3, What::Pictures), "Copy 3 pictures");
    assert_eq!(label(12_000, What::Pictures), "Copy 12,000 pictures");
    assert_eq!(label(1, What::Videos), "Copy video");
    assert_eq!(label(3, What::Videos), "Copy 3 videos");
    assert_eq!(label(3, What::Both), "Copy 3 files");
}

#[test]
fn videos_are_told_from_pictures_by_their_names() {
    let of = |names: &[&str]| What::of(&names.iter().map(PathBuf::from).collect::<Vec<_>>());
    assert_eq!(of(&["a.png", "b.gif", "c.webp"]), What::Pictures);
    assert_eq!(of(&["a.mp4", "b.WEBM"]), What::Videos);
    assert_eq!(of(&["a.mp4", "b.jpg"]), What::Both);
    assert_eq!(of(&["b.jpg", "a.mp4"]), What::Both);
}

#[test]
fn one_still_picture_goes_as_its_file_and_as_an_image() {
    let dir = TempDir::new("copy-still");
    let clear = RgbaImage::from_pixel(8, 4, Rgba([1, 2, 3, 9]));
    // A name that an address has to write another way.
    let png = save(&dir, "a b #1 é.png", clear.clone());
    let (files, image) = copy(std::slice::from_ref(&png));
    assert_eq!(files, std::slice::from_ref(&png));
    let image = image::load_from_memory(&image.unwrap()).unwrap();
    assert_eq!(image.into_rgba8(), clear);

    let webp = save(&dir, "b.webp", clear.clone());
    let (_, image) = copy(&[webp]);
    let image = image::load_from_memory(&image.unwrap()).unwrap();
    assert_eq!(image.into_rgba8(), clear);
}

#[test]
fn the_image_is_the_right_way_up() {
    let dir = TempDir::new("copy-turned");
    let path = dir.path().join("a.jpg");
    let mut data = Cursor::new(Vec::new());
    RgbImage::new(16, 8)
        .write_to(&mut data, ImageFormat::Jpeg)
        .unwrap();
    fs::write(&path, with_orientation(data.into_inner(), 6)).unwrap();
    let (files, image) = copy(std::slice::from_ref(&path));
    assert_eq!(files, [path]);
    let image = image::load_from_memory(&image.unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (8, 16));
}

#[test]
fn every_kind_of_picture_is_written_as_it_is() {
    // Bytes that differ, so that a 16-bit value the wrong way round shows.
    let pixels = |x: u32, y: u32| Rgba([x as u8 * 40, y as u8 * 70, 200, 9 + x as u8]);
    let base = DynamicImage::from(RgbaImage::from_fn(5, 3, pixels));
    let deep = DynamicImage::from(image::ImageBuffer::from_fn(5, 3, |x, y| {
        Rgba([x as u16 * 9_001, y as u16 * 20_003, 513, 65_000 - x as u16])
    }));
    let pictures = [
        DynamicImage::from(base.to_luma8()),
        DynamicImage::from(base.to_luma_alpha8()),
        DynamicImage::from(base.to_rgb8()),
        base,
        DynamicImage::from(deep.to_luma16()),
        DynamicImage::from(deep.to_luma_alpha16()),
        DynamicImage::from(deep.to_rgb16()),
        deep,
    ];
    for picture in pictures {
        let png = encode(&picture, None).unwrap();
        let back = image::load_from_memory(&png).unwrap();
        assert_eq!(back.color(), picture.color());
        assert_eq!(back.as_bytes(), picture.as_bytes(), "{:?}", picture.color());
    }
}

#[test]
fn a_gif_and_what_cannot_be_decoded_go_as_files_only() {
    let dir = TempDir::new("copy-files-only");
    let gif = save(&dir, "a.gif", RgbImage::from_pixel(6, 2, Rgb([9, 9, 9])));
    // A GIF however it is named.
    let named = dir.path().join("b.png");
    fs::copy(&gif, &named).unwrap();
    let damaged = dir.path().join("c.png");
    fs::write(&damaged, b"not a picture").unwrap();
    for file in [gif, named, damaged] {
        let (files, image) = copy(std::slice::from_ref(&file));
        assert_eq!(files, [file]);
        assert!(image.is_none());
    }
}

#[test]
fn several_go_as_files_in_their_order() {
    let dir = TempDir::new("copy-several");
    let files = [
        save(&dir, "b.png", RgbImage::new(2, 2)),
        save(&dir, "a.gif", RgbImage::new(2, 2)),
        save(&dir, "c.jpg", RgbImage::new(2, 2)),
    ];
    assert_eq!(copy(&files), (files.to_vec(), None));
}

#[test]
fn a_missing_file_is_said_and_nothing_is_copied() {
    let dir = TempDir::new("copy-gone");
    let file = dir.path().join("gone.png");
    let (copier, put) = copier();
    copier.copy(vec![file.clone()], &egui::Context::default());
    assert_eq!(
        wait(&copier.problems),
        format!("The file is no longer there: {}", file.display())
    );
    assert!(put.try_recv().is_err(), "the clipboard is left as it was");
}

#[test]
fn the_others_are_copied_and_the_missing_are_counted() {
    let dir = TempDir::new("copy-some");
    let there = save(&dir, "a.png", RgbImage::new(2, 2));
    let also = save(&dir, "c.png", RgbImage::new(2, 2));
    let (copier, put) = copier();
    let ctx = egui::Context::default();
    let gone = dir.path().join("b.png");
    copier.copy(vec![there.clone(), gone.clone(), also.clone()], &ctx);
    assert_eq!(wait(&put), (vec![there.clone(), also], None));
    assert_eq!(
        wait(&copier.problems),
        "Copied 2 of 3 pictures: 1 is no longer there."
    );

    // One of several that is left goes as a file, without an image.
    copier.copy(vec![gone.clone(), there.clone()], &ctx);
    assert_eq!(wait(&put), (vec![there], None));
    wait(&copier.problems);

    copier.copy(vec![gone.clone(), gone], &ctx);
    assert_eq!(
        wait(&copier.problems),
        "None of the 2 pictures was copied: 2 are no longer there."
    );
    assert!(put.try_recv().is_err());
}

#[test]
fn both_reasons_are_counted() {
    assert_eq!(
        some_are_missing(2_000, What::Pictures, 1_200, 1),
        "Copied 799 of 2,000 pictures: 1,200 are no longer there and 1 could not be read."
    );
}

#[test]
fn what_the_clipboard_refuses_is_said() {
    let dir = TempDir::new("copy-refused");
    let file = save(&dir, "a.png", RgbImage::new(2, 2));
    let copier = Copier::onto(Arc::new(Mutex::new(Refusing)));
    copier.copy(vec![file], &egui::Context::default());
    assert_eq!(wait(&copier.problems), "Could not copy (it is busy)");
}

#[test]
fn the_last_copy_asked_for_is_the_one_that_counts() {
    let dir = TempDir::new("copy-later");
    let first = save(&dir, "a.png", RgbImage::new(2, 2));
    let second = save(&dir, "b.png", RgbImage::new(2, 2));
    let (copier, put) = copier();
    let ctx = egui::Context::default();

    // Neither can land while the clipboard is held.
    let held = copier.clipboard.lock().unwrap();
    copier.copy(vec![first.clone()], &ctx);
    copier.copy(vec![second.clone()], &ctx);
    drop(held);
    assert_eq!(wait(&put).0, [second]);

    // Nor after something else was copied.
    let held = copier.clipboard.lock().unwrap();
    copier.copy(vec![first], &ctx);
    copier.cancel();
    drop(held);
    assert!(put.recv_timeout(Duration::from_millis(500)).is_err());
}

/// Puts files on the system's real clipboard, so it is run by hand, to paste
/// into other apps:
///
/// `BM_COPY=/a.png:/b.gif BM_HOLD=60 cargo test copies_to_the_system -- --ignored`
///
/// On Windows the paths are separated by `;`. On Linux what was copied is gone
/// when the test ends, so `BM_HOLD` says how many seconds it stays.
#[test]
#[ignore = "replaces what is on the clipboard"]
fn copies_to_the_system_clipboard() {
    let files = std::env::var_os("BM_COPY").expect("BM_COPY lists the files");
    let copier = Copier::default();
    copier.copy(
        std::env::split_paths(&files).collect(),
        &egui::Context::default(),
    );
    let hold = std::env::var("BM_HOLD")
        .ok()
        .and_then(|seconds| seconds.parse().ok())
        .unwrap_or(5);
    let problem = copier.problems.recv_timeout(Duration::from_secs(hold));
    assert!(problem.is_err(), "{problem:?}");
}

/// On a pasteboard of its own, so the user's is left alone.
#[cfg(target_os = "macos")]
#[test]
fn the_pasteboard_has_each_file_and_the_image_of_one() {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG};
    use objc2_foundation::NSString;

    let dir = TempDir::new("copy-mac");
    let first = save(&dir, "a b #1 é.png", RgbImage::new(2, 2));
    let second = save(&dir, "b.gif", RgbImage::new(2, 2));
    let name = format!("booru-manager test {}", std::process::id());
    let mut clipboard = system::Clipboard {
        named: Some(name.clone()),
    };
    let pasteboard = NSPasteboard::pasteboardWithName(&NSString::from_str(&name));
    // SAFETY: AppKit's own names for types, which are never nil.
    let (file_url, png) = unsafe { (NSPasteboardTypeFileURL, NSPasteboardTypePNG) };

    let image = picture(&first).unwrap();
    let bytes = image.png.clone();
    let contents = Contents {
        files: vec![first.clone()],
        image: Some(image),
    };
    clipboard.put(&contents).unwrap();
    let items = pasteboard.pasteboardItems().unwrap();
    assert_eq!(items.len(), 1);
    let item = items.objectAtIndex(0);
    let url = item.stringForType(file_url).unwrap().to_string();
    assert!(url.starts_with("file:///"), "{url}");
    assert!(url.ends_with("a%20b%20%231%20%C3%A9.png"), "{url}");
    assert_eq!(item.dataForType(png).unwrap().to_vec(), bytes);

    let contents = Contents {
        files: vec![first, second],
        image: None,
    };
    clipboard.put(&contents).unwrap();
    let items = pasteboard.pasteboardItems().unwrap();
    assert_eq!(items.len(), 2);
    let url = items.objectAtIndex(1).stringForType(file_url).unwrap();
    assert!(url.to_string().ends_with("/b.gif"));
    // SAFETY: the pasteboard was made here and is not used again. AppKit's
    // bindings leave this one out.
    let _: () = unsafe { objc2::msg_send![&*pasteboard, releaseGlobally] };
}
