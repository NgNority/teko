use std::path::Path;
use std::time::Duration;

use jiff::tz::{Offset, TimeZone};

use super::filter::glob;
use super::*;
use crate::library::{
    Category, ContentHash, FolderId, Kind, Library, NewPicture, PictureId, Rating, Records,
    RelativePath, Source, TagId, TagScore, TaggerResult,
};
use crate::testing::TempDir;

const DAY: i64 = 86_400;
/// 2026-06-15 12:00 UTC.
const NOW: i64 = 1_781_524_800;

/// A picture to put in the test library. The path names it in the results.
struct Make {
    path: &'static str,
    width: u32,
    height: u32,
    size: u64,
    duration: Option<u64>,
    added: i64,
    modified: i64,
    tags: &'static str,
    rating: Option<Rating>,
    stars: u8,
    favorite: bool,
}

impl Default for Make {
    fn default() -> Self {
        Self {
            path: "",
            width: 1000,
            height: 1000,
            size: 1000,
            duration: None,
            added: NOW - 1000 * DAY,
            modified: NOW - 1000 * DAY,
            tags: "",
            rating: None,
            stars: 0,
            favorite: false,
        }
    }
}

fn relative(path: &str) -> RelativePath {
    RelativePath::new(Path::new(path)).unwrap()
}

fn kind(path: &str) -> Kind {
    match path.rsplit_once('.').unwrap().1.to_lowercase().as_str() {
        "png" => Kind::Png,
        "webp" => Kind::Webp,
        "gif" => Kind::Gif,
        _ => Kind::Jpeg,
    }
}

/// `character:rin` makes a tag of that category.
fn categorized(typed: &str) -> (&str, Category) {
    match typed.split_once('/') {
        Some(("character", name)) => (name, Category::Character),
        Some(("series", name)) => (name, Category::Series),
        Some(("artist", name)) => (name, Category::Artist),
        Some(("meta", name)) => (name, Category::Meta),
        _ => (typed, Category::General),
    }
}

struct Fixture {
    library: Library,
    folder: FolderId,
    /// Last, so that the library is closed before its folder is removed, which
    /// Windows needs.
    dir: TempDir,
}

impl Fixture {
    fn new(label: &str, pictures: &[Make]) -> Self {
        let dir = TempDir::new(&format!("search-{label}"));
        let mut library = Library::open(&dir.path().join("library.db")).unwrap();
        let root = dir.path().join("Pictures");
        let folder = library.edit(|edit| edit.add_folder(&root)).unwrap();
        let mut fixture = Self {
            dir,
            library,
            folder,
        };
        for picture in pictures {
            fixture.add(picture);
        }
        fixture
    }

    fn add(&mut self, make: &Make) -> PictureId {
        let folder = self.folder;
        self.library
            .edit(|edit| {
                let picture = edit.add_picture(&NewPicture {
                    hash: ContentHash::of(make.path.as_bytes()),
                    size: make.size,
                    width: make.width,
                    height: make.height,
                    kind: kind(make.path),
                    duration: make.duration.map(Duration::from_millis),
                    added: Some(make.added),
                })?;
                let modified = make.modified * 1_000_000_000;
                edit.record_file(folder, &relative(make.path), picture, modified)?;
                for typed in make.tags.split_whitespace() {
                    let (name, category) = categorized(typed);
                    let tag = edit.tag_for(name, category)?;
                    edit.add_tag(picture, tag, &Source::Hand, 1.0)?;
                }
                if make.rating.is_some() {
                    edit.set_rating(picture, make.rating, &Source::Hand)?;
                }
                edit.set_stars(picture, make.stars)?;
                edit.set_favorite(picture, make.favorite)?;
                Ok(picture)
            })
            .unwrap()
    }

    fn index(&self) -> Index {
        Index::build(&self.library).unwrap()
    }

    /// Has the tagger called `tagger` find `scores` in a picture, when it
    /// needs 0.5 for a tag, `ago` seconds before [`NOW`].
    fn look(&mut self, path: &str, tagger: &str, scores: &[(&str, f32)], ago: i64) -> PictureId {
        let picture = self.id(path);
        let result = TaggerResult {
            picture,
            tags: scores
                .iter()
                .map(|&(name, score)| TagScore {
                    name: name.to_owned(),
                    category: Category::General,
                    score,
                })
                .collect(),
            ratings: Vec::new(),
        };
        self.library
            .edit(|edit| {
                edit.record_results(tagger, "1", &[result], |_, _| 0.5)?;
                edit.set_tagged_when(picture, NOW - ago)
            })
            .unwrap();
        picture
    }

    fn tag(&self, name: &str) -> TagId {
        self.library.tag_named(name).unwrap().unwrap().id
    }

    fn id(&self, path: &str) -> PictureId {
        let files = self.library.files().unwrap();
        let file = files.iter().find(|file| file.path == relative(path));
        file.unwrap().picture
    }

    /// The paths of the pictures found, in order.
    fn run(&self, index: &Index, text: &str) -> Vec<String> {
        let found = index.search(text, &context()).unwrap_or_else(|problems| {
            panic!("{text:?}: {problems:?}");
        });
        found
            .into_iter()
            .map(|id| {
                let file = index.files(id).next().unwrap();
                let file = file.strip_prefix(self.dir.path().join("Pictures")).unwrap();
                file.to_string_lossy().replace('\\', "/")
            })
            .collect()
    }

    fn count(&self, index: &Index, text: &str) -> usize {
        index.search(text, &context()).unwrap().len()
    }

    /// What `text` finds, by name.
    fn find(&self, index: &Index, text: &str) -> Vec<String> {
        let mut found = self.run(index, text);
        found.sort();
        found
    }

    fn check(&self, index: &Index, cases: &[(&str, &[&str])]) {
        for &(text, expected) in cases {
            assert_eq!(self.find(index, text), expected, "{text:?}");
        }
    }
}

fn context() -> Context {
    Context {
        now: NOW,
        zone: TimeZone::UTC,
        seed: 7,
    }
}

fn problems(index: &Index, text: &str) -> Vec<(String, String)> {
    let problems: Vec<Problem> = index.search(text, &context()).unwrap_err();
    problems
        .into_iter()
        .map(|problem| (text[problem.span].to_owned(), problem.message))
        .collect()
}

