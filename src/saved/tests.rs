use std::time::{Duration, Instant};

use super::*;
use crate::testing::TempDir;

#[track_caller]
fn wait(saved: &Saved, done: impl Fn(&State) -> bool) -> State {
    let start = Instant::now();
    loop {
        let state = saved.state();
        if done(&state) {
            return state;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "timed out");
        thread::sleep(Duration::from_millis(2));
    }
}

fn save(name: &str, search: &str) -> Request {
    Request::Save(SavedSearch {
        name: name.to_owned(),
        search: search.to_owned(),
    })
}

fn listed(state: &State) -> Vec<(&str, &str)> {
    let searches = state.searches.iter();
    searches
        .map(|saved| (saved.name.as_str(), saved.search.as_str()))
        .collect()
}

#[test]
fn searches_are_saved_renamed_deleted_and_kept() {
    let dir = TempDir::new("saved");
    let file = dir.path().join("library.db");
    let saved = Saved::start(file.clone(), || ());
    saved.ask(save("wallpapers", "width:>=1920"));
    saved.ask(save(" Cats ", " cat -dog "));
    saved.ask(save("wallpapers", "ratio:16:9"));
    let state = wait(&saved, |state| {
        state.searches.len() == 2 && state.searches[1].search == "ratio:16:9"
    });
    assert_eq!(
        listed(&state),
        [("Cats", "cat -dog"), ("wallpapers", "ratio:16:9")]
    );

    // A name that is taken is refused, and both stay.
    saved.ask(Request::Rename {
        from: "Cats".to_owned(),
        to: "wallpapers".to_owned(),
    });
    let state = wait(&saved, |state| state.error.is_some());
    assert_eq!(state.searches.len(), 2);
    saved.ask(save("  ", "cat"));
    wait(&saved, |state| {
        state.error.as_deref() == Some("a saved search needs a name")
    });

    saved.ask(Request::Rename {
        from: "Cats".to_owned(),
        to: "cats".to_owned(),
    });
    saved.ask(Request::Delete("wallpapers".to_owned()));
    wait(&saved, |state| state.searches.len() == 1);
    drop(saved);

    let again = Saved::start(file, || ());
    again.ask(Request::Read);
    let state = wait(&again, |state| !state.searches.is_empty());
    assert_eq!(listed(&state), [("cats", "cat -dog")]);
}
