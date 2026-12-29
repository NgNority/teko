//! The clipboard of Windows. The files go as a list, which File Explorer and
//! chat apps take. One still picture is also there as an image, in the two
//! forms that picture editors read.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};

use clipboard_win::{options, raw};
use image::RgbaImage;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::Contents;

/// The system keeps what is put there, also after the app closes.
#[derive(Default)]
pub struct Clipboard {}

/// The clipboard may be held by another app for a moment.
const ATTEMPTS: usize = 20;
/// The format for a bitmap with its transparency.
const CF_DIBV5: u32 = 17;
/// The app's window, or 0 before there is one.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Says which window copies. Without one, Windows keeps the app's share of a
/// large picture in memory after another app has copied something else.
pub fn owned_by(window: &impl HasWindowHandle) {
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::Win32(window) = handle.as_raw()
    {
        WINDOW.store(window.hwnd.get(), Ordering::Relaxed);
    }
}

impl super::Clipboard for Clipboard {
    fn put(&mut self, contents: &Contents) -> Result<(), String> {
        let files: Vec<String> = contents
            .files
            .iter()
            .map(|file| {
                plain(file)
                    .to_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("Windows cannot take the name of {}", file.display()))
            })
            .collect::<Result<_, _>>()?;
        let said = |error: clipboard_win::ErrorCode| error.to_string();
        let window = WINDOW.load(Ordering::Relaxed) as _;
        let _open = clipboard_win::Clipboard::new_attempts_for(window, ATTEMPTS).map_err(said)?;
        raw::empty().map_err(said)?;
        raw::set_file_list_with(&files, options::NoClear).map_err(said)?;
        if let Some(image) = &contents.image {
            if let Some(format) = clipboard_win::register_format("PNG") {
                raw::set_without_clear(format.get(), &image.png).map_err(said)?;
            }
            raw::set_without_clear(CF_DIBV5, &image.bitmap).map_err(said)?;
        }
        Ok(())
    }
}

/// The path as File Explorer writes it: with `\` between the parts, and without
/// the `\\?\` that a resolved path starts with.
fn plain(file: &Path) -> PathBuf {
    let file: PathBuf = file.components().collect();
    let Some(text) = file.to_str() else {
        return file;
    };
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{share}"))
    } else if let Some(local) = text.strip_prefix(r"\\?\") {
        PathBuf::from(local)
    } else {
        file
    }
}

/// A `BITMAPV5HEADER` and the pixels, from the bottom row up, as blue, green,
/// red and alpha.
pub(super) fn bitmap(pixels: &RgbaImage) -> Vec<u8> {
    const HEADER: usize = 124;
    let (width, height) = pixels.dimensions();
    let size = pixels.as_raw().len();
    let mut data = Vec::with_capacity(HEADER + size);
    let mut number = |value: u32| data.extend_from_slice(&value.to_le_bytes());
    number(HEADER as u32);
    number(width);
    number(height);
    // One plane of 32 bits, with the colours where the masks say.
    number(1 | (32 << 16));
    number(3);
    number(size as u32);
    // No density and no palette.
    for _ in 0..4 {
        number(0);
    }
    for mask in [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000] {
        number(mask);
    }
    // sRGB.
    number(0x7352_4742);
    // End points and gamma, which sRGB does not use.
    for _ in 0..12 {
        number(0);
    }
    // The intent for pictures, and no profile.
    number(4);
    for _ in 0..3 {
        number(0);
    }
    debug_assert_eq!(data.len(), HEADER);
    for row in pixels.rows().rev() {
        for pixel in row {
            let [red, green, blue, alpha] = pixel.0;
            data.extend_from_slice(&[blue, green, red, alpha]);
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn a_bitmap_has_its_rows_from_the_bottom_up() {
        let mut pixels = RgbaImage::new(1, 2);
        pixels.put_pixel(0, 0, Rgba([1, 2, 3, 4]));
        pixels.put_pixel(0, 1, Rgba([5, 6, 7, 8]));
        let data = bitmap(&pixels);
        assert_eq!(data.len(), 124 + 8);
        assert_eq!(data[..4], 124u32.to_le_bytes());
        assert_eq!(data[124..], [7, 6, 5, 8, 3, 2, 1, 4]);
    }

    #[test]
    #[ignore = "replaces what is on the clipboard"]
    fn the_clipboard_has_the_files_and_the_image() {
        let dir = crate::testing::TempDir::new("copy-windows");
        let files: Vec<PathBuf> = ["a b é 絵.png", "b.gif"]
            .iter()
            .map(|name| {
                let file = dir.path().join(name);
                std::fs::write(&file, b"").unwrap();
                file
            })
            .collect();
        let image = crate::copy::Image {
            png: vec![1, 2, 3],
            bitmap: bitmap(&RgbaImage::new(3, 2)),
        };
        let contents = Contents {
            files: files.clone(),
            image: Some(image),
        };
        crate::copy::Clipboard::put(&mut Clipboard {}, &contents).unwrap();
        let png = clipboard_win::register_format("PNG").unwrap().get();
        {
            let _open = clipboard_win::Clipboard::new_attempts(ATTEMPTS).unwrap();
            let mut listed = Vec::new();
            raw::get_file_list_path(&mut listed).unwrap();
            assert_eq!(listed, files);
            let mut data = Vec::new();
            raw::get_vec(png, &mut data).unwrap();
            assert_eq!(data[..3], [1, 2, 3]);
            assert!(raw::is_format_avail(CF_DIBV5));
        }

        let contents = Contents { files, image: None };
        crate::copy::Clipboard::put(&mut Clipboard {}, &contents).unwrap();
        assert!(!raw::is_format_avail(png) && !raw::is_format_avail(CF_DIBV5));
    }

    #[test]
    fn a_resolved_path_is_written_the_usual_way() {
        assert_eq!(
            plain(Path::new(r"\\?\C:\a\b.png")),
            Path::new(r"C:\a\b.png")
        );
        assert_eq!(
            plain(Path::new(r"\\?\UNC\nas\art\b.png")),
            Path::new(r"\\nas\art\b.png")
        );
        assert_eq!(plain(Path::new("C:/a/b.png")).to_str(), Some(r"C:\a\b.png"));
    }
}
