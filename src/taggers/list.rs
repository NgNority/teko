//! The built-in taggers, chosen in `docs/tagger-results.md`.
//!
//! Each is pinned to one version of a Hugging Face repository, so that what
//! arrives is what was tried. To move one to a newer version or another address,
//! change its `repository`, `version` and files here: the size and SHA-256 of
//! each file, which its page on Hugging Face shows, and its settings if the new
//! model wants its pictures differently.

/// What a tagger is good at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Anime and illustrations.
    Anime,
    /// Photos and everything else.
    General,
}

/// One file of a tagger.
#[derive(Debug, PartialEq, Eq)]
pub struct File {
    pub name: &'static str,
    pub bytes: u64,
    /// In lower-case hexadecimal.
    pub sha256: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Tagger {
    /// The name of its folder. Never has a dot in it.
    pub id: &'static str,
    /// What to call it.
    pub name: &'static str,
    pub kind: Kind,
    /// A line for under the choice of it.
    pub description: &'static str,
    /// On Hugging Face, as `owner/name`.
    pub repository: &'static str,
    /// The repository's commit.
    pub version: &'static str,
    pub model: File,
    /// Another file of the same model, for a computer without a usable graphics
    /// card. Only one of the two is downloaded.
    pub model_without_graphics: Option<File>,
    /// Everything else: the list of tags and what goes with it.
    pub other: &'static [File],
    /// The lines of `tagger.txt` after `name`, `version` and `model`.
    pub settings: &'static str,
}

impl Tagger {
    /// The model file for this computer.
    pub fn model(&self, graphics: bool) -> &File {
        match &self.model_without_graphics {
            Some(model) if !graphics => model,
            _ => &self.model,
        }
    }

    /// Every file to download.
    pub fn files(&self, graphics: bool) -> impl Iterator<Item = &File> {
        std::iter::once(self.model(graphics)).chain(self.other)
    }

    /// How much there is to download.
    pub fn download_bytes(&self, graphics: bool) -> u64 {
        self.files(graphics).map(|file| file.bytes).sum()
    }

