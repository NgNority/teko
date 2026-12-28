//! Times searches over 100,000 made-up pictures with about 30 tags each:
//!
//! ```sh
//! cargo test --release search_speed -- --ignored --nocapture
//! ```
//!
//! Set `BOORU_SEARCH_LIBRARY` to a new file to keep the library it makes.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::*;
use crate::library::{
    Category, ContentHash, Kind, Library, NewPicture, PictureId, Rating, Records, RelativePath,
    Source, TagId, TaggerResult,
};
use crate::testing::TempDir;

pub(crate) const PICTURES: usize = 100_000;
const TAGS: usize = 20_000;
/// Tags drawn for each picture. Repeats leave about 30 different ones.
const DRAWS: usize = 40;
const RUNS: usize = 9;
/// The most a search may take.
const LIMIT: Duration = Duration::from_millis(50);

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

    fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }

    /// A tag's number: low ones are very common, and most are rare.
    fn tag(&mut self) -> usize {
        let unit = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        ((TAGS as f64).powf(unit) as usize - 1).min(TAGS - 1)
    }
}

fn name(number: usize) -> String {
    let ending = ["hair", "eyes", "ears", "dress", "bow", "tail", "hat", "sky"];
    format!("tag{number}_{}", ending[number % ending.len()])
}

fn category(number: usize) -> Category {
    match number % 20 {
        _ if number < 100 => Category::General,
        0..=2 => Category::Character,
        3 => Category::Series,
        4 | 5 => Category::Artist,
        6 => Category::Meta,
        _ => Category::General,
    }
}

pub(crate) fn generate(library: &mut Library, root: &Path, now: i64) {
    let mut random = Random(1);
    library
        .edit(|edit| {
            let folder = edit.add_folder(root)?;
            let tags: Vec<TagId> = (0..TAGS)
                .map(|number| edit.tag_for(&name(number), category(number)))
                .collect::<std::result::Result<_, _>>()?;
            // Every tenth of the first few thousand implies a more common one.
            for number in (100..5000).step_by(10) {
                edit.add_implication(tags[number], tags[number / 10])?;
            }
            for number in (0..2000).step_by(4) {
                edit.add_alias(&format!("alias{number}"), tags[number])?;
            }
            let mut looked = Vec::with_capacity(PICTURES);
            for i in 0..PICTURES {
                let gif = random.below(20) == 0;
                let id = edit.add_picture(&NewPicture {
                    hash: ContentHash::of(&i.to_le_bytes()),
                    size: 1000 + random.below(20_000_000),
                    width: 200 + random.below(4000) as u32,
                    height: 200 + random.below(4000) as u32,
                    kind: if gif { Kind::Gif } else { Kind::Jpeg },
                    duration: gif.then(|| Duration::from_millis(100 + random.below(30_000))),
                    added: Some(now - random.below(1500 * 86_400) as i64),
                })?;
                let file = format!(
                    "set{}/picture_{i:06}.{}",
                    i / 500,
                    if gif { "gif" } else { "jpg" }
                );
                let path = RelativePath::new(Path::new(&file)).unwrap();
                let modified = now - random.below(3000 * 86_400) as i64;
                edit.record_file(folder, &path, id, modified * 1_000_000_000)?;
                for _ in 0..DRAWS {
                    edit.add_tag(id, tags[random.tag()], &Source::Import, 1.0)?;
                }
                let rating = match random.below(10) {
                    0..=4 => Some(Rating::General),
                    5 | 6 => Some(Rating::Sensitive),
                    7 => Some(Rating::Questionable),
                    8 => Some(Rating::Explicit),
                    _ => None,
                };
                edit.set_rating(id, rating, &Source::Import)?;
                if random.below(10) == 0 {
                    edit.set_stars(id, 1 + random.below(5) as u8)?;
                }
                if random.below(20) == 0 {
                    edit.set_favorite(id, true)?;
                }
                looked.push(TaggerResult {
                    picture: id,
                    tags: Vec::new(),
                    ratings: Vec::new(),
                });
            }
            // Most have been tagged: what search reads of that is the record,
            // which holds no tags.
            let (most, rest) = looked.split_at(PICTURES * 8 / 10);
            edit.record_results("Speed Tagger", "1", most, |_, _| 0.5)?;
            edit.record_results("Other", "1", &rest[..rest.len() / 2], |_, _| 0.5)?;
            Ok(())
        })
        .unwrap();
}

