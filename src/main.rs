// Stops Windows from opening a console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod animation;
mod app;
mod app_icon;
mod auto_tagging;
// Parts of it have no use where there is no ONNX Runtime.
#[cfg_attr(not(onnxruntime), allow(dead_code, unused_imports))]
mod autotag;
mod bars;
mod bench;
mod cache;
mod copy;
mod data_folders;
mod dialog;
mod folders;
mod full;
mod grid;
mod history;
mod icons;
mod indexer;
// Not all of it has a use in the window yet, such as changing tags.
#[cfg_attr(not(test), allow(dead_code, unused_imports))]
mod library;
mod loader;
mod memory;
mod messages;
mod moving;
mod number;
mod own_taggers;
mod panels;
mod picture_menu;
mod places;
mod playback;
mod player;
mod preview;
mod priority;
mod readout;
mod reveal;
mod saved;
mod saved_menu;
mod scan;
mod search;
mod search_bar;
mod searcher;
mod selection;
mod settings;
mod settings_window;
mod sidebar;
mod stats;
mod suggest;
mod tag_files;
mod tag_menu;
mod tagger_setup;
mod taggers;
mod tagging;
#[cfg(test)]
mod testing;
mod thumbnail;
mod thumbnails;
mod tiles;
mod transfer;
mod video;
mod viewer;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use eframe::egui;

const USAGE: &str = "\
Usage: teko [<folder>...] [--cell <points>]
       teko <folder> --bench <file> [--cell <points>] [--tagger <tagger>]

Each <folder> is added to the library, with its subfolders.

--bench scrolls through the one folder by itself for about half a minute,
writes a summary of frame times and memory to <file>, and closes. It does not
use the library.
--tagger, with --bench, tags the folder in the background meanwhile with the
tagger in the folder <tagger>, in a library of its own.
--cell starts with cells of that size, from 32 to 320 points.";

#[derive(Debug, Default, PartialEq)]
struct Options {
    folders: Vec<PathBuf>,
    bench: Option<PathBuf>,
    cell: Option<f32>,
    tagger: Option<PathBuf>,
}

fn main() -> ExitCode {
    // The app started again by itself, to run a tagger. It opens no window.
    let mut args = std::env::args_os().skip(1).peekable();
    if args.next_if(|arg| arg == autotag::ARGUMENT).is_some() {
        return autotag::serve(args);
    }
    let options = match parse(args) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    let mut viewport = app_icon::on(egui::ViewportBuilder::default())
        // How a Linux desktop matches the window with its entry in the menu.
        .with_app_id("teko")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([480.0, 320.0]);
    if options.bench.is_some() {
        // A covered window is not drawn at full rate, and a resized one does
        // not compare with other runs.
        viewport = viewport
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_resizable(false);
    }
    // A benchmark uses none of what is kept, and so moves none of it.
    if options.bench.is_none() {
        data_folders::carry_over();
    }
    let native = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let result = eframe::run_native(
        "Teko",
        native,
        Box::new(|cc| {
            #[cfg(windows)]
            copy::owned_by(cc);
            Ok(Box::new(app::Teko::new(
                &cc.egui_ctx,
                options.folders,
                options.bench,
                options.cell,
                options.tagger,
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
        } else if arg == "--tagger" {
            let tagger = args.next().ok_or("--tagger needs a tagger's folder")?;
            options.tagger = Some(PathBuf::from(tagger));
        } else if arg == "--cell" {
            let cell = args
                .next()
                .and_then(|cell| cell.to_str()?.parse().ok())
                .filter(|cell| grid::CELL_SIZES.contains(cell))
                .ok_or("--cell needs a size from 32 to 320")?;
            options.cell = Some(cell);
        } else if arg.as_encoded_bytes().starts_with(b"--") {
            return Err(format!("unknown option {}", arg.to_string_lossy()));
        } else {
            options.folders.push(PathBuf::from(arg));
        }
    }
    if options.bench.is_some() && options.folders.len() != 1 {
        return Err("--bench needs one folder".to_owned());
    }
    if options.tagger.is_some() && options.bench.is_none() {
        return Err("--tagger goes with --bench".to_owned());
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
            folders: vec!["pictures".into()],
            bench: Some("out.txt".into()),
            cell: None,
            tagger: None,
        };
        assert_eq!(run(&["pictures", "--bench", "out.txt"]).unwrap(), both);
        assert_eq!(run(&["--bench", "out.txt", "pictures"]).unwrap(), both);
        assert_eq!(run(&["--cell", "80"]).unwrap().cell, Some(80.0));
        assert_eq!(run(&["a", "b"]).unwrap().folders.len(), 2);
        let tagging = run(&["a", "--bench", "out.txt", "--tagger", "model"]).unwrap();
        assert_eq!(tagging.tagger, Some("model".into()));
    }

    #[test]
    fn rejects_what_it_does_not_understand() {
        for args in [
            &["--bench"][..],
            &["--bench", "out.txt"],
            &["a", "b", "--bench", "out.txt"],
            &["--fast"],
            &["--cell"],
            &["a", "--tagger", "model"],
            &["a", "--bench", "out.txt", "--tagger"],
            &["--cell", "8"],
        ] {
            assert!(run(args).is_err(), "{args:?}");
        }
    }
}
