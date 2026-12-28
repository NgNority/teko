//! Times the storing of automatic tags with 100,000 made-up pictures that have
//! about 30 tags each already, and 120 scores each from a tagger:
//!
//! ```sh
//! cargo test --release automatic_speed -- --ignored --nocapture
//! ```

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::library::{
    Category, Library, PictureId, Rating, Records, Source, TagScore, TaggerResult,
};
use crate::search::speed::{PICTURES, generate};
use crate::testing::TempDir;

/// Names the made-up tagger knows. Half are tags the library already has.
const WORDS: usize = 10_000;
const SCORES: usize = 120;
/// As many pictures as are written at once while tagging.
const BATCH: usize = 32;

/// SplitMix64.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn result(random: &mut Random, picture: PictureId) -> TaggerResult {
    let mut tags = Vec::with_capacity(SCORES);
    let mut taken = std::collections::HashSet::new();
    while tags.len() < SCORES {
        // Low numbers are common, as real tags are.
        let word = (WORDS as f64).powf(random.unit()) as usize - 1;
        if !taken.insert(word) {
            continue;
        }
        // About 35 of them reach 0.35.
        let score = 0.1 + 0.9 * random.unit().powf(3.6);
        let ending = ["hair", "eyes", "ears", "dress", "bow", "tail", "hat", "sky"];
        let name = match word % 2 {
            0 => format!("tag{word}_{}", ending[word % ending.len()]),
            _ => format!("seen {word}"),
        };
        tags.push(TagScore {
            name,
            category: Category::General,
            score: score as f32,
        });
    }
    TaggerResult {
        picture,
        tags,
        ratings: vec![(Rating::General, 0.9), (Rating::Explicit, 0.1)],
    }
}

/// The size of the library once everything is in the one file, in MB.
fn size(file: &Path) -> f64 {
    let db = rusqlite::Connection::open(file).unwrap();
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    let used: i64 = db
        .query_row(
            "SELECT (page_count - freelist_count) * page_size \
             FROM pragma_page_count, pragma_freelist_count, pragma_page_size",
            [],
            |row| row.get(0),
        )
        .unwrap();
    used as f64 / 1e6
}

/// Applies the threshold while another thread tags by hand now and then, and
/// says how long both took.
fn apply(file: &Path, threshold: f32) {
    let done = AtomicBool::new(false);
    let mut library = Library::open(file).unwrap();
    let (took, changed, waits) = thread::scope(|scope| {
        let by_hand = scope.spawn(|| {
            let mut library = Library::open(file).unwrap();
            let tag = library
                .edit(|edit| edit.tag_for("by_hand", Category::General))
                .unwrap();
            let mut random = Random(u64::from(threshold.to_bits()));
            let mut waits = Vec::new();
            while !done.load(Ordering::Relaxed) {
                let picture = PictureId((random.next() % PICTURES as u64) as i64 + 1);
                let started = Instant::now();
                library
                    .edit(|edit| edit.add_tag(picture, tag, &Source::Hand, 1.0))
                    .unwrap();
                waits.push(started.elapsed());
                thread::sleep(Duration::from_millis(100));
            }
            waits
        });
        let started = Instant::now();
        let mut changed = 0;
        library
            .apply_threshold(
                "model",
                |_, _| threshold,
                |so_far| {
                    changed += so_far.changed.len();
                    true
                },
            )
            .unwrap();
        let took = started.elapsed();
        done.store(true, Ordering::Relaxed);
        (took, changed, by_hand.join().unwrap())
    });
    let mut waits = waits;
    waits.sort();
    println!(
        "threshold {threshold}: {took:.1?}, {changed} pictures changed; \
         {} edits by hand meanwhile, median {:.1?}, slowest {:.1?}",
        waits.len(),
        waits[waits.len() / 2],
        waits[waits.len() - 1],
    );
}

#[test]
#[ignore = "takes minutes; run with --release"]
fn automatic_speed() {
    let dir = TempDir::new("automatic-speed");
    let file = dir.path().join("library.db");
    let mut library = Library::open(&file).unwrap();
    generate(&mut library, &dir.path().join("pictures"), 1_700_000_000);
    let ids: Vec<PictureId> = library.pictures().unwrap().iter().map(|p| p.id).collect();
    let before = size(&file);
    println!("the library before: {before:.0} MB");

    // First with a threshold nothing reaches, to see what the records and
    // scores take on their own.
    let mut random = Random(2);
    let mut writing = Duration::ZERO;
    for batch in ids.chunks(BATCH) {
        let results: Vec<TaggerResult> = batch
            .iter()
            .map(|&picture| result(&mut random, picture))
            .collect();
        let started = Instant::now();
        library
            .edit(|edit| edit.record_results("model", "1.0", &results, |_, _| 2.0))
            .unwrap();
        writing += started.elapsed();
    }
    let scores = size(&file);
    println!(
        "recorded {} pictures in {writing:.1?}; scores and records add {:.0} MB",
        ids.len(),
        scores - before
    );
    drop(library);

    apply(&file, 0.35);
    let tagged = size(&file);
    println!("the tags at 0.35 add {:.0} MB", tagged - scores);
    for threshold in [0.3, 0.45, 0.35] {
        let from = size(&file);
        apply(&file, threshold);
        println!("  and the library changes by {:+.0} MB", size(&file) - from);
    }

    let mut library = Library::open(&file).unwrap();
    let started = Instant::now();
    let results: Vec<TaggerResult> = ids[..BATCH]
        .iter()
        .map(|&picture| result(&mut random, picture))
        .collect();
    library
        .edit(|edit| edit.record_results("model", "1.0", &results, |_, _| 0.35))
        .unwrap();
    println!("tagged {BATCH} pictures again in {:.1?}", started.elapsed());
    for (name, list) in [
        ("not looked at", library.not_looked_at(None).unwrap().len()),
        ("left to tag again", {
            library.edit(|edit| edit.tag_again(None)).unwrap();
            library.left_to_tag_again(None).unwrap().len()
        }),
    ] {
        println!("{list} {name}");
    }
}
