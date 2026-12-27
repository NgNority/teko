use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use super::*;
use crate::indexer::Indexer;
use crate::library::{Category, Records, Source};
use crate::testing::TempDir;

/// A library of small pictures on disk, searched as the window does it.
struct Test {
    dir: TempDir,
    searcher: Searcher,
    indexer: Indexer,
    listing: Arc<Listing>,
    number: u64,
}

impl Test {
    fn new(label: &str, names: &[&str]) -> Self {
        let dir = TempDir::new(label);
        fs::create_dir_all(dir.path().join("pictures")).unwrap();
        for name in names {
            write(&dir.path().join("pictures").join(name), name);
        }
        let database = dir.path().join("library.db");
        let searcher = Searcher::start(database.clone(), || ());
        let indexer = Indexer::start(
            database,
            vec![dir.path().join("pictures")],
            searcher.changes(),
            || (),
        );
        let mut test = Self {
            dir,
            searcher,
            indexer,
            listing: Arc::default(),
            number: 0,
        };
        test.list(names);
        test
    }

    /// Waits until the files of these names have been listed and recorded, and
    /// hands the list to the searcher.
    fn list(&mut self, names: &[&str]) {
        wait(|| {
            let status = self.indexer.status();
            let listing = status.listing?;
            let library = Library::open(&self.dir.path().join("library.db")).ok()?;
            let recorded = library.files().ok()?;
            let there = recorded.iter().filter(|file| !file.missing).count();
            let listed = listing.files.iter().map(|file| file.file_name().unwrap());
            (listed.eq(names.iter().copied()) && there == names.len()).then(|| {
                self.listing = Arc::clone(&listing);
                self.searcher.listing(listing);
            })
        });
    }

    /// Tags the picture in the file called `name`.
    fn tag(&self, name: &str, tag: &str) {
        let mut library = Library::open(&self.dir.path().join("library.db")).unwrap();
        let files = library.files().unwrap();
        let file = files
            .iter()
            .find(|file| file.path.as_os_str() == name)
            .unwrap();
        let picture = file.picture;
        library
            .edit(|edit| {
                let tag = edit.tag_for(tag, Category::General)?;
                edit.add_tag(picture, tag, &Source::Hand, 1.0)
            })
            .unwrap();
        self.searcher.changes().pictures(vec![picture]);
    }

    fn search(&mut self, text: &str) {
        self.number += 1;
        self.searcher.search(Some(Query {
            number: self.number,
            text: text.to_owned(),
            seed: 1,
        }));
    }

    /// Waits for an answer to the last search that `until` accepts, and returns
    /// the names found and whether they are stale.
    fn found(&self, until: impl Fn(&[String]) -> bool) -> (Vec<String>, bool) {
        wait(|| {
            let found = self.searcher.take_found()?;
            let current = found.number == self.number && Arc::ptr_eq(&found.listing, &self.listing);
            let results = found.results.ok().filter(|_| current)?;
            let names: Vec<String> = results
                .files
                .iter()
                .map(|file| file.file_name().unwrap().to_string_lossy().into_owned())
                .collect();
            for (file, &place) in results.files.iter().zip(results.order.iter()) {
                assert_eq!(*file, self.listing.files[place as usize]);
            }
            until(&names).then_some((names, results.stale))
        })
    }
}

fn write(path: &Path, content: &str) {
    let colour = content.bytes().fold([0; 3], |mut colour, byte| {
        colour[usize::from(byte) % 3] ^= byte;
        colour
    });
    let side = 4 + content.len() as u32;
    image::RgbImage::from_pixel(side, 4, image::Rgb(colour))
        .save(path)
        .unwrap();
}

