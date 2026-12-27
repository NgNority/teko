use super::*;
use crate::library::{Kind, NewPicture, RelativePath};
use crate::testing::TempDir;

/// A library with the pictures in `files`, which are paths inside `folder`.
/// Files with the same contents are one picture.
fn library(at: &Path, folders: &[(&Path, &[(&str, &str)])]) -> Library {
    let mut library = Library::open(&at.join("library.db")).unwrap();
    for (folder, files) in folders {
        for (path, contents) in *files {
            let file = folder.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, contents).unwrap();
            library
                .edit(|edit| {
                    let id = edit.add_folder(folder)?;
                    let picture = edit.add_picture(&NewPicture {
                        hash: crate::library::ContentHash::of(contents.as_bytes()),
                        size: contents.len() as u64,
                        width: 1,
                        height: 1,
                        kind: Kind::Jpeg,
                        duration: None,
                        added: None,
                    })?;
                    let path = RelativePath::new(Path::new(path)).unwrap();
                    edit.record_file(id, &path, picture, 0)?;
                    Ok(())
                })
                .unwrap();
        }
    }
    library
}

fn picture(library: &Library, contents: &str) -> PictureId {
    let hash = crate::library::ContentHash::of(contents.as_bytes());
    library.picture_by_hash(hash).unwrap().unwrap().id
}

/// The tags a picture has with their categories, and its rating.
fn said(library: &Library, contents: &str) -> (Vec<(String, Category)>, Option<Rating>) {
    let id = picture(library, contents);
    let tags = library.tags_of(id).unwrap();
    let tags = tags
        .into_iter()
        .map(|on| (on.tag.name, on.tag.category))
        .collect();
    (tags, library.picture(id).unwrap().unwrap().rating)
}

fn tag(library: &mut Library, contents: &str, name: &str, category: Category) {
    let id = picture(library, contents);
    library
        .edit(|edit| {
            let tag = edit.tag_for(name, category)?;
            edit.add_tag(id, tag, &Source::Hand, 1.0)?;
            Ok(())
        })
        .unwrap();
}

fn take_in(library: &mut Library) -> Imported {
    let found = find(library, &HashSet::new()).unwrap();
    let imported = import(library, &found, |_| {});
    assert!(imported.error.is_none());
    imported
}

fn tagged(name: &str, category: Option<Category>) -> Entry {
    Entry::Tag(name.to_owned(), category)
}

#[test]
fn reads_commas_lines_and_prefixes() {
    let read: Vec<_> = entries(
        "\u{feff}Long Hair, blue_eyes,\r\n\nartist: Some One\nCharacter:miku \\(vocaloid\\)\n\
         copyright:touhou\nmeta:highres\nrating:explicit\nre:zero\n:d\n\\(^o^)/\n",
    )
    .collect();
    assert_eq!(
        read,
        [
            tagged("long_hair", None),
            tagged("blue_eyes", None),
            tagged("some_one", Some(Category::Artist)),
            tagged("miku_(vocaloid)", Some(Category::Character)),
            tagged("touhou", Some(Category::Series)),
            tagged("highres", Some(Category::Meta)),
            Entry::Rating(Rating::Explicit),
            tagged("re:zero", None),
            tagged(":d", None),
            tagged("\\(^o^)/", None),
        ]
    );
    for bad in [
        "-hat",
        "*",
        "width:100",
        "rating:maybe",
        "artist:",
        "or",
        "general:name:x",
    ] {
        assert_eq!(entry(bad), Entry::Unusable, "{bad}");
    }
    assert_eq!(entry(&"a".repeat(MAX_NAME + 1)), Entry::Unusable);
}

#[test]
fn what_is_exported_is_imported_the_same_into_an_empty_library() {
    let dir = TempDir::new("text-round-trip");
    let pictures = dir.path().join("pictures");
    let files = [("a.jpg", "a"), ("sub/b.png", "b"), ("c.gif", "c")];
    let mut first = library(&dir.path().join("first"), &[(&pictures, &files)]);
    for (name, category) in [
        ("1girl", Category::General),
        ("re:zero", Category::Series),
        ("some_artist", Category::Artist),
        ("rem_(re:zero)", Category::Character),
        ("highres", Category::Meta),
        // General tags that would read as something else if written bare.
        ("meta:physics", Category::General),
        ("art:deco", Category::General),
    ] {
        tag(&mut first, "a", name, category);
    }
    tag(&mut first, "b", "solo", Category::General);
    let b = picture(&first, "b");
    first
        .edit(|edit| {
            edit.set_rating(b, Some(Rating::Sensitive), &Source::Hand)?;
            // Implied tags are worked out, not written.
            let solo = edit.tag_for("solo", Category::General)?;
            let implied = edit.tag_for("implied", Category::General)?;
            edit.add_implication(solo, implied)
        })
        .unwrap();

    // Into the pictures' own folder, so each text lands beside its picture.
    let exported = export(&first, None, &pictures, |_, _| {}).unwrap();
    let expected = Exported {
        written: 2,
        ..Exported::default()
    };
    assert_eq!(exported, expected);
    assert!(pictures.join("sub/b.png.txt").is_file());
    assert!(!pictures.join("c.gif.txt").exists());

    let mut second = library(&dir.path().join("second"), &[(&pictures, &files)]);
    let imported = take_in(&mut second);
    assert_eq!((imported.tags, imported.ratings), (8, 1));
    for contents in ["a", "b", "c"] {
        assert_eq!(said(&first, contents), said(&second, contents));
    }
    let a = picture(&second, "a");
    let sources = second.tags_of(a).unwrap();
    assert!(sources.iter().all(|on| on.source == Source::Import));
    // Nothing is left to offer.
    assert_eq!(find(&second, &HashSet::new()).unwrap().pictures(), 0);
}

