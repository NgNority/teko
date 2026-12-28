use std::path::Path;

use crate::library::{
    Category, ContentHash, Edit, FolderId, Kind, Library, NewPicture, PictureId, Rating, Records,
    RelativePath, TagScore, TaggerResult, Waiting,
};
use crate::testing::TempDir;

/// A library with a folder or two, whose files need not be there.
struct Setup {
    library: Library,
    _dir: TempDir,
}

impl Setup {
    fn new(label: &str) -> Self {
        let dir = TempDir::new(label);
        let library = Library::open(&dir.path().join("library.db")).unwrap();
        Self { library, _dir: dir }
    }

    fn edit<T>(&mut self, change: impl FnOnce(&Edit) -> crate::library::Result<T>) -> T {
        self.library.edit(change).unwrap()
    }

    fn folder(&mut self, name: &str) -> FolderId {
        let path = Path::new("/pictures").join(name);
        let path = std::path::absolute(path).unwrap();
        self.edit(|edit| edit.add_folder(&path))
    }

    /// A picture in a file in `folder`, told apart by `number`.
    fn picture(&mut self, folder: FolderId, number: u32) -> PictureId {
        self.edit(|edit| {
            let id = edit.add_picture(&NewPicture {
                hash: ContentHash::of(&number.to_le_bytes()),
                size: 1,
                width: 1,
                height: 1,
                kind: Kind::Png,
                duration: None,
                added: None,
            })?;
            let path = RelativePath::new(Path::new(&format!("{number}.png"))).unwrap();
            edit.record_file(folder, &path, id, 0)?;
            Ok(id)
        })
    }

    fn queue(&self) -> Vec<PictureId> {
        let waiting = self.library.waiting_for_tagger().unwrap();
        waiting.into_iter().map(|each| each.picture).collect()
    }

    fn tag(&mut self, pictures: &[PictureId]) {
        let results: Vec<TaggerResult> = pictures
            .iter()
            .map(|&picture| TaggerResult {
                picture,
                tags: vec![TagScore {
                    name: "sky".to_owned(),
                    category: Category::General,
                    score: 0.9,
                }],
                ratings: vec![(Rating::General, 0.9)],
            })
            .collect();
        self.edit(|edit| edit.record_results("T", "1", &results, |_, _| 0.5));
    }
}

#[test]
fn only_what_joins_after_there_is_a_tagger_is_new() {
    let mut setup = Setup::new("queue-new");
    let folder = setup.folder("a");
    let old = setup.picture(folder, 1);
    setup.edit(|edit| edit.queue_new());
    assert_eq!(setup.queue(), []);

    let new = setup.picture(folder, 2);
    setup.edit(|edit| edit.queue_new());
    assert_eq!(setup.queue(), [new]);
    setup.tag(&[new]);
    setup.edit(|edit| edit.queue_new());
    assert_eq!(setup.queue(), []);

    // Without a tagger, what is added is not new later.
    setup.edit(|edit| edit.forget_new());
    let meanwhile = setup.picture(folder, 3);
    setup.edit(|edit| edit.queue_new());
    assert_eq!(setup.queue(), []);

    // "Finish tagging" takes those.
    setup.edit(|edit| edit.finish_tagging());
    assert_eq!(setup.queue(), [old, meanwhile]);
}

#[test]
fn a_folder_that_is_off_is_left_alone_unless_the_user_asks() {
    let mut setup = Setup::new("queue-folders");
    let [on, off] = ["on", "off"].map(|name| setup.folder(name));
    setup.edit(|edit| edit.queue_new());
    setup.edit(|edit| edit.set_tag_new(off, false));
    assert_eq!(setup.library.tagged_folders().unwrap(), [on]);
    let kept = setup.picture(on, 1);
    let left = setup.picture(off, 2);
    setup.edit(|edit| edit.queue_new());
    setup.edit(|edit| edit.finish_tagging());
    assert_eq!(setup.queue(), [kept]);
    setup.edit(|edit| edit.retag_all());
    assert_eq!(setup.queue(), [kept]);

    setup.edit(|edit| edit.ask_to_tag(&[left]));
    let asked = Waiting {
        picture: left,
        asked: true,
    };
    assert_eq!(setup.library.waiting_for_tagger().unwrap()[0], asked);
    assert!(setup.edit(|edit| edit.is_waiting(left)));
}

