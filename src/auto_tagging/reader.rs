//! The thread that reads and shrinks the next picture while the tagger works
//! on the one before.

use std::fs::{self, File};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use crate::autotag::{Model, Prepared};
use crate::indexer::walk::Mark;
use crate::library::{Library, PictureId, Records, Result};
use crate::thumbnail::Gate;

/// A file to read.
pub struct Job {
    model: Arc<Model>,
    path: PathBuf,
    /// Its size and date when the library last read it.
    mark: Mark,
}

impl Job {
    /// A file to read `picture` from. `None` if it has none.
    pub fn find(library: &Library, picture: PictureId, model: &Arc<Model>) -> Result<Option<Self>> {
        let folders = library.folders()?;
        let file = library
            .files_of(picture)?
            .into_iter()
            .filter(|file| !file.missing)
            .find_map(|file| {
                let folder = folders.iter().find(|folder| folder.id == file.folder)?;
                Some((file.path.under(&folder.path), file))
            });
        Ok(file.map(|(path, file)| Self {
            model: Arc::clone(model),
            path,
            mark: Mark {
                size: file.size,
                modified: file.modified,
            },
        }))
    }
}

/// Why a picture was not read.
pub enum Unread {
    /// The file is not there, cannot be opened or is not the one the library
    /// knows. That may pass.
    NotNow,
    /// The file is no picture that can be read.
    Broken(String),
}

pub type Read = std::result::Result<Prepared, Unread>;

fn read(job: &Job, memory: &Gate) -> Read {
    // Another picture's contents must not be taken for this one's.
    let as_recorded = fs::metadata(&job.path).is_ok_and(|found| Mark::of(&found) == job.mark);
    if !as_recorded {
        return Err(Unread::NotNow);
    }
    job.model.prepare(&job.path, memory).map_err(|why| {
        // A drive that gives up part way is not the picture's fault.
        let whole = File::open(&job.path).and_then(|mut file| io::copy(&mut file, &mut io::sink()));
        match whole {
            Ok(_) => Unread::Broken(format!("{}: {why}", job.path.display())),
            Err(_) => Unread::NotNow,
        }
    })
}

/// Reads one file at a time.
pub struct Reader {
    jobs: Sender<Job>,
    done: Receiver<Read>,
}

impl Reader {
    /// The thread ends when this is dropped.
    pub fn start() -> Self {
        let (jobs, received) = mpsc::channel::<Job>();
        let (sender, done) = mpsc::channel();
        thread::Builder::new()
            .name("auto tagging, reading".to_owned())
            .spawn(move || {
                let memory = Gate::default();
                for job in received {
                    if sender.send(read(&job, &memory)).is_err() {
                        break;
                    }
                }
            })
            .expect("the system can start a thread");
        Self { jobs, done }
    }

    /// Each call must be followed by one of [`Self::wait`] before the next.
    pub fn read(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    pub fn wait(&self) -> Read {
        // It only ends if a panic got past the decoder's.
        self.done.recv().unwrap_or(Err(Unread::NotNow))
    }
}
