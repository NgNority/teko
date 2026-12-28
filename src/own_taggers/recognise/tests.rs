use std::fs;

use super::super::made_up::onnx;
use super::*;
use crate::autotag::Model;
use crate::testing::TempDir;

const RATED: &str = "tag_id,name,category,count\n1,general,9,1\n2,1girl,0,1\n3,some_one,4,1\n";

/// A folder of files with a model in it that takes `input` and gives
/// `outputs`.
struct Folder(TempDir);

impl Folder {
    fn new(label: &str, input: &[u64], outputs: &[(&str, &[u64])]) -> Self {
        let dir = TempDir::new(&format!("recognise-{label}"));
        let model = onnx(&[("input", input)], outputs);
        fs::write(dir.path().join("model.onnx"), model).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, text: &str) -> &Self {
        fs::write(self.0.path().join(name), text).unwrap();
        self
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn recognise(&self) -> Result<Found, String> {
        recognise(&self.path("model.onnx"))
    }
}

/// What the tagger's process would read of what was found.
#[track_caller]
fn opens(found: &Found) -> Model {
    let dir = TempDir::new(&format!(
        "recognise-opens-{}",
        blake3::hash(format!("{:?}", found.settings).as_bytes()).to_hex()
    ));
    let text: String = found
        .settings
        .iter()
        .map(|(key, value)| format!("{key} = {value}\n"))
        .collect();
    fs::write(dir.path().join(SETTINGS), text).unwrap();
    Model::open(dir.path()).unwrap()
}

fn says<'a>(found: &'a Found, key: &str) -> &'a str {
    found.settings.get(key).map_or("", String::as_str)
}

#[test]
fn a_wd_tagger_is_known_without_a_question() {
    let folder = Folder::new("wd", &[0, 448, 448, 3], &[("output", &[0, 3])]);
    folder.file("selected_tags.csv", RATED);
    let found = folder.recognise().unwrap();
    assert_eq!(found.ask, Ask::default());
    for (key, value) in [
        ("size", "448"),
        ("colors", "bgr"),
        ("mean", "0"),
        ("resize", "bicubic"),
        ("fit", "pad"),
        ("pad", "255 255 255"),
        ("sigmoid", "no"),
        ("threshold", "0.35"),
        ("threshold.character", "0.85"),
    ] {
        assert_eq!(says(&found, key), value, "{key}");
    }
    // The numbers from 0 to 255 go in as they are.
    let std: f32 = says(&found, "std").parse().unwrap();
    assert!((255.0 * std - 1.0).abs() < 1e-6);
    assert_eq!(Path::new(says(&found, "model")), folder.path("model.onnx"));
    opens(&found);
}

#[test]
fn a_tagger_with_a_preprocess_file_is_known_without_a_question() {
    // As deepghs publishes PixAI v0.9.
    let folder = Folder::new(
        "deepghs",
        &[0, 3, 448, 448],
        &[
            ("embedding", &[0, 8]),
            ("logits", &[0, 2]),
            ("prediction", &[0, 2]),
        ],
    );
    folder
        .file(
            "selected_tags.csv",
            "id,tag_id,name,category,count,ips\n0,1,1girl,0,5,[]\n1,2,\"a_(b)\",4,5,\"['c']\"\n",
        )
        .file(
            "preprocess.json",
            r#"{"stages": [
                {"interpolation": "bilinear", "size": [448, 448], "type": "resize"},
                {"type": "to_tensor"},
                {"mean": [0.5, 0.5, 0.5], "std": [0.5, 0.5, 0.5], "type": "normalize"}
            ]}"#,
        )
        .file(
            "thresholds.csv",
            "category,name,threshold\n0,general,0.3\n4,character,0.85\n",
        )
        .file("categories.json", "[]");
    let found = folder.recognise().unwrap();
    assert_eq!(found.ask, Ask::default());
    for (key, value) in [
        ("colors", "rgb"),
        ("mean", "0.5 0.5 0.5"),
        ("std", "0.5 0.5 0.5"),
        ("resize", "bilinear"),
        ("fit", "stretch"),
        ("sigmoid", "no"),
        ("threshold.general", "0.3"),
        ("threshold.character", "0.85"),
    ] {
        assert_eq!(says(&found, key), value, "{key}");
    }
    assert!(!found.settings.contains_key("pad"));
    let model = opens(&found);
    assert_eq!(
        model.needed("1girl", crate::library::Category::General),
        0.3
    );
}