/// Four pictures that differ in their tags.
fn tagged(label: &str) -> Fixture {
    let make = |path, tags| Make {
        path,
        tags,
        ..Make::default()
    };
    Fixture::new(
        label,
        &[
            make("a.png", "cat_ears long_hair blue_hair hat"),
            make("b.png", "dog_ears long_hair red_eyes"),
            make("c.png", "cat_ears dog_ears character/saber_(fate)"),
            make("d.png", ""),
        ],
    )
}

#[test]
fn tags_are_joined_excluded_and_chosen_between() {
    let fixture = tagged("tags");
    fixture.check(
        &fixture.index(),
        &[
            ("", &["a.png", "b.png", "c.png", "d.png"]),
            ("   ", &["a.png", "b.png", "c.png", "d.png"]),
            ("long_hair", &["a.png", "b.png"]),
            ("Long_Hair", &["a.png", "b.png"]),
            ("long_hair cat_ears", &["a.png"]),
            ("-long_hair", &["c.png", "d.png"]),
            ("long_hair -hat", &["b.png"]),
            ("cat_ears or dog_ears", &["a.png", "b.png", "c.png"]),
            ("cat_ears OR dog_ears", &["a.png", "b.png", "c.png"]),
            ("~cat_ears ~dog_ears", &["a.png", "b.png", "c.png"]),
            ("~cat_ears ~dog_ears long_hair", &["a.png", "b.png"]),
            ("~hat", &["a.png"]),
            // A space binds more tightly than `or`.
            ("cat_ears hat or red_eyes", &["a.png", "b.png"]),
            ("(cat_ears or dog_ears) -hat", &["b.png", "c.png"]),
            ("( cat_ears or dog_ears ) -hat", &["b.png", "c.png"]),
            ("cat_ears (hat or dog_ears)", &["a.png", "c.png"]),
            ("-(cat_ears long_hair)", &["b.png", "c.png", "d.png"]),
            ("-(cat_ears or dog_ears)", &["d.png"]),
            ("-(-hat)", &["a.png"]),
            (
                "((hat or red_eyes) long_hair) or (dog_ears cat_ears)",
                &["a.png", "b.png", "c.png"],
            ),
        ],
    );
}

#[test]
fn parentheses_that_belong_to_a_tag_do_not_group() {
    let make = |path, tags| Make {
        path,
        tags,
        ..Make::default()
    };
    let fixture = Fixture::new(
        "parentheses",
        &[
            make("a.png", "saber_(fate) :)"),
            make("b.png", "(o)_(o)"),
            make("c.png", "rin"),
        ],
    );
    fixture.check(
        &fixture.index(),
        &[
            ("saber_(fate)", &["a.png"]),
            ("-saber_(fate)", &["b.png", "c.png"]),
            ("(saber_(fate) or rin)", &["a.png", "c.png"]),
            ("(rin or saber_(fate))", &["a.png", "c.png"]),
            ("((rin or saber_(fate)))", &["a.png", "c.png"]),
            (":)", &["a.png"]),
            ("(:) or rin)", &["a.png", "c.png"]),
            ("(rin or :))", &["a.png", "c.png"]),
            ("(o)_(o)", &["b.png"]),
            ("((o)_(o) or rin)", &["b.png", "c.png"]),
            ("*_(fate)", &["a.png"]),
        ],
    );
}

#[test]
fn a_wildcard_matches_any_run_of_characters() {
    let fixture = tagged("wildcards");
    fixture.check(
        &fixture.index(),
        &[
            ("*_ears", &["a.png", "b.png", "c.png"]),
            ("*_hair", &["a.png", "b.png"]),
            ("cat*", &["a.png", "c.png"]),
            ("*a*e*", &["a.png", "c.png"]),
            ("-*_ears", &["d.png"]),
            ("*", &["a.png", "b.png", "c.png"]),
        ],
    );
    assert!(glob("a*b*c", "aXbYc"));
    assert!(glob("*ab*ab*", "abab"));
    assert!(!glob("*ab*ab*", "aab"));
    assert!(!glob("ab*ba", "aba"));
    assert!(glob("*", ""));
}

#[test]
fn aliases_are_followed_and_implied_tags_match() {
    let mut fixture = tagged("aliases");
    let saber = fixture.tag("saber_(fate)");
    let hat = fixture.tag("hat");
    fixture
        .library
        .edit(|edit| {
            let fate = edit.tag_for("fate", Category::Series)?;
            let franchise = edit.tag_for("type-moon", Category::Series)?;
            edit.add_implication(saber, fate)?;
            edit.add_implication(fate, franchise)?;
            edit.add_alias("artoria", saber)?;
            edit.add_alias("cap", hat)
        })
        .unwrap();
    let index = fixture.index();
    fixture.check(
        &index,
        &[
            ("artoria", &["c.png"]),
            ("-cap", &["b.png", "c.png", "d.png"]),
            ("fate", &["c.png"]),
            ("type-moon", &["c.png"]),
            ("type*", &["c.png"]),
            // Counted with the tags given.
            ("copytags:2", &["c.png"]),
            ("tagcount:5", &["c.png"]),
            ("chartags:1", &["c.png"]),
        ],
    );
}

#[test]
fn pictures_are_found_by_how_many_tags_they_have() {
    let make = |path, tags| Make {
        path,
        tags,
        ..Make::default()
    };
    let fixture = Fixture::new(
        "counts",
        &[
            make(
                "a.png",
                "one two character/rin series/show artist/me meta/big",
            ),
            make("b.png", "one"),
            make("c.png", ""),
        ],
    );
    fixture.check(
        &fixture.index(),
        &[
            ("tagcount:0", &["c.png"]),
            ("tagcount:6", &["a.png"]),
            ("tagcount:<2", &["b.png", "c.png"]),
            ("tagcount:1..6", &["a.png", "b.png"]),
            ("-tagcount:0", &["a.png", "b.png"]),
            ("gentags:2", &["a.png"]),
            ("gentags:>0", &["a.png", "b.png"]),
            ("chartags:1", &["a.png"]),
            ("copytags:1", &["a.png"]),
            ("arttags:1", &["a.png"]),
            ("arttags:0", &["b.png", "c.png"]),
            ("metatags:>=1", &["a.png"]),
        ],
    );
}

