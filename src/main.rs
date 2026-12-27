// Stops Windows from opening a console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod animation;
mod app;
mod bench;
mod cache;
mod full;
mod grid;
// Nothing in the window uses it yet: adding folders to it comes next.
#[cfg_attr(not(test), allow(dead_code, unused_imports))]
mod library;
mod loader;
mod memory;
mod playback;
mod player;
mod preview;
mod readout;
mod scan;
// Nothing in the window uses it yet: the search bar comes next.
#[cfg_attr(not(test), allow(dead_code, unused_imports))]
mod search;
mod selection;
mod settings;
mod stats;
#[cfg(test)]
mod testing;
mod thumbnail;
mod thumbnails;
mod tiles;
mod viewer;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use eframe::egui;

const USAGE: &str = "\
Usage: booru-manager [<folder>] [--bench <file>] [--cell <points>]

--bench scrolls through the folder by itself for about half a minute, writes a
summary of frame times and memory to <file>, and closes.
--cell starts with cells of that size, from 32 to 320 points.";

#[derive(Debug, Default, PartialEq)]
struct Options {
    folder: Option<PathBuf>,
    bench: Option<PathBuf>,
    cell: Option<f32>,
}

fn main() -> ExitCode {
    let options = match parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([480.0, 320.0]);
    if options.bench.is_some() {
        // A covered window is not drawn at full rate, and a resized one does
        // not compare with other runs.
        viewport = viewport
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_resizable(false);
    }
    let native = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let result = eframe::run_native(
        "booru-manager",
        native,
        Box::new(|cc| {
            Ok(Box::new(app::BooruManager::new(
                &cc.egui_ctx,
                options.folder,
                options.bench,
                options.cell,
            )))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Options, String> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        if arg == "--bench" {
            let file = args.next().ok_or("--bench needs a file to write to")?;
            options.bench = Some(PathBuf::from(file));
        } else if arg == "--cell" {
            let cell = args
                .next()
                .and_then(|cell| cell.to_str()?.parse().ok())
                .filter(|cell| grid::CELL_SIZES.contains(cell))
                .ok_or("--cell needs a size from 32 to 320")?;
            options.cell = Some(cell);
        } else if arg.as_encoded_bytes().starts_with(b"--") {
            return Err(format!("unknown option {}", arg.to_string_lossy()));
        } else if options.folder.is_none() {
            options.folder = Some(PathBuf::from(arg));
        } else {
            return Err("only one folder can be given".to_owned());
        }
    }
    if options.bench.is_some() && options.folder.is_none() {
        return Err("--bench needs a folder".to_owned());
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Options, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn reads_the_folder_and_the_benchmark_file() {
        assert_eq!(run(&[]).unwrap(), Options::default());
        let both = Options {
            folder: Some("pictures".into()),
            bench: Some("out.txt".into()),
            cell: None,
        };
        assert_eq!(run(&["pictures", "--bench", "out.txt"]).unwrap(), both);
        assert_eq!(run(&["--bench", "out.txt", "pictures"]).unwrap(), both);
        assert_eq!(run(&["--cell", "80"]).unwrap().cell, Some(80.0));
    }

    #[test]
    fn rejects_what_it_does_not_understand() {
        for args in [
            &["--bench"][..],
            &["--bench", "out.txt"],
            &["a", "b"],
            &["--fast"],
            &["--cell"],
            &["--cell", "8"],
        ] {
            assert!(run(args).is_err(), "{args:?}");
        }
    }
}