#[track_caller]
fn wait<T>(mut done: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = done() {
            return value;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "timed out");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn what_is_tagged_is_found_and_suggested() {
    let mut test = Test::new("searcher-tags", &["a.png", "bb.png", "ccc.png"]);
    test.tag("ccc.png", "cat");
    test.tag("a.png", "cat");
    test.search("cat");
    // In the order of the folder, as no other was asked for.
    let (names, stale) = test.found(|names| names.len() == 2);
    assert_eq!(names, ["a.png", "ccc.png"]);
    assert!(!stale);
    wait(|| (test.searcher.vocabulary().tags.first()?.count == 2).then_some(()));

    test.search("cat order:width_desc");
    assert_eq!(test.found(|_| true).0, ["ccc.png", "a.png"]);
}

#[test]
fn results_bring_their_common_tags() {
    let mut test = Test::new("searcher-common", &["a.png", "bb.png"]);
    test.tag("a.png", "cat");
    test.tag("a.png", "solo");
    test.tag("bb.png", "solo");
    let common = |test: &mut Test, expected: &[(&str, u32)]| {
        wait(|| {
            let found = test.searcher.take_found()?;
            let tags = found.results.ok()?.tags;
            let tags = tags.iter().map(|tag| (tag.name.as_str(), tag.count));
            tags.eq(expected.iter().copied()).then_some(())
        });
    };
    test.search("solo");
    common(&mut test, &[("solo", 2), ("cat", 1)]);

    // A tag given while the results are on screen is counted.
    test.tag("bb.png", "cat");
    common(&mut test, &[("cat", 2), ("solo", 2)]);
}

#[test]
fn what_stops_matching_stays_until_searched_again() {
    let mut test = Test::new("searcher-keeps", &["a.png", "bb.png"]);
    test.search("tagcount:0");
    assert_eq!(test.found(|_| true).0, ["a.png", "bb.png"]);

    test.tag("a.png", "cat");
    let (names, stale) = test.found(|_| true);
    assert_eq!((names.len(), stale), (2, true));

    test.search("tagcount:0");
    assert_eq!(test.found(|_| true), (vec!["bb.png".to_owned()], false));
}

#[test]
fn after_the_tags_are_managed_only_what_matches_is_shown() {
    let mut test = Test::new("searcher-managed", &["a.png", "bb.png"]);
    test.tag("a.png", "cat");
    test.tag("bb.png", "cat");
    test.search("cat");
    assert_eq!(test.found(|names| names.len() == 2).0.len(), 2);

    // As when the tag is taken off a picture by a merge or a deletion.
    let mut library = Library::open(&test.dir.path().join("library.db")).unwrap();
    let cat = library.tag_named("cat").unwrap().unwrap().id;
    let picture = library.taggings_with(cat).unwrap()[0].0;
    library
        .edit(|edit| edit.restore_tag(picture, cat, None))
        .unwrap();
    test.searcher.changes().managed(vec![picture]);
    let (names, stale) = test.found(|names| names.len() == 1);
    assert_eq!((names.len(), stale), (1, false));
}

#[test]
fn new_and_removed_files_follow() {
    let mut test = Test::new("searcher-files", &["bb.png", "ccc.png"]);
    test.search("width:>0");
    assert_eq!(test.found(|_| true).0.len(), 2);

    write(&test.dir.path().join("pictures/a.png"), "a.png");
    fs::remove_file(test.dir.path().join("pictures/ccc.png")).unwrap();
    test.indexer.rescan();
    test.list(&["a.png", "bb.png"]);
    let (names, stale) = test.found(|names| names.len() == 2 && names.contains(&"a.png".into()));
    // The new one comes after what was there, until it is searched again.
    assert_eq!(names, ["bb.png", "a.png"]);
    assert!(stale);
}

#[test]
fn mistakes_are_reported() {
    let mut test = Test::new("searcher-mistakes", &["a.png"]);
    test.search("nothing_has_this");
    let problems = wait(|| {
        let found = test.searcher.take_found()?;
        found.results.err()
    });
    assert_eq!(
        problems[0].message,
        "there is no tag called `nothing_has_this`"
    );

    // Deleting and renaming tags is followed too.
    test.tag("a.png", "cat");
    test.searcher.changes().tags();
    test.search("cat");
    assert_eq!(test.found(|_| true).0, ["a.png"]);
}

/// How long results take to reach the grid with a large library. Not on the UI
/// thread, apart from the last step.
#[test]
#[ignore = "takes a while; run with --release"]
fn searcher_speed() {
    use crate::library::{ContentHash, Kind, NewPicture, RelativePath};

    const PICTURES: usize = 100_000;
    let dir = TempDir::new("searcher-speed");
    let root = dir.path().join("pictures");
    let database = dir.path().join("library.db");
    let mut library = Library::open(&database).unwrap();
    let mut files = Vec::with_capacity(PICTURES);
    library
        .edit(|edit| {
            let folder = edit.add_folder(&root)?;
            for number in 0..PICTURES {
                let picture = edit.add_picture(&NewPicture {
                    hash: ContentHash::of(&number.to_le_bytes()),
                    size: 100,
                    width: 10,
                    height: 10,
                    kind: Kind::Png,
                    duration: None,
                    added: None,
                })?;
                let name = format!("set{}/picture_{number:06}.png", number / 500);
                let path = RelativePath::new(Path::new(&name)).unwrap();
                edit.record_file(folder, &path, picture, 0)?;
                files.push(path.under(&root));
            }
            Ok(())
        })
        .unwrap();
    let listing = Arc::new(Listing {
        files: files.into(),
        marks: Vec::new(),
    });

    let mut worker = Worker::new(database);
    let mut run = |label: &str, command: Command| {
        let start = Instant::now();
        let news = worker.take([command].into_iter()).unwrap();
        let (_, found) = worker.act(news).unwrap();
        println!("{:>9.1?}  {label}", start.elapsed());
        found
    };
    run("build the index", Command::Listing(listing));
    for (number, label) in [(1, "first search"), (2, "next search")] {
        let query = Query {
            number,
            text: "width:10".to_owned(),
            seed: 1,
        };
        let found = run(label, Command::Search(Some(query))).unwrap();
        let results = found.results.unwrap();
        assert_eq!(results.order.len(), PICTURES);
        // What the UI thread does with them.
        let start = Instant::now();
        assert_eq!(results.places(PICTURES).len(), PICTURES);
        println!("{:>9.1?}  take them into the grid", start.elapsed());
    }
}
