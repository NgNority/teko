use std::fs;
use std::path::{Path, PathBuf};

use gif::DisposalMethod;

use super::*;
use crate::gifs::{CLEAR, Gif, Kind};

/// Small enough to generate quickly in a debug build.
const SMALL: Options = Options {
    seed: 1,
    images: 24,
    gifs: 8,
    shrink: 8,
};

/// A folder under the system's temporary folder, removed when dropped.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("booru-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn files(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect();
    files.sort();
    files
}

/// FNV-1a over every name and file.
fn fingerprint(files: &[(String, Vec<u8>)]) -> u64 {
    let parts = files
        .iter()
        .flat_map(|(name, data)| name.bytes().chain(data.iter().copied()));
    parts.fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    })
}

/// CI runs this on all three systems, so it shows that they make the same files.
/// If a change to the generator or an encoder is meant to change the files,
/// update the number.
#[test]
fn a_seed_gives_the_same_files_everywhere() {
    let folder = TempFolder::new("fingerprint");
    generate(&folder.0, SMALL).unwrap();
    assert_eq!(fingerprint(&files(&folder.0)), 0x3d20_e39b_63fd_2c30);
}

#[test]
fn another_seed_gives_other_files() {
    let one = stills::encode(SMALL, 1).unwrap();
    let two = stills::encode(Options { seed: 2, ..SMALL }, 1).unwrap();
    assert_ne!(one.1, two.1);
}

#[test]
fn writes_readable_files_with_gifs_sorted_first() {
    let folder = TempFolder::new("readable");
    generate(&folder.0, SMALL).unwrap();
    let files = files(&folder.0);
    assert_eq!(files.len(), 32);
    for (index, (name, data)) in files.iter().enumerate() {
        assert_eq!(name.ends_with(".gif"), index < 8, "{name}");
        // The GIFs are decoded frame by frame in a test below.
        if name.ends_with(".gif") {
            assert!(data.starts_with(b"GIF89a"), "{name}");
        } else {
            image::load_from_memory(data).unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    }
    for extension in [".jpg", ".png"] {
        assert!(files.iter().any(|(name, _)| name.ends_with(extension)));
    }
}

#[test]
fn refuses_a_folder_that_holds_files() {
    let folder = TempFolder::new("occupied");
    fs::create_dir_all(&folder.0).unwrap();
    fs::write(folder.0.join("mine.jpg"), b"keep").unwrap();
    assert!(generate(&folder.0, SMALL).is_err());
    assert_eq!(files(&folder.0).len(), 1);
}

/// Plays each kind of GIF the way a viewer does and checks every frame.
#[test]
fn gif_frames_add_up_to_the_intended_pictures() {
    let mut kinds = Vec::new();
    for number in 1..=4 {
        let gif = Gif::new(SMALL, number);
        kinds.push(gif.kind);
        let (_, data) = gifs::encode(SMALL, number).unwrap();

        let mut decoder = gif::DecodeOptions::new().read_info(&data[..]).unwrap();
        let width = gif.width as usize;
        let mut screen = vec![CLEAR; width * gif.height as usize];
        let mut count = 0;
        while let Some(frame) = decoder.read_next_frame().unwrap() {
            let before = screen.clone();
            let rows = frame.buffer.chunks(usize::from(frame.width));
            for (row, pixels) in rows.enumerate() {
                let start = (usize::from(frame.top) + row) * width + usize::from(frame.left);
                for (x, &pixel) in pixels.iter().enumerate() {
                    if Some(pixel) != frame.transparent {
                        screen[start + x] = pixel;
                    }
                }
            }
            assert!(
                screen == gif.picture(count).pixels,
                "GIF {number}, frame {count}"
            );
            assert_eq!(frame.delay, gif.delays[count]);
            match frame.dispose {
                // Every such frame covers the whole canvas here.
                DisposalMethod::Background => screen.fill(CLEAR),
                DisposalMethod::Previous => screen = before,
                _ => {}
            }
            count += 1;
        }
        assert_eq!(count, gif.delays.len());
    }
    for kind in [Kind::Full, Kind::Changes, Kind::Transparent, Kind::Overlay] {
        assert!(kinds.contains(&kind));
    }
}