#[test]
fn ratings_stars_and_favourites() {
    let make = |path, rating, stars, favorite| Make {
        path,
        rating,
        stars,
        favorite,
        ..Make::default()
    };
    let fixture = Fixture::new(
        "marks",
        &[
            make("g.png", Some(Rating::General), 5, true),
            make("s.png", Some(Rating::Sensitive), 4, false),
            make("q.png", Some(Rating::Questionable), 1, false),
            make("e.png", Some(Rating::Explicit), 0, false),
            make("n.png", None, 0, false),
        ],
    );
    fixture.check(
        &fixture.index(),
        &[
            ("rating:g", &["g.png"]),
            ("rating:q,e", &["e.png", "q.png"]),
            ("rating:explicit", &["e.png"]),
            ("-rating:e", &["g.png", "n.png", "q.png", "s.png"]),
            ("-rating:g,s,q,e", &["n.png"]),
            ("is:sfw", &["g.png", "s.png"]),
            ("is:nsfw", &["e.png", "q.png"]),
            ("is:favorite", &["g.png"]),
            ("IS:Favourite", &["g.png"]),
            ("stars:>=4", &["g.png", "s.png"]),
            ("stars:0", &["e.png", "n.png"]),
            ("stars:1,5", &["g.png", "q.png"]),
        ],
    );
}

#[test]
fn pictures_are_found_by_size_and_shape() {
    let make = |path, width, height, size| Make {
        path,
        width,
        height,
        size,
        ..Make::default()
    };
    let fixture = Fixture::new(
        "shape",
        &[
            make("wide.png", 1920, 1080, 3 * 1024 * 1024),
            make("near.png", 1366, 768, 2 * 1024 * 1024 + 100_000),
            make("square.png", 500, 500, 2000),
            make("tall.png", 1000, 2000, 500),
        ],
    );
    fixture.check(
        &fixture.index(),
        &[
            ("width:1920", &["wide.png"]),
            ("width:>1000", &["near.png", "wide.png"]),
            ("width:>=1000", &["near.png", "tall.png", "wide.png"]),
            ("width:<1000", &["square.png"]),
            ("width:<=1000", &["square.png", "tall.png"]),
            ("width:..1000", &["square.png", "tall.png"]),
            ("width:1366..", &["near.png", "wide.png"]),
            ("width:500..1366", &["near.png", "square.png", "tall.png"]),
            ("width:1366..500", &["near.png", "square.png", "tall.png"]),
            ("width:500,1920", &["square.png", "wide.png"]),
            ("height:768..1080", &["near.png", "wide.png"]),
            ("-height:>768", &["near.png", "square.png"]),
            // 1920x1080 is 2.07 megapixels, 1000x2000 is 2.
            ("mpixels:2", &["tall.png", "wide.png"]),
            ("mpixels:2.0", &["tall.png"]),
            ("mpixels:2.07", &["wide.png"]),
            ("mpixels:>2", &["wide.png"]),
            ("mpixels:<1", &["square.png"]),
            ("mpixels:0.25", &["square.png"]),
            ("ratio:16:9", &["near.png", "wide.png"]),
            ("ratio:16/9", &["near.png", "wide.png"]),
            ("ratio:1.78", &["near.png", "wide.png"]),
            ("ratio:1:1", &["square.png"]),
            ("ratio:>1", &["near.png", "wide.png"]),
            ("ratio:<1", &["tall.png"]),
            ("ratio:1:2..1:1", &["square.png", "tall.png"]),
            ("filesize:500", &["tall.png"]),
            ("filesize:3mb", &["wide.png"]),
            // All that rounds to what was typed.
            ("filesize:2mb", &["near.png"]),
            ("filesize:2.1mb", &["near.png"]),
            ("filesize:>2mb", &["near.png", "wide.png"]),
            ("filesize:<2kb", &["square.png", "tall.png"]),
            ("filesize:1kb..1M", &["square.png"]),
        ],
    );
}

#[test]
fn pictures_are_found_by_type_and_length() {
    let make = |path, duration| Make {
        path,
        duration,
        ..Make::default()
    };
    let fixture = Fixture::new(
        "types",
        &[
            make("a.jpg", None),
            make("b.png", None),
            make("c.webp", None),
            make("short.gif", Some(400)),
            make("long.gif", Some(12_000)),
            make("still.gif", None),
        ],
    );
    fixture.check(
        &fixture.index(),
        &[
            ("filetype:gif", &["long.gif", "short.gif", "still.gif"]),
            ("filetype:jpeg,webp", &["a.jpg", "c.webp"]),
            ("-filetype:gif,png", &["a.jpg", "c.webp"]),
            ("is:animated", &["long.gif", "short.gif"]),
            ("duration:>1", &["long.gif"]),
            // A still has no length at all.
            ("duration:<1", &["short.gif"]),
            ("duration:400ms", &["short.gif"]),
            ("duration:12", &["long.gif"]),
            ("duration:5..1m", &["long.gif"]),
        ],
    );
}

#[test]
fn pictures_are_found_by_date_and_age() {
    // NOW is noon on 2026-06-15.
    let midnight = NOW - DAY / 2;
    let make = |path, added, modified| Make {
        path,
        added,
        modified,
        ..Make::default()
    };
    let fixture = Fixture::new(
        "dates",
        &[
            make("today.png", NOW - 3600, midnight),
            make("yesterday.png", NOW - DAY, midnight - 1),
            make("may.png", NOW - 30 * DAY, NOW - 30 * DAY),
            make("old.png", NOW - 800 * DAY, NOW - 800 * DAY),
        ],
    );
    let index = fixture.index();
    fixture.check(
        &index,
        &[
            ("date:2026-06-15", &["today.png"]),
            ("date:2026-06-14", &["yesterday.png"]),
            ("date:2026/6/14", &["yesterday.png"]),
            ("date:2026-06", &["today.png", "yesterday.png"]),
            ("date:2026", &["may.png", "today.png", "yesterday.png"]),
            ("date:<2026", &["old.png"]),
            ("date:<=2026-05", &["may.png", "old.png"]),
            ("date:>2026-06-14", &["today.png"]),
            ("date:>=2026-06-14", &["today.png", "yesterday.png"]),
            ("date:2026-05-01..2026-06-14", &["may.png", "yesterday.png"]),
            ("added:2026-06-15", &["today.png"]),
            ("added:..2025", &["old.png"]),
            ("age:<1d", &["today.png"]),
            ("age:1d", &["yesterday.png"]),
            ("age:<2days", &["today.png", "yesterday.png"]),
            ("age:>1w", &["may.png", "old.png"]),
            ("age:1mo", &["may.png"]),
            ("age:>2y", &["old.png"]),
            ("age:2h..1w", &["yesterday.png"]),
            ("age:30mi..2h", &["today.png"]),
        ],
    );

    // The same moments are other days further east.
    let east = Context {
        zone: TimeZone::fixed(Offset::constant(9)),
        ..context()
    };
    let found = index.search("date:2026-06-15", &east).unwrap();
    assert_eq!(found.len(), 2);
}

