//! Writes the library of images and GIFs used to test the grid.
//!
//! ```sh
//! cargo run --release --example make-test-library -- <folder>
//! ```
//!
//! Every file depends only on the seed and its own number, and all the drawing
//! is integer arithmetic, so the same seed gives the same files on every system.

mod draw;
mod gifs;
mod rng;
mod stills;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::{error, fs, thread};

type Result<T> = std::result::Result<T, Box<dyn error::Error + Send + Sync>>;

const USAGE: &str = "\
Usage: make-test-library <folder> [--seed N] [--images N] [--gifs N]

Writes JPEG and PNG images and animated GIFs into <folder>, which must be new
or empty. Defaults: --seed 1 --images 10000 --gifs 100.";

#[derive(Debug, Clone, Copy)]
struct Options {
    seed: u64,
    images: usize,
    gifs: usize,
    /// Divides every width and height, so that tests can run on small files.
    shrink: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            seed: 1,
            images: 10_000,
            gifs: 100,
            shrink: 1,
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let (folder, options) = match parse(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match generate(&folder, options) {
        Ok(bytes) => {
            println!(
                "Wrote {} images and {} GIFs ({} MB) to {}",
                options.images,
                options.gifs,
                bytes / 1_000_000,
                folder.display()
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn parse(args: Vec<std::ffi::OsString>) -> std::result::Result<(PathBuf, Options), String> {
    let mut options = Options::default();
    let mut folder = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some(flag @ ("--seed" | "--images" | "--gifs")) => {
                let value: u64 = args
                    .next()
                    .and_then(|v| v.to_str()?.parse().ok())
                    .ok_or_else(|| format!("{flag} needs a whole number"))?;
                match flag {
                    "--seed" => options.seed = value,
                    "--images" => options.images = value as usize,
                    _ => options.gifs = value as usize,
                }
            }
            Some(other) if other.starts_with('-') => {
                return Err(format!("unknown option {other}"));
            }
            _ if folder.is_none() => folder = Some(PathBuf::from(arg)),
            _ => return Err("only one folder can be given".to_owned()),
        }
    }
    let folder = folder.ok_or("no folder given")?;
    Ok((folder, options))
}

/// Writes the whole library and returns its size in bytes.
fn generate(folder: &Path, options: Options) -> Result<u64> {
    prepare(folder)?;

    let total = options.gifs + options.images;
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let threads = thread::available_parallelism().map_or(1, |n| n.get());

    // Each thread takes the next unwritten file until none are left.
    let work = || -> Result<u64> {
        let mut bytes = 0;
        while !failed.load(Ordering::Relaxed) {
            let job = next.fetch_add(1, Ordering::Relaxed);
            if job >= total {
                break;
            }
            let written = write_file(folder, options, job);
            match written {
                Ok(size) => bytes += size,
                Err(error) => {
                    failed.store(true, Ordering::Relaxed);
                    return Err(error);
                }
            }
            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
            if done.is_multiple_of(500) {
                println!("{done} of {total} files");
            }
        }
        Ok(bytes)
    };

    thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        workers
            .into_iter()
            .map(|worker| worker.join().expect("a worker thread panicked"))
            .sum()
    })
}

/// Creates the folder, refusing one that already holds files so that nothing of
/// the user's is overwritten or mixed in.
fn prepare(folder: &Path) -> Result<()> {
    fs::create_dir_all(folder)?;
    for entry in fs::read_dir(folder)? {
        // Hidden files such as .DS_Store do not count.
        if !entry?.file_name().as_encoded_bytes().starts_with(b".") {
            return Err(format!(
                "{} is not empty; give a new or empty folder",
                folder.display()
            )
            .into());
        }
    }
    Ok(())
}

/// Writes one file: the GIFs are the first jobs, then the images.
fn write_file(folder: &Path, options: Options, job: usize) -> Result<u64> {
    let (name, data) = match job.checked_sub(options.gifs) {
        None => gifs::encode(options, job + 1)?,
        Some(image) => stills::encode(options, image + 1)?,
    };
    let path = folder.join(name);
    fs::write(&path, &data).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(data.len() as u64)
}