#[test]
fn turning_a_folder_off_takes_its_pictures_out_and_keeps_their_tags() {
    let mut setup = Setup::new("queue-off");
    let [one, other] = ["one", "other"].map(|name| setup.folder(name));
    let first = setup.picture(one, 1);
    let second = setup.picture(other, 2);
    let asked = setup.picture(one, 3);
    setup.tag(&[first]);
    setup.edit(|edit| {
        edit.retag_all()?;
        edit.ask_to_tag(&[asked])
    });
    assert_eq!(setup.queue(), [asked, first, second]);

    setup.edit(|edit| edit.set_tag_new(one, false));
    assert_eq!(setup.queue(), [asked, second]);
    assert_eq!(setup.library.tags_of(first).unwrap().len(), 1);
    // They do not come back by themselves.
    setup.edit(|edit| edit.set_tag_new(one, true));
    assert_eq!(setup.queue(), [asked, second]);
}

#[test]
fn retagging_queues_all_but_those_to_be_left_alone() {
    let mut setup = Setup::new("queue-retag");
    let folder = setup.folder("a");
    let [tagged, never, removed, unreadable] =
        [1, 2, 3, 4].map(|number| setup.picture(folder, number));
    setup.tag(&[tagged, removed]);
    setup.edit(|edit| {
        edit.remove_automatic(Some(&[removed]), true)?;
        edit.set_unreadable(unreadable)?;
        edit.count_done(7)?;
        edit.retag_all()
    });
    assert_eq!(setup.queue(), [tagged, never]);
    // Nothing is taken off until there is something new.
    assert_eq!(setup.library.tags_of(tagged).unwrap().len(), 1);
    let run = setup.library.tagging_run().unwrap();
    assert_eq!((run.done, run.retagging), (0, true));
    setup.edit(|edit| edit.end_run());
    assert!(!setup.library.tagging_run().unwrap().retagging);
}

#[test]
fn a_picture_that_cannot_be_read_is_not_queued_again_but_can_be_asked_for() {
    let mut setup = Setup::new("queue-unreadable");
    let folder = setup.folder("a");
    let broken = setup.picture(folder, 1);
    setup.edit(|edit| edit.finish_tagging());
    setup.edit(|edit| edit.set_unreadable(broken));
    assert_eq!(setup.queue(), []);
    setup.edit(|edit| edit.finish_tagging());
    assert_eq!(setup.queue(), []);
    setup.edit(|edit| edit.ask_to_tag(&[broken]));
    assert_eq!(setup.queue(), [broken]);
}

#[test]
fn a_merged_library_brings_the_queue_and_the_switches_stay_here() {
    let mut theirs = Setup::new("queue-merge-theirs");
    let folder = theirs.folder("a");
    let waiting = theirs.picture(folder, 1);
    let broken = theirs.picture(folder, 2);
    theirs.edit(|edit| {
        edit.finish_tagging()?;
        edit.set_unreadable(broken)
    });
    assert_eq!(theirs.queue(), [waiting]);
    let export = theirs._dir.path().join("export.db");
    theirs.library.snapshot(&export).unwrap();

    let mut ours = Setup::new("queue-merge-ours");
    ours.library.merge(&export, |_| Ok(())).unwrap();
    // Nothing waits without a file.
    assert_eq!(ours.queue(), []);
    let folder = ours.folder("b");
    ours.picture(folder, 1);
    ours.picture(folder, 2);
    assert_eq!(ours.queue().len(), 1);
    let ids = ours.library.not_looked_at(None).unwrap();
    assert_eq!(ids.len(), 1);
}

#[test]
fn a_folder_that_is_off_stays_off_inside_a_new_one() {
    let dir = TempDir::new("queue-absorb");
    let inner = dir.path().join("all").join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    let mut library = Library::open(&dir.path().join("library.db")).unwrap();
    let placed = library
        .edit(|edit| {
            let inner = crate::indexer::place(edit, &inner)?;
            edit.set_tag_new(inner.folder, false)?;
            crate::indexer::place(edit, &dir.path().join("all"))
        })
        .unwrap();
    assert_eq!(placed.absorbed.len(), 1);
    assert_eq!(library.tagged_folders().unwrap(), []);
}