    /// What `tagger.txt` says.
    pub(super) fn settings_file(&self, graphics: bool) -> String {
        format!(
            "name = {}\nversion = {}\nmodel = {}\n{}",
            self.name,
            self.version,
            self.model(graphics).name,
            self.settings
        )
    }
}

const PIXAI_FP16: File = File {
    name: "model_fp16.onnx",
    bytes: 992_916_002,
    sha256: "cd668e6760bb58ec400ce1b0286e5c9133f83b543caac6a378406b7d56f8c303",
};

const PIXAI_FP16_MHA: File = File {
    name: "model_fp16_mha.onnx",
    bytes: 992_412_978,
    sha256: "fa21cf32be78bc5f6dd3f40f4e78caff59c44a14cef74793950f6fd893d6d766",
};

/// The first of each kind is the one to start with, but for anime on a powerful
/// computer (`settings::anime_for`).
pub static BUILT_IN: [Tagger; 4] = [
    Tagger {
        id: "wd-canary",
        name: "WD EVA02 canary",
        kind: Kind::Anime,
        description: "Faster. Knows general tags, characters and ratings.",
        repository: "craftingmod/wd-eva02-tagger-2026-canary-onnx",
        version: "adba8a81c1f24427148be7223b86429953baa03b",
        model: File {
            name: "wd_fp16_b1.onnx",
            bytes: 654_619_683,
            sha256: "d6f3b1d2bb55dc9f03764d60d7ebb23129d20f1960ac403e68bbec27ca762341",
        },
        model_without_graphics: None,
        other: &[File {
            name: "selected_tags.csv",
            bytes: 467_782,
            sha256: "3f78c28ee0d50779edb320733f76aeaf4184694cbd09c631deef6889865f9178",
        }],
        settings: "\
tags = selected_tags.csv
size = 448
colors = bgr
mean = 0.5
std = 0.5
resize = bicubic
fit = pad
pad = 255
sigmoid = yes
threshold = 0.6094
",
    },
    Tagger {
        id: "pixai-v1",
        name: "PixAI Tagger 1.0",
        kind: Kind::Anime,
        description: "Most accurate. Also knows series and artists.",
        repository: "Mexes/pixai-tagger-v1.0-onnx-fp32-fp16-int8",
        version: "3b3ba424e3eff2ef07eb30ea145db22e594cea21",
        // Windows takes `fp16_mha` for everything: on its graphics card that is
        // faster and needs 1 GB less of the card's memory. A Mac's grid
        // stutters beside it, so elsewhere it is only for the processor, where
        // it takes 3 GB of memory and the other takes 10.
        model: if cfg!(windows) {
            PIXAI_FP16_MHA
        } else {
            PIXAI_FP16
        },
        model_without_graphics: if cfg!(windows) {
            None
        } else {
            Some(PIXAI_FP16_MHA)
        },
        other: &[File {
            name: "selected_tags.csv",
            bytes: 804_671,
            sha256: "a9455cbf0a910d4a3890739f2f70bd986278f4594285ef1049121a03896e2a6d",
        }],
        // Its "style" tags are artists.
        settings: "\
tags = selected_tags.csv
size = 1008
colors = rgb
mean = 0.5
std = 0.5
resize = bilinear
fit = pad
pad = 0
sigmoid = no
threshold = 0.17
threshold.artist = 0.15
threshold.series = 0.24
threshold.character = 0.27
",
    },
    Tagger {
        id: "ram-plus",
        name: "RAM++",
        kind: Kind::General,
        description: "For photos and everything else, in everyday words.",
        repository: "imagent/ram-plus-onnx",
        version: "ceffc7a263e5d9cb24cec8216541c7b3c2221162",
        model: File {
            name: "ram_plus.onnx",
            bytes: 1_859_243_322,
            sha256: "4197a2cd19b6623e1286e9feda991e793fed7749ed9cee9793b174fee0eb844f",
        },
        model_without_graphics: None,
        other: &[
            File {
                name: "ram_tag_list.txt",
                bytes: 41_904,
                sha256: "5d96d2f7225527480ad773aaac76b6e5c08a18adf6eae9ca7d2ab923d5e7bd8b",
            },
            File {
                name: "ram_tag_list_threshold.txt",
                bytes: 22_016,
                sha256: "b6f81d0de1bc7f9c251af512c413eae976c77dbfbadf700d4e3d90510f4c6447",
            },
        ],
        settings: "\
tags = ram_tag_list.txt
thresholds = ram_tag_list_threshold.txt
size = 384
colors = rgb
mean = 0.485 0.456 0.406
std = 0.229 0.224 0.225
resize = bilinear
fit = stretch
sigmoid = yes
",
    },
    Tagger {
        id: "joytag",
        name: "JoyTag",
        kind: Kind::General,
        description: "For photos and everything else, in booru tags.",
        repository: "imagent/joytag-onnx",
        version: "81ab41f7b064cbb222016b1622cacb7a93819400",
        model: File {
            name: "model.onnx",
            bytes: 366_116_154,
            sha256: "f85b7130e6e549b5b0822537007b7482e8c4c8e754c8d9a5bee08e27050e1097",
        },
        model_without_graphics: None,
        other: &[File {
            name: "top_tags.txt",
            bytes: 76_752,
            sha256: "32b1963a234af848643b2bbf47d8eff1f1c7889406810c57b980f41b2b9e01d0",
        }],
        settings: "\
tags = top_tags.txt
size = 448
colors = rgb
mean = 0.48145466 0.4578275 0.40821073
std = 0.26862954 0.26130258 0.27577711
resize = bicubic
fit = pad
pad = 255
sigmoid = yes
threshold = 0.4
",
    },
];