#[test]
fn pictures_are_found_by_name_and_folder() {
    let make = |path| Make {
        path,
        ..Make::default()
    };
    let fixture = Fixture::new(
        "names",
        &[
            make("Holiday 01.JPG"),
            make("Wallpapers/Sky/blue.png"),
            make("Wallpapers/sea.png"),
            make("old/wallpaper.gif"),
        ],
    );
    fixture.check(
        &fixture.index(),
        &[
            ("name:blue", &["Wallpapers/Sky/blue.png"]),
            ("name:wall", &["old/wallpaper.gif"]),
            (
                "name:*.png",
                &["Wallpapers/Sky/blue.png", "Wallpapers/sea.png"],
            ),
            ("name:s*", &["Wallpapers/sea.png"]),
            ("name:\"holiday 01\"", &["Holiday 01.JPG"]),
            ("-name:\"y 0\" name:*.jpg", &[]),
            (
                "folder:wallpapers",
                &["Wallpapers/Sky/blue.png", "Wallpapers/sea.png"],
            ),
            ("folder:wallpapers/sky", &["Wallpapers/Sky/blue.png"]),
            ("folder:wallpapers\\sky", &["Wallpapers/Sky/blue.png"]),
            ("folder:/sky/", &["Wallpapers/Sky/blue.png"]),
            // From the added folder down, and nothing above it, where the
            // test's own folder is.
            ("folder:/pictures/old/", &["old/wallpaper.gif"]),
            ("folder:booru-manager", &[]),
            ("folder:pic*/old", &["old/wallpaper.gif"]),
            ("folder:\"pictures/old\"", &["old/wallpaper.gif"]),
            (
                "(folder:old or name:sea)",
                &["Wallpapers/sea.png", "old/wallpaper.gif"],
            ),
            ("(name:\"a(\" or name:sea)", &["Wallpapers/sea.png"]),
        ],
    );
}

#[test]
fn results_come_in_the_order_asked_for() {
    let fixture = Fixture::new(
        "orders",
        &[
            Make {
                path: "b.png",
                width: 300,
                height: 100,
                size: 20,
                added: NOW - 3,
                modified: NOW - 1,
                tags: "one",
                stars: 1,
                ..Make::default()
            },
            Make {
                path: "A.gif",
                width: 100,
                height: 400,
                size: 30,
                duration: Some(2000),
                added: NOW - 2,
                modified: NOW - 3,
                tags: "one two three",
                stars: 3,
                ..Make::default()
            },
            Make {
                path: "c.gif",
                width: 200,
                height: 200,
                size: 10,
                duration: Some(1000),
                added: NOW - 1,
                modified: NOW - 2,
                tags: "one two",
                stars: 2,
                ..Make::default()
            },
        ],
    );
    let index = fixture.index();
    let (a, b, c) = ("A.gif", "b.png", "c.gif");
    for (order, expected) in [
        ("", [c, a, b]),
        ("order:added", [c, a, b]),
        ("order:added_asc", [b, a, c]),
        ("order:date", [b, c, a]),
        ("order:name", [a, b, c]),
        ("order:name_desc", [c, b, a]),
        ("order:filesize", [a, b, c]),
        ("order:filesize_asc", [c, b, a]),
        ("order:width", [b, c, a]),
        ("order:height", [a, c, b]),
        ("order:mpixels", [c, a, b]),
        ("order:landscape", [b, c, a]),
        ("order:portrait", [a, c, b]),
        ("order:tagcount", [a, c, b]),
        // A still has no length, so it comes last both ways.
        ("order:duration", [a, c, b]),
        ("order:duration_asc", [c, a, b]),
        ("order:stars", [a, c, b]),
        ("order:stars_asc", [b, c, a]),
    ] {
        assert_eq!(fixture.run(&index, order), expected, "{order:?}");
    }
    // Picks within the results, from anywhere in the search.
    assert_eq!(fixture.run(&index, "order:name two"), [a, c]);
    assert_eq!(
        fixture.run(&index, "(two order:name) or tagcount:1"),
        [a, b, c]
    );
    // Equal values come newest first.
    assert_eq!(fixture.run(&index, "one order:tagcount_asc"), [b, c, a]);

    let random = fixture.run(&index, "order:random");
    assert_eq!(fixture.run(&index, "order:random"), random);
    let mut orders = std::collections::HashSet::new();
    for seed in 0..40 {
        let context = Context { seed, ..context() };
        orders.insert(index.search("order:random", &context).unwrap());
    }
    assert_eq!(orders.len(), 6);
}

