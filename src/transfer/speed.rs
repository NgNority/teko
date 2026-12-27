//! Times moving a library of 100,000 made-up pictures with about 30 tags each:
//!
//! ```sh
//! cargo test --release transfer_speed -- --ignored --nocapture
//! ```
//!
//! The pictures' files hold a few bytes each, so the times are those of the
//! library and the file system, not of copying images.

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::export::{self, Progress};
use super::import::{self, Incoming};
use crate::indexer::Indexer;
use crate::library::{Library, Records, UNVERIFIED};
use crate::search::speed::{PICTURES, generate};
use crate::searcher::{Query, Searcher};
use crate::testing::TempDir;

/// Waits for the library thread to have done the request `ticket`.
fn settle(indexer: &Indexer, ticket: usize) {
    while !indexer.status().has_done(ticket) {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(indexer.notices(), Vec::<String>::new());
}

fn timed<T>(what: &str, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let done = work();
    println!("{:>9.2?}  {what}", started.elapsed());
    done
}

/// Imports on a computer whose library is in `data`, searching all the while,
/// and returns once every file has been checked.
fn import(data: &Path, incoming: impl FnOnce(&Path) -> Incoming) {
    let database = data.join("library.db");
    let searcher = Searcher::start(database.clone(), || ());
    let indexer = Indexer::start(database.clone(), Vec::new(), searcher.changes(), || ());
    settle(&indexer, indexer.rescan());
    searcher.listing(indexer.status().listing.unwrap());
    let incoming = incoming(&database);
    let (sender, done) = mpsc::channel();
    let started = Instant::now();
    let ticket = indexer.run(move |library, changes| {
        let _ = sender.send(import::apply(library, &incoming, changes));
    });
    let imported = done.recv().unwrap().unwrap();
    println!(
        "{:>9.2?}  merged: {} new pictures, {} files found",
        started.elapsed(),
        imported.merged.new_pictures,
        imported.found
    );
    timed("then checked every file by its contents", || {
        settle(&indexer, ticket)
    });
    let files = Library::open(&database).unwrap().files().unwrap();
    assert_eq!(files.len(), PICTURES);
    assert!(files.iter().all(|file| file.modified != UNVERIFIED));
    timed("and searching showed them all", || {
        searcher.listing(indexer.status().listing.unwrap());
        searcher.search(Some(Query {
            number: 1,
            text: String::new(),
            seed: 1,
        }));
        loop {
            let results = searcher.take_found().and_then(|found| found.results.ok());
            if results.is_some_and(|results| results.files.len() == PICTURES) {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
    });
}

#[test]
#[ignore = "takes minutes; run with --release"]
fn transfer_speed() {
    let dir = TempDir::new("transfer-speed");
    let pictures = dir.path().join("pictures");
    let mut library = Library::open(&dir.path().join("first/library.db")).unwrap();
    timed("made the library", || {
        generate(&mut library, &pictures, 1_800_000_000)
    });
    // Each file holds what `generate` took its picture's hash of.
    timed("made the pictures' files", || {
        for file in library.files().unwrap() {
            let path = file.path.under(&pictures);
            let number: usize = path.file_stem().unwrap().to_str().unwrap()["picture_".len()..]
                .parse()
                .unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, number.to_le_bytes()).unwrap();
        }
    });

    let out = dir.path().join("out");
    fs::create_dir_all(&out).unwrap();
    let tags = timed("exported the tags", || {
        export::tags(&library, &out, "tags").unwrap()
    });
    println!(
        "           {} MB",
        fs::metadata(&tags.path).unwrap().len() / 1_000_000
    );
    let with_pictures = timed("exported with the pictures", || {
        export::with_pictures(&library, &out, "all", &Progress::default())
            .unwrap()
            .unwrap()
    });
    assert_eq!(with_pictures.copied, PICTURES);

    let read = |ours: &Path, source: &Path| {
        timed("read the export", || import::read(ours, source).unwrap())
    };
    println!("tags only, into an empty library:");
    import(&dir.path().join("second"), |ours| {
        let mut incoming = read(ours, &tags.path);
        incoming.folders[0].here = Some(pictures.clone());
        incoming
    });
    println!("with pictures, into an empty library:");
    import(&dir.path().join("third"), |ours| {
        read(ours, &with_pictures.path.join("library.db"))
    });
    println!("tags only, into the library that has it all already:");
    import(&dir.path().join("second"), |ours| {
        let mut incoming = read(ours, &tags.path);
        incoming.folders[0].here = Some(pictures.clone());
        incoming
    });
}