#[test]
fn a_preprocess_file_that_pads_or_crops_says_so_or_is_asked_about() {
    let read = |stages: &str| {
        let json = serde_json::from_str(&format!("{{\"stages\": [{stages}]}}")).unwrap();
        preprocess(&json).unwrap()
    };
    let pad = r#"{"type": "pad_to_size", "size": [512, 512], "background_color": "white"}"#;
    let resize = r#"{"type": "resize", "size": [448, 448]}"#;
    let both = read(&format!("{pad}, {resize}"));
    assert_eq!((both.side, both.fit), (Some(448), Some(Fit::Pad([255; 3]))));
    // Its shorter side to 448, then the middle cut out: the app cannot cut.
    let cut =
        read(r#"{"type": "resize", "size": 448}, {"type": "center_crop", "size": [384, 384]}"#);
    assert_eq!((cut.side, cut.fit), (Some(384), None));
}

#[test]
fn this_apps_own_folder_is_read_as_it_is() {
    let folder = Folder::new("own", &[1, 3, 4, 4], &[("output", &[1, 2])]);
    folder
        .file("names.txt", "one\ntwo\n")
        .file("each.txt", "0.2\n0.3\n")
        .file(
            "tagger.txt",
            "# Mine.\nname = Mine\nmodel = another.onnx\ntags = names.txt\nthresholds = each.txt\n\
         size = 4\ncolors = rgb\nmean = 0\nstd = 1\nresize = bilinear\nfit = stretch\n\
         sigmoid = yes\n",
        );
    let found = folder.recognise().unwrap();
    assert_eq!(found.ask, Ask::default());
    assert!(!found.guess_sigmoid);
    // The file that was picked, whatever the settings name.
    assert_eq!(Path::new(says(&found, "model")), folder.path("model.onnx"));
    assert_eq!(Path::new(says(&found, "tags")), folder.path("names.txt"));
    assert_eq!(says(&found, "version"), "own");
    assert_eq!(opens(&found).name(), "Mine");
}

#[test]
fn only_what_is_unknown_is_asked_with_the_likely_answer() {
    let folder = Folder::new("unknown", &[1, 3, 0, 0], &[("output", &[1, 3])]);
    folder
        .file("names.txt", "a\nb\nc\n")
        .file("limits.txt", "0.1\n0.2\n0.3\n")
        .file("readme.txt", "Not a list.\n");
    let found = folder.recognise().unwrap();
    // The one file of three names is the list, so that is not asked.
    assert_eq!(
        found.ask,
        Ask {
            tags: None,
            colors: true,
            padding: true,
            size: true,
        }
    );
    assert!(found.guess_sigmoid);
    assert_eq!(Path::new(says(&found, "tags")), folder.path("names.txt"));
    for (key, value) in [("size", "448"), ("colors", "rgb"), ("pad", "255 255 255")] {
        assert_eq!(says(&found, key), value, "{key}");
    }

    // Two that could be it: asked, with those of the right length first.
    folder.file("other.txt", "d\ne\nf\n");
    let found = folder.recognise().unwrap();
    let asked = found.ask.tags.unwrap();
    assert_eq!(
        asked,
        [
            folder.path("names.txt"),
            folder.path("other.txt"),
            folder.path("readme.txt"),
        ]
    );
}

#[test]
fn a_list_of_tags_with_ratings_suggests_blue_first() {
    let folder = Folder::new("rated", &[1, 3, 448, 448], &[("logits", &[1, 3])]);
    folder.file("selected_tags.csv", RATED);
    let found = folder.recognise().unwrap();
    assert!(found.ask.colors && found.ask.padding && !found.ask.size);
    assert_eq!(found.ask.tags, None);
    assert_eq!(
        (says(&found, "colors"), says(&found, "sigmoid")),
        ("bgr", "yes")
    );
    assert!(!found.guess_sigmoid);
}

#[test]
fn with_no_list_beside_it_one_is_asked_for() {
    let folder = Folder::new("no-list", &[1, 448, 448, 3], &[("output", &[1, 3])]);
    let found = folder.recognise().unwrap();
    assert_eq!(found.ask.tags, Some(Vec::new()));
    assert!(!found.settings.contains_key("tags"));
}

#[test]
fn an_onnx_file_that_is_not_a_tagger_is_refused_with_the_reason() {
    type Given<'a> = &'a [(&'a str, &'a [u64])];
    type Case<'a> = (Given<'a>, Given<'a>, &'a str);
    let one: Given = &[("output", &[1, 9])];
    let cases: [Case; 6] = [
        (
            &[("a", &[1, 3, 4, 4]), ("b", &[1])],
            one,
            "it takes 2 things",
        ),
        (&[("a", &[1, 128])], one, "not a picture"),
        (&[("a", &[1, 1, 28, 28])], one, "not a picture"),
        (&[("a", &[1, 3, 224, 320])], one, "320 by 224"),
        (
            &[("a", &[1, 3, 64, 64])],
            &[("out", &[1, 3, 64, 64])],
            "not a list of scores",
        ),
        (
            &[("a", &[1, 3, 64, 64])],
            &[("out", &[1, 1])],
            "not a list of scores",
        ),
    ];
    for (number, (inputs, outputs, why)) in cases.into_iter().enumerate() {
        let dir = TempDir::new(&format!("recognise-refused-{number}"));
        let path = dir.path().join("other.onnx");
        fs::write(&path, onnx(inputs, outputs)).unwrap();
        let error = recognise(&path).unwrap_err();
        assert!(error.starts_with("other.onnx is not a tagger: "), "{error}");
        assert!(error.contains(why), "{error}");
    }
    let dir = TempDir::new("recognise-not-onnx");
    let path = dir.path().join("picture.onnx");
    fs::write(&path, b"\x89PNG").unwrap();
    assert_eq!(
        recognise(&path).unwrap_err(),
        "picture.onnx is not an ONNX file."
    );
    assert!(
        recognise(&dir.path().join("gone.onnx"))
            .unwrap_err()
            .contains("could not be read")
    );
}

#[test]
fn a_tagger_is_called_after_its_file_or_its_folder() {
    for (path, called) in [
        ("/a/wd-eva02/model.onnx", "wd-eva02"),
        ("/a/b/camie-v2.onnx", "camie-v2"),
        (
            "/hub/models--SmilingWolf--wd-eva02/snapshots/0f3a/model.onnx",
            "wd-eva02",
        ),
    ] {
        assert_eq!(name(Path::new(path)), called);
    }
}