#[test]
fn every_mistake_is_reported_where_it_is() {
    let fixture = tagged("mistakes");
    let index = fixture.index();
    for (text, at, says) in [
        ("catears", "catears", "no tag called `catears`"),
        ("hat -cat", "-cat", "no tag called `cat`"),
        (
            "widht:100",
            "widht:100",
            "no tag or filter called `widht:100`",
        ),
        ("*_tail", "*_tail", "no tag matches `*_tail`"),
        ("width:big", "width:big", "`big` is not a number"),
        ("width:", "width:", "needs a value"),
        ("width:1.5", "width:1.5", "not a whole number"),
        ("width:..", "width:..", "needs a number"),
        ("width:>-1", "width:>-1", "not a number"),
        ("rating:x", "rating:x", "`x` is not one of g, s, q and e"),
        ("is:cute", "is:cute", "not one of sfw"),
        (
            "filetype:bmp",
            "filetype:bmp",
            "jpg, png, webp, gif, mp4 and webm",
        ),
        ("filesize:2tb", "filesize:2tb", "`tb` is not a unit"),
        ("ratio:1:0", "ratio:1:0", "divides by zero"),
        ("date:yesterday", "date:yesterday", "not a date"),
        ("date:2026-13-01", "date:2026-13-01", "not a date"),
        ("date:2026-02-30", "date:2026-02-30", "not a date"),
        ("age:5", "age:5", "needs a unit"),
        ("age:5m", "age:5m", "needs a unit"),
        ("order:score", "order:score", "no order called `score`"),
        ("-order:name", "-order:name", "cannot be turned round"),
        ("-(hat order:name)", "order:name", "cannot be turned round"),
        ("order:name order:date", "order:date", "only one"),
        ("name:\"open", "name:\"open", "never closed"),
        ("(hat", "(hat", "never closed"),
        ("hat)", ")", "no `(`"),
        ("()", "()", "nothing inside"),
        ("order:name ()", "()", "nothing inside"),
        ("(width:x)", "width:x", "not a number"),
        ("hat or", "or", "nothing comes after"),
        ("or hat", "or", "nothing comes before"),
        ("hat -", "-", "nothing follows"),
    ] {
        let found = problems(&index, text);
        assert_eq!(found.len(), 1, "{text:?}: {found:?}");
        assert_eq!(found[0].0, at, "{text:?}");
        assert!(found[0].1.contains(says), "{text:?}: {}", found[0].1);
    }

    let all = problems(&index, "nope width:x (hat");
    let at: Vec<&str> = all.iter().map(|(at, _)| at.as_str()).collect();
    assert_eq!(at, ["nope", "width:x", "(hat"]);
}

#[test]
fn odd_input_is_reported_rather_than_crashing() {
    let fixture = tagged("odd");
    let index = fixture.index();
    let deep = "(".repeat(100_000);
    for text in [
        deep.as_str(),
        "((((",
        "))))",
        "-)",
        "~(",
        "- ( )",
        "or or or",
        "-or",
        ":",
        "é)",
        "(é",
        "name:\"",
        "width:999999999999999999999",
        "age:999999999999999y",
        "date:99999",
        "filesize:..",
    ] {
        let _ = index.search(text, &context());
    }
}

#[test]
fn a_picture_needs_a_file_to_be_found_and_is_found_once() {
    let mut fixture = tagged("files");
    let folder = fixture.folder;
    let a = fixture.id("a.png");
    let elsewhere = fixture.dir.path().join("Copies");
    fixture
        .library
        .edit(|edit| {
            let copies = edit.add_folder(&elsewhere)?;
            edit.record_file(copies, &relative("twin.png"), a, 1)?;
            edit.set_missing(folder, &relative("b.png"), true)
        })
        .unwrap();
    let index = fixture.index();
    assert_eq!(index.len(), 3);
    for text in ["hat", "name:a", "name:twin", "folder:copies"] {
        assert_eq!(index.search(text, &context()).unwrap(), [a], "{text}");
    }
    assert_eq!(index.search("red_eyes", &context()).unwrap(), []);
    assert_eq!(index.search("-hat", &context()).unwrap().len(), 2);
}

/// Four pictures: two that one tagger looked at, one that another did, and one
/// that none has.
fn looked_at(label: &str) -> Fixture {
    let make = |path, added, tags| Make {
        path,
        added: NOW - added * DAY,
        tags,
        ..Make::default()
    };
    let mut fixture = Fixture::new(
        label,
        &[
            make("a.png", 4, "hat"),
            make("b.png", 3, ""),
            make("c.png", 2, ""),
            make("d.png", 1, "hat"),
        ],
    );
    // How many of each only just passed: two, none and one.
    let sure = 0.9;
    let barely = 0.55;
    fixture.look(
        "a.png",
        "WD EVA02 canary",
        &[("sky", barely), ("tree", barely), ("sea", sure)],
        3 * DAY,
    );
    fixture.look("b.png", "WD EVA02 canary", &[("sky", sure)], 60);
    fixture.look("c.png", "PixAI Tagger 1.0", &[("tree", barely)], 40 * DAY);
    fixture
}

#[test]
fn pictures_are_found_by_the_tagger_that_looked_at_them() {
    let fixture = looked_at("taggers");
    let index = fixture.index();
    let (a, b, c, d) = ("a.png", "b.png", "c.png", "d.png");
    fixture.check(
        &index,
        &[
            ("tagger:none", &[d]),
            ("tagger:any", &[a, b, c]),
            ("-tagger:none", &[a, b, c]),
            ("-tagger:any", &[d]),
            // By name, in any case, with `_` for its spaces.
            ("tagger:wd_eva02_canary", &[a, b]),
            ("tagger:PixAI_Tagger_1.0", &[c]),
            ("tagger:pixai*", &[c]),
            ("tagger:*canary", &[a, b]),
            ("tagger:*a*", &[a, b, c]),
            ("-tagger:wd*", &[c, d]),
            ("tagger:pixai* or tagger:none", &[c, d]),
            ("~tagger:pixai* ~tagger:none", &[c, d]),
            ("(tagger:wd* or tagger:none) hat", &[a, d]),
            ("-(tagger:wd* or tagger:none)", &[c]),
            ("(tagger:pixai*)", &[c]),
        ],
    );
}

#[test]
fn pictures_are_found_by_when_they_were_tagged() {
    let fixture = looked_at("tagged");
    let index = fixture.index();
    let (a, b, c, d) = ("a.png", "b.png", "c.png", "d.png");
    fixture.check(
        &index,
        &[
            // Not the one that was added a day ago: it was never tagged.
            ("tagged:<2d", &[b]),
            ("tagged:<1w", &[a, b]),
            ("tagged:>1mo", &[c]),
            ("tagged:3d", &[a]),
            ("tagged:1d..5d", &[a]),
            // As with `age:`, the two are apart.
            ("age:<2d", &[d]),
            ("-tagged:<1w", &[c, d]),
            ("tagged:<2d or tagged:>1mo", &[b, c]),
            ("(tagged:<1w or tagger:none) -hat", &[b]),
        ],
    );
    let order = |text| fixture.run(&index, text);
    // The one no tagger has looked at comes last either way.
    assert_eq!(order("order:tagged"), [b, a, c, d]);
    assert_eq!(order("order:tagged_desc"), [b, a, c, d]);
    assert_eq!(order("order:tagged_asc"), [c, a, b, d]);
    assert_eq!(order("tagger:wd* order:tagged_asc"), [a, b]);
}

