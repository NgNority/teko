//! Tries a tagger on one picture before it is added. A wrong colour order gives
//! odd tags rather than an error, and this is how the user sees it.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use image::DynamicImage;

use super::store::OwnStore;
use crate::autotag::{Device, Model, NOT_SCORES, Prepared, Runner, Scores};
use crate::library::{Category, Rating};
use crate::thumbnail::{self, Gate};

/// How many of the best tags are shown: as many as the window has room for.
pub const BEST: usize = 15;

/// Runs a tagger on one picture.
pub type Run = Arc<dyn Fn(&Arc<Model>, &Prepared) -> Result<Scores, String> + Send + Sync>;

/// In a process of its own, as the background tagging does.
pub fn in_a_process() -> Run {
    Arc::new(|model, picture| {
        let runner = Runner::new(Arc::clone(model))
            .map_err(|error| format!("the tagger could not be started: {error}"))?;
        let mut scores = runner.tag(picture);
        // Where the graphics card fails at it twice, the processor is used.
        for _ in 0..2 {
            match &scores {
                Err(why)
                    if !why.starts_with(NOT_SCORES)
                        && runner.device() == Some(Device::Graphics) =>
                {
                    scores = runner.tag(picture);
                }
                _ => break,
            }
        }
        scores
    })
}

#[derive(Debug, PartialEq)]
pub struct Tag {
    pub name: String,
    pub category: Category,
    pub score: f32,
    /// Whether the score reaches its threshold.
    pub passes: bool,
}

/// What a tagger said of the picture.
#[derive(Debug)]
pub struct Tried {
    /// The surest first, no more than [`BEST`].
    pub tags: Vec<Tag>,
    pub rating: Option<(Rating, f32)>,
    /// The picture that was tried, to be shown beside its tags.
    pub picture: DynamicImage,
    /// Whether the scores needed a sigmoid after all, unlike what was tried
    /// first.
    pub sigmoid_found: bool,
}

/// Runs the tagger that `settings` describe on the picture at `picture`. With
/// `guess_sigmoid`, numbers that are not scores are tried again with one.
pub fn try_tagger(
    store: &OwnStore,
    settings: &BTreeMap<String, String>,
    guess_sigmoid: bool,
    picture: &Path,
    run: &Run,
) -> Result<Tried, String> {
    let mut settings = settings.clone();
    let mut sigmoid_found = false;
    loop {
        let draft = store.draft(&settings)?;
        let model = Arc::new(Model::open(draft.folder())?);
        let prepared = model
            .prepare(picture, &Gate::default())
            .map_err(|why| format!("that picture could not be read: {why}"))?;
        let scores = match run(&model, &prepared) {
            Ok(scores) => scores,
            Err(why)
                if guess_sigmoid
                    && why.starts_with(NOT_SCORES)
                    && settings.get("sigmoid").is_some_and(|said| said == "no") =>
            {
                settings.insert("sigmoid".to_owned(), "yes".to_owned());
                sigmoid_found = true;
                continue;
            }
            Err(why) => return Err(why),
        };
        let mut tags = scores.tags;
        tags.sort_by(|a, b| b.score.total_cmp(&a.score));
        tags.truncate(BEST);
        let picture = thumbnail::make(picture, &Gate::default())
            .map_err(|why| format!("that picture could not be read: {why}"))?;
        return Ok(Tried {
            tags: tags
                .into_iter()
                .map(|tag| Tag {
                    passes: tag.score >= model.needed(&tag.name, tag.category),
                    name: tag.name,
                    category: tag.category,
                    score: tag.score,
                })
                .collect(),
            rating: scores
                .ratings
                .into_iter()
                .max_by(|a, b| a.1.total_cmp(&b.1)),
            picture,
            sigmoid_found,
        });
    }
}