#[test]
#[ignore = "takes a minute; run with --release"]
fn search_speed() {
    let dir = TempDir::new("search-speed");
    let file = std::env::var_os("BOORU_SEARCH_LIBRARY")
        .map_or_else(|| dir.path().join("library.db"), PathBuf::from);
    assert!(!file.exists(), "{} is already there", file.display());
    let mut library = Library::open(&file).unwrap();
    let context = Context::now(1);

    let started = Instant::now();
    generate(&mut library, &dir.path().join("pictures"), context.now);
    println!("made the library in {:.1?}", started.elapsed());

    let started = Instant::now();
    let mut index = Index::build(&library).unwrap();
    println!("built the index in {:.0?}", started.elapsed());
    assert_eq!(index.len(), PICTURES);
    let mut taggings = 0;
    library
        .for_each_picture_tag(i64::MIN..=i64::MAX, |_, _| taggings += 1)
        .unwrap();
    println!(
        "{:.1} tags on each picture",
        f64::from(taggings) / PICTURES as f64
    );

    let (first, second, rare) = (name(0), name(1), name(TAGS - 7));
    let searches = [
        String::new(),
        first.clone(),
        rare,
        format!("{first} {second}"),
        format!("{first} -{second}"),
        format!("({first} or {second}) -{}", name(2)),
        format!("~{first} ~{second} ~{} ~{}", name(2), name(3)),
        "alias0 alias4".to_owned(),
        "*_hair".to_owned(),
        "*".to_owned(),
        "-*_eyes order:tagcount".to_owned(),
        "*_hair *_eyes *_ears -*_tail".to_owned(),
        "tagcount:>30 gentags:10..20 chartags:>1".to_owned(),
        "rating:q,e width:>=1920 height:>=1080 filesize:>2mb".to_owned(),
        "ratio:16:9 or mpixels:>8 or filetype:gif".to_owned(),
        "date:2025 added:>2025-06 age:<1y".to_owned(),
        "folder:set1 name:*99*".to_owned(),
        "is:animated duration:>5 stars:>=4 is:favorite".to_owned(),
        "tagger:any tagged:<1w".to_owned(),
        "tagger:none or tagger:other".to_owned(),
        "tagger:speed* -unsure:>5 order:tagged".to_owned(),
        "order:name".to_owned(),
        "order:date".to_owned(),
        "order:tagged".to_owned(),
        "order:random".to_owned(),
        "order:landscape".to_owned(),
        format!("{first} order:filesize"),
        format!("({first} or {second} or *_dress) -rating:e -folder:set3 width:>500 order:name"),
    ];

    // Suggestions are made on the UI thread, so must fit in a frame.
    let started = Instant::now();
    let vocabulary = index.vocabulary();
    println!("listed the tags to suggest in {:.1?}", started.elapsed());
    for word in [
        "t", "tag1", "hair", "_h", "alias1", "-tag19", "rating:", "tagger:", "nothing",
    ] {
        let started = Instant::now();
        let found = crate::suggest::for_search(&vocabulary, word).len();
        let took = started.elapsed();
        println!("{took:>9.2?} {found:>3} suggestions for {word:?}");
        if !cfg!(debug_assertions) {
            assert!(took < Duration::from_millis(16), "{word:?} took {took:?}");
        }
    }

    let mut slowest = Duration::ZERO;
    println!("{:>9} {:>9} {:>7}  search", "median", "worst", "found");
    for text in &searches {
        let mut found = 0;
        let mut times: Vec<Duration> = (0..RUNS)
            .map(|_| {
                let started = Instant::now();
                found = index.search(text, &context).unwrap().len();
                started.elapsed()
            })
            .collect();
        times.sort();
        let (median, worst) = (times[RUNS / 2], times[RUNS - 1]);
        println!("{median:>9.2?} {worst:>9.2?} {found:>7}  {text:?}");
        slowest = slowest.max(median);
    }

    // The list of tags beside the results, made with each search.
    for text in ["", &first] {
        let found = index.search(text, &context).unwrap();
        let started = Instant::now();
        let common = index.common_tags(found.iter().copied()).len();
        let took = started.elapsed();
        let results = found.len();
        println!("{took:>9.2?} {common:>3} common tags of {results} results");
        if !cfg!(debug_assertions) {
            assert!(slowest + took < LIMIT, "too slow with the tags");
        }
    }

    // What the window does after tagging by hand, and after managing tags.
    let ids: Vec<PictureId> = library.pictures().unwrap().iter().map(|p| p.id).collect();
    for count in [1, 100, 10_000] {
        let some = &ids[..count];
        library
            .edit(|edit| {
                let tag = edit.tag_for("tagged_by_hand", Category::General)?;
                for &id in some {
                    edit.add_tag(id, tag, &Source::Hand, 1.0)?;
                }
                Ok(())
            })
            .unwrap();
        let started = Instant::now();
        index.refresh(&library, some).unwrap();
        println!("refreshed {count} pictures in {:.2?}", started.elapsed());
    }
    let started = Instant::now();
    index.refresh_tags(&library).unwrap();
    println!("refreshed the tags in {:.2?}", started.elapsed());
    let started = Instant::now();
    index.search("order:name", &context).unwrap();
    println!("first order:name after an edit: {:.2?}", started.elapsed());

    println!("slowest median search: {slowest:.2?}");
    if !cfg!(debug_assertions) {
        assert!(slowest < LIMIT, "a search took {slowest:?}");
    }
}