#[test]
fn pictures_are_found_by_how_many_tags_only_just_passed() {
    let fixture = looked_at("unsure");
    let index = fixture.index();
    let (a, b, c, d) = ("a.png", "b.png", "c.png", "d.png");
    fixture.check(
        &index,
        &[
            ("unsure:>0", &[a, c]),
            ("unsure:>1", &[a]),
            ("unsure:1", &[c]),
            ("unsure:1..2", &[a, c]),
            // None did, of one that was never tagged.
            ("unsure:0", &[b, d]),
            ("-unsure:>0", &[b, d]),
            ("unsure:0 tagger:any", &[b]),
            ("unsure:>1 or tagger:none", &[a, d]),
            ("(unsure:>0 or hat) -tagger:pixai*", &[a, d]),
        ],
    );
}

#[test]
fn mistakes_about_taggers_are_reported_where_they_are() {
    let fixture = looked_at("tagger-mistakes");
    let index = fixture.index();
    for (text, at, says) in [
        (
            "tagger:joytag",
            "tagger:joytag",
            "no tagger called `joytag` has tagged anything here",
        ),
        ("tagger:wd", "tagger:wd", "no tagger called `wd`"),
        (
            "hat -tagger:joy*",
            "-tagger:joy*",
            "no tagger matching `joy*`",
        ),
        ("tagger:", "tagger:", "needs a value"),
        ("tagged:", "tagged:", "needs a value"),
        ("tagged:2", "tagged:2", "needs a unit"),
        ("tagged:today", "tagged:today", "needs a unit"),
        ("unsure:many", "unsure:many", "not a number"),
        ("unsure:1.5", "unsure:1.5", "not a whole number"),
        ("order:unsure", "order:unsure", "no order called"),
    ] {
        let found = problems(&index, text);
        assert_eq!(found.len(), 1, "{text:?}: {found:?}");
        assert_eq!(found[0].0, at, "{text:?}");
        assert!(found[0].1.contains(says), "{text:?}: {}", found[0].1);
    }
}

#[test]
fn what_taggers_do_updates_the_index_without_building_it_again() {
    let mut fixture = looked_at("tagger-updates");
    let mut index = fixture.index();
    let up_to_date = |fixture: &Fixture, index: &Index| {
        let fresh = fixture.index();
        for text in [
            "tagger:any",
            "tagger:none",
            "tagged:<1w",
            "unsure:>0",
            "unsure:>1",
            "order:tagged",
        ] {
            assert_eq!(
                index.search(text, &context()),
                fresh.search(text, &context()),
                "{text:?}"
            );
        }
        assert_eq!(index.vocabulary().taggers, fresh.vocabulary().taggers);
    };
    let named = |index: &Index| index.vocabulary().taggers;
    let count = |name: &str, count| (name.to_owned(), count);
    assert_eq!(
        named(&index),
        [count("wd_eva02_canary", 2), count("pixai_tagger_1.0", 1)]
    );

    // A tagger that had looked at nothing yet, on a picture no other had and
    // on one that another had.
    assert!(index.search("tagger:joytag", &context()).is_err());
    let d = fixture.look("d.png", "JoyTag", &[("sea", 0.55)], 0);
    let a = fixture.look("a.png", "JoyTag", &[("sea", 0.9)], 0);
    index.refresh(&fixture.library, &[d, a]).unwrap();
    up_to_date(&fixture, &index);
    assert_eq!(fixture.find(&index, "tagger:joytag"), ["a.png", "d.png"]);
    assert_eq!(fixture.find(&index, "unsure:>0"), ["c.png", "d.png"]);
    assert_eq!(
        named(&index),
        [
            count("joytag", 2),
            count("pixai_tagger_1.0", 1),
            count("wd_eva02_canary", 1)
        ]
    );

    // A hand says a tag that only just passed is right: it is no longer the
    // tagger's to be unsure of.
    let sea = fixture.tag("sea");
    let tree = fixture.tag("tree");
    let c = fixture.id("c.png");
    fixture
        .library
        .edit(|edit| {
            edit.add_tag(d, sea, &Source::Hand, 1.0)?;
            edit.remove_tag(c, tree)
        })
        .unwrap();
    index.refresh(&fixture.library, &[c, d]).unwrap();
    up_to_date(&fixture, &index);
    assert_eq!(fixture.find(&index, "unsure:>0"), [""; 0]);

    // Taken off again.
    fixture
        .library
        .edit(|edit| edit.remove_automatic(Some(&[a, d]), true))
        .unwrap();
    index.refresh(&fixture.library, &[a, d]).unwrap();
    up_to_date(&fixture, &index);
    assert_eq!(fixture.find(&index, "tagger:none"), ["a.png", "d.png"]);
    assert_eq!(
        named(&index),
        [count("pixai_tagger_1.0", 1), count("wd_eva02_canary", 1)]
    );
    // It has looked before, so it is no mistake to ask.
    assert_eq!(fixture.find(&index, "tagger:joytag"), [""; 0]);
}

/// Searches that between them look at everything the index holds.
const EVERYTHING: [&str; 24] = [
    "",
    "cat_ears",
    "dog_ears",
    "hat",
    "long_hair",
    "*_ears",
    "tagcount:0",
    "tagcount:4",
    "gentags:>2",
    "chartags:1",
    "copytags:1",
    "rating:e",
    "stars:>2",
    "is:favorite",
    "width:>1000",
    "name:new",
    "name:moved",
    "folder:elsewhere",
    "date:2026",
    "order:name",
    "order:tagcount",
    "order:date",
    "order:width",
    "order:stars",
];

fn assert_up_to_date(fixture: &Fixture, index: &Index) {
    let fresh = fixture.index();
    assert_eq!(index.len(), fresh.len());
    for text in EVERYTHING {
        assert_eq!(
            index.search(text, &context()),
            fresh.search(text, &context()),
            "{text:?}"
        );
    }
}