#[test]
fn the_picture_name_with_txt_added_comes_first_and_duplicates_share() {
    let dir = TempDir::new("text-beside");
    let pictures = dir.path().join("pictures");
    let files = [("a.jpg", "a"), ("b.jpg", "b"), ("copy.jpg", "b")];
    let mut library = library(dir.path(), &[(&pictures, &files)]);
    fs::write(pictures.join("a.jpg.txt"), "full_name").unwrap();
    fs::write(pictures.join("a.txt"), "stem_only").unwrap();
    fs::write(pictures.join("b.TXT"), "from_stem").unwrap();
    fs::write(pictures.join("copy.jpg.txt"), "from_copy, artist:from_stem").unwrap();

    let found = find(&library, &HashSet::new()).unwrap();
    assert_eq!(
        (found.pictures(), found.tags, found.sources.len()),
        (2, 3, 3)
    );
    take_in(&mut library);
    assert_eq!(
        said(&library, "a").0,
        [("full_name".into(), Category::General)]
    );
    // A prefix in either file says what sort the tag is.
    let b = [
        ("from_copy".into(), Category::General),
        ("from_stem".into(), Category::Artist),
    ];
    assert_eq!(said(&library, "b").0, b);
}

#[test]
fn an_import_leaves_alone_what_was_done_by_hand() {
    let dir = TempDir::new("text-hand");
    let pictures = dir.path().join("pictures");
    let mut library = library(dir.path(), &[(&pictures, &[("a.jpg", "a")])]);
    tag(&mut library, "a", "kept", Category::General);
    tag(&mut library, "a", "removed", Category::Artist);
    let a = picture(&library, "a");
    library
        .edit(|edit| {
            let removed = edit.tag_for("removed", Category::General)?;
            edit.remove_tag(a, removed)?;
            let kept = edit.tag_for("kept", Category::General)?;
            edit.add_alias("also_kept", kept)?;
            edit.set_rating(a, Some(Rating::General), &Source::Hand)?;
            Ok(())
        })
        .unwrap();
    let text = "also_kept\nremoved\nrating:e\n";
    fs::write(pictures.join("a.jpg.txt"), text).unwrap();
    assert_eq!(find(&library, &HashSet::new()).unwrap().pictures(), 0);

    fs::write(pictures.join("a.jpg.txt"), format!("{text}new")).unwrap();
    let imported = take_in(&mut library);
    assert_eq!((imported.tags, imported.ratings), (1, 0));
    let (tags, rating) = said(&library, "a");
    let names: Vec<_> = tags.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["kept", "new"]);
    assert_eq!(rating, Some(Rating::General));
}

#[test]
fn declined_and_unreadable_files_are_left_out() {
    let dir = TempDir::new("text-skip");
    let pictures = dir.path().join("pictures");
    let files = [
        ("a.jpg", "a"),
        ("b.jpg", "b"),
        ("c.jpg", "c"),
        ("d.jpg", "d"),
    ];
    let library = library(dir.path(), &[(&pictures, &files)]);
    fs::write(pictures.join("a.jpg.txt"), "one").unwrap();
    fs::write(pictures.join("b.jpg.txt"), [0xff, 0xfe, 0, 1]).unwrap();
    fs::write(pictures.join("c.jpg.txt"), "x,".repeat(MAX_BYTES as usize)).unwrap();
    fs::create_dir(pictures.join("d.jpg.txt")).unwrap();
    let found = find(&library, &HashSet::new()).unwrap();
    assert_eq!(found.sources, [pictures.join("a.jpg.txt")]);
    let declined = found.sources.into_iter().collect();
    assert_eq!(find(&library, &declined).unwrap().pictures(), 0);
}

#[test]
fn an_export_writes_over_nothing_and_keeps_folders_apart() {
    let dir = TempDir::new("text-export");
    let one = dir.path().join("one/pictures");
    let two = dir.path().join("two/Pictures");
    let mut library = library(
        dir.path(),
        &[
            (&one, &[("a.jpg", "a"), ("b.jpg", "b")]),
            (&two, &[("a.jpg", "c")]),
        ],
    );
    for contents in ["a", "b", "c"] {
        tag(&mut library, contents, contents, Category::General);
    }

    let out = dir.path().join("out");
    fs::create_dir_all(out.join("pictures")).unwrap();
    fs::write(out.join("pictures/a.jpg.txt"), "mine").unwrap();
    let exported = export(&library, None, &out, |_, _| {}).unwrap();
    assert_eq!(
        (exported.written, exported.kept, exported.failed),
        (2, 1, 0)
    );
    let text = |file: &str| fs::read_to_string(out.join(file)).unwrap();
    assert_eq!(text("pictures/a.jpg.txt"), "mine");
    assert_eq!(text("pictures/b.jpg.txt"), "b\n");
    assert_eq!(text("Pictures (2)/a.jpg.txt"), "c\n");

    // A selection from one folder is laid out from the chosen folder itself.
    let selected = HashSet::from([one.join("b.jpg")]);
    let out = dir.path().join("selected");
    let mut last = (0, 0);
    let exported = export(&library, Some(&selected), &out, |done, total| {
        last = (done, total);
    });
    assert_eq!((exported.unwrap().written, last), (1, (1, 1)));
    assert_eq!(fs::read_to_string(out.join("b.jpg.txt")).unwrap(), "b\n");
}
