//! Gives each folder on a network drive a thread of its own, so that a server
//! which stops answering holds up its own folder and nothing else.
//!
//! Such a thread has its own connection to the library and does with its folder
//! what the library's thread does with the others. The library's thread adds,
//! moves and removes folders, and passes on what is asked of all of them.

#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::{Command, Progress, Worker};
use crate::library::{Folder, FolderId, Library, Records, Result};

/// How long a drive is given to say where or what a folder is, before it is
/// taken to have stopped answering.
pub const PATIENCE: Duration = Duration::from_secs(1);

/// What the library's thread knows of a thread of a folder's own.
pub struct Apart {
    path: PathBuf,
    commands: Sender<Command>,
    dropped: Arc<AtomicBool>,
    #[cfg_attr(not(test), expect(dead_code, reason = "only tests wait for it"))]
    thread: JoinHandle<()>,
}

impl Apart {
    pub fn tell(&self, command: Command) {
        // Not listening only if the library could not be opened.
        let _ = self.commands.send(command);
    }
}

/// Asks `question` on a thread that can be left waiting, and gives where the
/// answer will come.
pub fn soon<T: Send + 'static>(question: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (answer, answered) = mpsc::channel();
    let asked = thread::Builder::new().spawn(move || {
        // Nobody may be waiting any more.
        let _ = answer.send(question());
    });
    if let Err(error) = asked {
        eprintln!("could not ask about a folder: {error}");
    }
    answered
}

impl Worker {
    /// Gives each folder on a network drive its thread, and ends those whose
    /// folder is gone or has moved.
    pub(super) fn share_out(&mut self) -> Result<()> {
        let folders = self.library.folders()?;
        let gone: Vec<FolderId> = self
            .apart
            .iter()
            .filter(|(id, apart)| !folders.iter().any(|f| f.id == **id && f.path == apart.path))
            .map(|(&id, _)| id)
            .collect();
        for id in gone {
            self.forget_view(id);
        }
        // All asked at once, so that several servers that do not answer are
        // only waited for once.
        let remote = self.drives.remote;
        let asked: Vec<_> = folders
            .into_iter()
            .filter(|folder| !self.apart.contains_key(&folder.id))
            .map(|folder| {
                let path = folder.path.clone();
                (folder, soon(move || remote(&path)))
            })
            .collect();
        let until = Instant::now() + PATIENCE;
        for (folder, answer) in asked {
            let left = until.saturating_duration_since(Instant::now());
            // One that does not say is waiting for a server.
            if answer.recv_timeout(left).unwrap_or(true) {
                self.set_apart(folder)?;
            }
        }
        Ok(())
    }

    fn set_apart(&mut self, folder: Folder) -> Result<()> {
        // What was there last time, until the thread has asked the server.
        let recorded = self.recorded(folder.id, folder.path.clone(), true)?;
        let mut shown = self.shared.shown();
        shown.views.entry(folder.id).or_insert(recorded);
        shown.threads.insert(Some(folder.id), Progress::default());
        drop(shown);

        let (commands, received) = mpsc::channel();
        let dropped = Arc::new(AtomicBool::new(false));
        let file = self.library.path().to_owned();
        let shared = Arc::clone(&self.shared);
        let changes = self.changes.clone();
        let drives = self.drives;
        let (id, path) = (folder.id, folder.path.clone());
        let (theirs, stop) = (commands.clone(), Arc::clone(&dropped));
        let thread = thread::Builder::new()
            .name("network library".to_owned())
            .spawn(move || {
                let library = match Library::open(&file) {
                    Ok(library) => library,
                    Err(error) => {
                        eprintln!(
                            "could not open the library for {}: {error}",
                            folder.path.display()
                        );
                        return;
                    }
                };
                let mut worker = Worker::new(library, shared, (theirs, received), drives, changes);
                worker.own = Some(folder);
                worker.dropped = stop;
                let wanted = worker.want_watched();
                worker.report(wanted);
                let shown = worker.show_recorded();
                worker.report(shown);
                // The library's thread says when to look.
                worker.serve(false);
            })
            .expect("the system can start a thread");
        let apart = Apart {
            path,
            commands,
            dropped,
            thread,
        };
        self.apart.insert(id, apart);
        Ok(())
    }

    /// Passes on a request for a look at every folder.
    pub(super) fn follow(&self) {
        for apart in self.apart.values() {
            apart.tell(Command::Follow(self.received));
        }
    }

    /// Takes away what is shown of a folder that is gone or has moved, and ends
    /// its thread if it has one.
    pub(super) fn forget_view(&mut self, folder: FolderId) {
        let apart = self.apart.remove(&folder);
        let mut shown = self.shared.shown();
        if let Some(apart) = &apart {
            // Not waited for: it may be waiting for a server.
            apart.dropped.store(true, Ordering::Relaxed);
            apart.tell(Command::Close);
            shown.threads.remove(&Some(folder));
        }
        shown.views.remove(&folder);
        shown.tally(&mut self.shared.status());
    }

    /// Ends the threads of all folders that have one, as the window closes.
    pub(super) fn dismiss_all(&mut self) {
        for apart in std::mem::take(&mut self.apart).into_values() {
            apart.dropped.store(true, Ordering::Relaxed);
            apart.tell(Command::Close);
            // Tests remove the folder of the library afterwards.
            #[cfg(test)]
            let _ = apart.thread.join();
        }
    }
}

/// Whether `path` is a name of the sort tests give to folders on a network
/// drive.
#[cfg(test)]
pub fn named_as_remote(path: &Path) -> bool {
    path.iter()
        .any(|part| part.to_string_lossy().starts_with("nas"))
}