#[test]
fn edits_update_the_index_without_building_it_again() {
    let mut fixture = tagged("updates");
    let mut index = fixture.index();
    assert_up_to_date(&fixture, &index);
    let (a, b, d) = (
        fixture.id("a.png"),
        fixture.id("b.png"),
        fixture.id("d.png"),
    );
    let hat = fixture.tag("hat");

    // Tags, one of them new, and marks.
    fixture
        .library
        .edit(|edit| {
            edit.remove_tag(a, hat)?;
            edit.add_tag(d, hat, &Source::Hand, 1.0)?;
            edit.add_tag(b, hat, &Source::Hand, 1.0)?;
            let new = edit.tag_for("brand_new", Category::Character)?;
            edit.add_tag(d, new, &Source::Hand, 1.0)?;
            edit.set_rating(b, Some(Rating::Explicit), &Source::Hand)?;
            edit.set_stars(a, 5)?;
            edit.set_favorite(d, true)
        })
        .unwrap();
    index.refresh(&fixture.library, &[d, a, b, d]).unwrap();
    assert_up_to_date(&fixture, &index);
    assert_eq!(fixture.find(&index, "hat"), ["b.png", "d.png"]);
    assert_eq!(fixture.find(&index, "brand_new chartags:1"), ["d.png"]);

    // A new picture.
    let new = fixture.add(&Make {
        path: "new.png",
        tags: "cat_ears hat",
        width: 4000,
        ..Make::default()
    });
    index.refresh(&fixture.library, &[new]).unwrap();
    assert_up_to_date(&fixture, &index);

    // Aliases, implications and categories.
    let cat = fixture.tag("cat_ears");
    fixture
        .library
        .edit(|edit| {
            let ears = edit.tag_for("animal_ears", Category::General)?;
            edit.add_implication(cat, ears)?;
            edit.add_alias("neko", cat)?;
            edit.set_category(hat, Category::Series)?;
            Ok(())
        })
        .unwrap();
    index.refresh_tags(&fixture.library).unwrap();
    assert_up_to_date(&fixture, &index);
    assert_eq!(
        fixture.find(&index, "neko animal_ears copytags:1"),
        ["new.png"]
    );
    fixture
        .library
        .edit(|edit| {
            let ears = edit.tag_for("animal_ears", Category::General)?;
            edit.remove_implication(cat, ears)?;
            edit.remove_alias("neko")
        })
        .unwrap();
    index.refresh_tags(&fixture.library).unwrap();
    assert_up_to_date(&fixture, &index);
    assert!(index.search("neko", &context()).is_err());
    assert_eq!(fixture.find(&index, "animal_ears"), [""; 0]);

    // Files renamed, gone, and in another folder.
    let folder = fixture.folder;
    let elsewhere = fixture.dir.path().join("Elsewhere");
    fixture
        .library
        .edit(|edit| {
            edit.forget_file(folder, &relative("a.png"))?;
            edit.record_file(folder, &relative("moved.png"), a, 5)?;
            edit.set_missing(folder, &relative("b.png"), true)
        })
        .unwrap();
    index.refresh(&fixture.library, &[a, b]).unwrap();
    assert_up_to_date(&fixture, &index);

    fixture
        .library
        .edit(|edit| edit.move_folder(folder, &elsewhere))
        .unwrap();
    index.refresh_files(&fixture.library).unwrap();
    assert_eq!(fixture.count(&index, "folder:elsewhere"), 4);
    assert_up_to_date(&fixture, &index);

    fixture
        .library
        .edit(|edit| edit.remove_folder(folder))
        .unwrap();
    index.refresh_files(&fixture.library).unwrap();
    assert_eq!(index.len(), 0);
    assert_up_to_date(&fixture, &index);
}

#[test]
fn an_empty_library_finds_nothing() {
    let fixture = Fixture::new("empty", &[]);
    let index = fixture.index();
    assert_eq!(index.len(), 0);
    for text in ["", "-rating:e", "order:name", "tagcount:0 or width:>1"] {
        assert_eq!(index.search(text, &context()).unwrap(), [], "{text}");
    }
}

/// The common tags of what `text` finds, as `name count`.
fn common(index: &Index, text: &str) -> Vec<String> {
    let found = index.search(text, &context()).unwrap();
    index
        .common_tags(found.into_iter())
        .iter()
        .map(|tag| format!("{} {}", tag.name, tag.count))
        .collect()
}

#[test]
fn common_tags_are_counted_among_what_was_found() {
    let make = |path, tags| Make {
        path,
        tags,
        ..Make::default()
    };
    let mut fixture = Fixture::new(
        "common",
        &[
            make("a.png", "cat_ears animal_ears solo artist/someone"),
            make("b.png", "cat_ears solo"),
            make("c.png", "dog meta/sketch"),
        ],
    );
    let (ears, animal) = (fixture.tag("cat_ears"), fixture.tag("animal_ears"));
    fixture
        .library
        .edit(|edit| edit.add_implication(ears, animal))
        .unwrap();
    let index = fixture.index();

    // By category, then by count, then by name. An implied tag counts once for
    // a picture that was also given it.
    assert_eq!(
        common(&index, ""),
        [
            "someone 1",
            "animal_ears 2",
            "cat_ears 2",
            "solo 2",
            "dog 1",
            "sketch 1",
        ]
    );
    assert_eq!(common(&index, "dog"), ["dog 1", "sketch 1"]);
    assert_eq!(common(&index, "dog cat_ears"), Vec::<String>::new());
}

#[test]
fn only_the_most_common_of_a_category_are_listed() {
    let names: Vec<(String, u32)> = (0..50).map(|n| (format!("tag{n:02}"), n % 7)).collect();
    let tags = names
        .iter()
        .map(|(name, count)| (name.as_str(), Category::General, *count));
    let common = most_common(tags);
    assert_eq!(common.len(), 30);
    assert_eq!((common[0].name.as_str(), common[0].count), ("tag06", 6));
    assert!(common.windows(2).all(|pair| pair[0].count >= pair[1].count));
    assert!(common.iter().all(|tag| tag.count > 0));
}

