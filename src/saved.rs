//! Saved searches, read and written on a thread of their own, so that a busy
//! database never holds up a frame.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use crate::library::{Library, Records, Result, SavedSearch};

pub enum Request {
    /// Read the list again, after something else may have changed it.
    Read,
    Save(SavedSearch),
    Rename {
        from: String,
        to: String,
    },
    Delete(String),
}

/// What the thread last found.
#[derive(Clone, Default)]
pub struct State {
    /// By name.
    pub searches: Arc<[SavedSearch]>,
    /// Why the last change could not be made, or the list not be read.
    pub error: Option<String>,
}

pub struct Saved {
    requests: Sender<Request>,
    state: Arc<Mutex<State>>,
}

impl Saved {
    /// Keeps them in the library in `file`, which is not opened before the
    /// first [`Self::ask`]. `wake` is called when there is something new.
    pub fn start(file: PathBuf, wake: impl Fn() + Send + 'static) -> Self {
        let (requests, received) = mpsc::channel();
        let state = Arc::new(Mutex::new(State::default()));
        let theirs = Arc::clone(&state);
        thread::Builder::new()
            .name("saved searches".to_owned())
            .spawn(move || run(&file, &received, &theirs, &wake))
            .expect("the system can start a thread");
        Self { requests, state }
    }

    pub fn ask(&self, request: Request) {
        // The thread only stops when this is dropped.
        let _ = self.requests.send(request);
    }

    pub fn state(&self) -> State {
        lock(&self.state).clone()
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    // Only ever replaced a field at a time, so it stays usable.
    state.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn run(file: &Path, requests: &Receiver<Request>, state: &Mutex<State>, wake: &dyn Fn()) {
    let mut library = None;
    while let Ok(request) = requests.recv() {
        let done = act(file, &mut library, request);
        let mut state = lock(state);
        match done {
            Ok(searches) => {
                state.searches = searches.into();
                state.error = None;
            }
            Err(error) => state.error = Some(error.to_string()),
        }
        drop(state);
        wake();
    }
}

/// Does what was asked, and returns the list as it is then.
fn act(file: &Path, library: &mut Option<Library>, request: Request) -> Result<Vec<SavedSearch>> {
    let library = match library {
        Some(library) => library,
        None => library.insert(Library::open(file)?),
    };
    match request {
        Request::Read => {}
        Request::Save(saved) => {
            library.edit(|edit| edit.save_search(&saved.name, &saved.search))?;
        }
        Request::Rename { from, to } => library.edit(|edit| edit.rename_search(&from, &to))?,
        Request::Delete(name) => library.edit(|edit| edit.delete_search(&name))?,
    }
    library.saved_searches()
}

#[cfg(test)]
mod tests;