#[test]
fn a_tag_is_added_to_a_search_or_left_out() {
    let known = |word: &str| ["saber_(fate)", ":)", "a", "b", "c"].contains(&word);
    let add = |text, name| with_term(text, name, false, &known);
    let exclude = |text, name| with_term(text, name, true, &known);
    assert_eq!(add("", "a"), "a");
    assert_eq!(exclude("", "a"), "-a");
    assert_eq!(add("  b  ", "a"), "b a");
    assert_eq!(exclude("b rating:g", "a"), "b rating:g -a");
    // Already asked for.
    assert_eq!(add("A b", "a"), "A b");
    assert_eq!(exclude("b -a", "a"), "b -a");
    // Asked for the opposite.
    assert_eq!(add("-a b", "a"), "b a");
    assert_eq!(exclude("a b a", "a"), "b -a");
    // `order:` stays at the end.
    assert_eq!(add("order:name b", "a"), "b a order:name");
    assert_eq!(add("order:name", "a"), "a order:name");
    // Choices are put in parentheses, so that it applies to all of them.
    assert_eq!(add("a or b order:date", "c"), "(a or b) c order:date");
    assert_eq!(exclude("a or b", "a"), "(a or b) -a");
    // Inside parentheses is not asked of every picture.
    assert_eq!(add("(a or b) c", "a"), "(a or b) c a");
    assert_eq!(add("(a or b) c", "c"), "(a or b) c");
    assert_eq!(add("-(a b)", "a"), "-(a b) a");
    assert_eq!(add("~a ~b", "a"), "~a ~b a");
    assert_eq!(add("saber_(fate)", ":)"), "saber_(fate) :)");
    assert_eq!(add("saber_(fate) or a", "b"), "(saber_(fate) or a) b");
}

#[test]
fn several_tags_are_added_to_a_search_at_once() {
    let known = |word: &str| ["saber_(fate)", ":)", "a", "b", "c", "d"].contains(&word);
    let all = |text, added| with_terms(text, added, &known);
    assert_eq!(all("", "a -b"), "a -b");
    assert_eq!(all("a b", ""), "a b");
    // Not twice, and the other way round is switched.
    assert_eq!(all("a -b order:name", "A b c"), "a b c order:name");
    assert_eq!(all("a", "a a"), "a");
    assert_eq!(all("", "a -a"), "-a");
    // Choices stay choices, on either side.
    assert_eq!(all("a or b", "c d"), "(a or b) c d");
    assert_eq!(all("a or b", "c or d"), "(a or b) (c or d)");
    assert_eq!(all("a", "c or d"), "a (c or d)");
    assert_eq!(all("", "c or d"), "c or d");
    assert_eq!(all("~a ~b", "~c ~d"), "~a ~b (~c ~d)");
    assert_eq!(all("a or b", "(c or d)"), "(a or b) (c or d)");
    assert_eq!(all("saber_(fate) or a", ":)"), "(saber_(fate) or a) :)");
    // A new order takes the place of the old one.
    assert_eq!(all("a order:name", "b order:date"), "a b order:date");
    assert_eq!(all("a", "order:date"), "a order:date");
    assert_eq!(all("order:name", "a or b"), "a or b order:name");
}

#[test]
fn what_is_added_narrows_a_search_and_does_not_change_it() {
    let make = |path, tags| Make {
        path,
        tags,
        ..Make::default()
    };
    let fixture = Fixture::new(
        "narrowing",
        &[
            make("1.jpg", "a"),
            make("2.jpg", "b"),
            make("3.jpg", "a c"),
            make("4.jpg", "b d"),
            make("5.jpg", "c d"),
            make("6.jpg", "a b c d"),
            make("7.jpg", ""),
        ],
    );
    let index = Index::build(&fixture.library).unwrap();
    let known = |word: &str| ["a", "b", "c", "d"].contains(&word);
    let searches = ["a or b", "~a ~b", "-a", "(a or b) -c", "a b or d"];
    let added = ["c", "-d", "c or d", "~c ~d", "a -b", "b or -a"];
    for search in searches {
        for more in added {
            let mut both = fixture.run(&index, search);
            let narrow = fixture.run(&index, more);
            both.retain(|file| narrow.contains(file));
            let text = with_terms(search, more, &known);
            // A tag added the other way round replaces the one there.
            let switched = [("-a", "a -b"), ("(a or b) -c", "c")];
            if !switched.contains(&(search, more)) {
                assert_eq!(
                    fixture.run(&index, &text),
                    both,
                    "{search:?} and {more:?} gave {text:?}"
                );
            }
        }
    }
}

#[test]
fn the_index_is_the_same_however_many_threads_read_it() {
    let make = |path, tags| Make {
        path,
        tags,
        ..Make::default()
    };
    let mut fixture = Fixture::new(
        "threads",
        &[
            make("a.jpg", "cat_ears blue_sky solo"),
            make("b.jpg", ""),
            make("c.jpg", "cat_ears"),
            make("d.jpg", "dog_ears solo character:miku"),
            make("e.jpg", "blue_sky"),
            make("f.jpg", ""),
            make("g.jpg", "solo cat_ears dog_ears"),
        ],
    );
    let (cat, dog) = (fixture.tag("cat_ears"), fixture.tag("dog_ears"));
    fixture
        .library
        .edit(|edit| {
            let ears = edit.tag_for("animal_ears", Category::General)?;
            edit.add_implication(cat, ears)?;
            edit.add_implication(dog, ears)
        })
        .unwrap();

    let searches = [
        "",
        "cat_ears",
        "animal_ears",
        "solo -dog_ears",
        "tagcount:0",
        "tagcount:4",
        "gentags:>2",
        "chartags:1",
        "order:tagcount",
    ];
    let one = Index::build_with(&fixture.library, 1).unwrap();
    assert_eq!(
        fixture.find(&one, "animal_ears"),
        ["a.jpg", "c.jpg", "d.jpg", "g.jpg"]
    );
    // More threads than there are pictures, too.
    for threads in [2, 3, 7, 20] {
        let several = Index::build_with(&fixture.library, threads).unwrap();
        assert_eq!(several.vocabulary().tags, one.vocabulary().tags);
        for text in searches {
            assert_eq!(
                fixture.run(&several, text),
                fixture.run(&one, text),
                "{text:?} with {threads} threads"
            );
            let found = several.search(text, &context()).unwrap();
            assert_eq!(
                several.common_tags(found.iter().copied()),
                one.common_tags(found.iter().copied())
            );
        }
    }

    // A library with nothing in it.
    let empty = Fixture::new("threads-empty", &[]);
    let index = Index::build_with(&empty.library, 4).unwrap();
    assert_eq!(index.len(), 0);
}
