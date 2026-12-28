//! Downloading one tagger in the background.
//!
//! Each file is written to `<name>.part` and takes its own name only once its
//! size and SHA-256 are right. Asking for the same file again from where the
//! part ends is how a download carries on, after a lost connection or a restart
//! of the app.

use std::cell::Cell;
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use ureq::tls::{RootCerts, TlsConfig};

use super::store::{SETTINGS, remove};
use super::{File, Store, Tagger};

/// Sent with every request. It names the app and nothing about the computer.
const CLIENT: &str = "booru-manager";
/// Left free on the disk beyond what the files need.
const SPARE: u64 = 100_000_000;
/// The version a half-finished download was of.
pub(super) const VERSION: &str = "version";
/// How much is read at a time.
const BUFFER: usize = 256 * 1024;
/// Tries after the first while the server has not yet answered at all, so that
/// being offline is said soon.
const TRIES_UNANSWERED: usize = 2;

const RUN: u8 = 0;
/// The user no longer wants it: what has arrived is removed.
const CANCEL: u8 = 1;
/// The app no longer waits for it: what has arrived is kept.
const QUIT: u8 = 2;

/// Why a tagger could not be downloaded or deleted. Its text is for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The server could not be reached, or stopped answering.
    NoConnection { server: String },
    /// Not enough room. `short` is how much more is needed, if that is known.
    DiskFull { short: Option<u64> },
    /// The server no longer has the file.
    Gone { server: String, file: String },
    /// The server answered with an error.
    Refused { server: String, status: u16 },
    /// What arrived is not the file that was asked for.
    WrongFile { file: String },
    /// It is being downloaded.
    Busy,
    /// Reading or writing on this computer failed.
    File(io::ErrorKind),
}

impl Failure {
    pub(super) fn file(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
                Self::DiskFull { short: None }
            }
            kind => {
                // The system's own words go to the log, not to the user.
                eprintln!("tagger files: {error}");
                Self::File(kind)
            }
        }
    }

    /// Whether trying again soon may help.
    fn passing(&self) -> bool {
        match self {
            Self::NoConnection { .. } => true,
            Self::Refused { status, .. } => matches!(status, 408 | 429 | 500..),
            _ => false,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const KEPT: &str = "What has been downloaded is kept.";
        match self {
            Self::NoConnection { server } => write!(
                f,
                "No connection to {server}. Check your internet connection and try \
                 again. {KEPT}"
            ),
            Self::DiskFull { short: Some(short) } => write!(
                f,
                "Not enough free disk space: {} more is needed.",
                size_text(*short)
            ),
            Self::DiskFull { short: None } => {
                write!(f, "The disk is full. Free some space and try again. {KEPT}")
            }
            Self::Gone { server, file } => write!(
                f,
                "{file} is no longer on {server}. It may have been taken down. A newer \
                 version of booru-manager may know another address."
            ),
            Self::Refused { server, status } => {
                write!(f, "{server} answered with error {status}. Try again later.")
            }
            Self::WrongFile { file } => write!(
                f,
                "{file} did not arrive as it should, so it was thrown away. Try again."
            ),
            Self::Busy => write!(f, "It is being downloaded."),
            Self::File(kind) => {
                f.write_str("Could not save or delete the tagger's files. ")?;
                f.write_str(match kind {
                    io::ErrorKind::PermissionDenied => {
                        "The system did not allow it. Another program, such as a virus \
                         scanner, may have one of them open. Try again in a moment."
                    }
                    io::ErrorKind::ReadOnlyFilesystem => "The disk can only be read.",
                    _ => "Check that the disk is working, then try again.",
                })
            }
        }
    }
}

/// Rounded up, so that freeing this much is enough.
fn size_text(bytes: u64) -> String {
    let megabytes = bytes.div_ceil(1_000_000);
    if megabytes < 1000 {
        format!("{megabytes} MB")
    } else {
        let tenths = megabytes.div_ceil(100);
        format!("{}.{} GB", tenths / 10, tenths % 10)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Downloading,
    /// Making sure that a file arrived as it should.
    Checking,
    Done,
    Cancelled,
    Failed(Failure),
}

impl State {
    /// Whether nothing more will happen.
    pub fn over(&self) -> bool {
        matches!(self, Self::Done | Self::Cancelled | Self::Failed(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub state: State,
    /// Bytes that are here.
    pub done: u64,
    /// Bytes of all the files.
    pub total: u64,
}

impl Progress {
    /// Whole percent, 100 only when everything is here.
    pub fn percent(&self) -> u8 {
        (self.done.min(self.total) * 100 / self.total.max(1)) as u8
    }
}

/// What the download and whoever asked for it both see.
struct Shared {
    stop: AtomicU8,
    done: AtomicU64,
    total: u64,
    state: Mutex<State>,
    /// When something last arrived from the server. `None` until it has been
    /// asked for anything.
    heard: Mutex<Option<Instant>>,
    /// Called when there is something new to show.
    notify: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Notes that the server has just been heard from, or is about to be asked.
    fn hear(&self) {
        *lock(&self.heard) = Some(Instant::now());
    }

    fn set(&self, state: State) {
        let mut current = self.state();
        if *current != state {
            *current = state;
            drop(current);
            (self.notify)();
        }
    }

    /// Sets how many bytes are here, telling of each new percent.
    fn count(&self, done: u64) {
        let before = self.done.swap(done, Ordering::Relaxed);
        let percent = |bytes: u64| bytes * 100 / self.total.max(1);
        if percent(before) != percent(done) {
            (self.notify)();
        }
    }

    fn check_stop(&self) -> Result<(), Stopped> {
        match self.stop.load(Ordering::Relaxed) {
            RUN => Ok(()),
            _ => Err(Stopped::Told),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Only ever replaced whole, so a panic elsewhere does not spoil it.
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Why the work ended early.
enum Stopped {
    /// Cancelled, or the app is closing.
    Told,
    Failed(Failure),
}

impl From<Failure> for Stopped {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

impl From<io::Error> for Stopped {
    fn from(error: io::Error) -> Self {
        Self::Failed(Failure::file(error))
    }
}

/// A tagger being downloaded. Dropping it stops the download and keeps what has
/// arrived, so that the next one carries on from there.
pub struct Download {
    pub tagger: &'static Tagger,
    shared: Arc<Shared>,
    /// The server's name, to say which one is silent.
    server: String,
    /// How long without a byte before the download is said to have stalled.
    quiet: Duration,
}

impl Download {
    /// Starts downloading `tagger` into `store`. `graphics` says whether this
    /// computer has a usable graphics card. `notify` is called from another
    /// thread when [`Download::progress`] has something new.
    pub fn start(
        store: &Store,
        tagger: &'static Tagger,
        graphics: bool,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            stop: AtomicU8::new(RUN),
            done: AtomicU64::new(0),
            total: tagger.download_bytes(graphics),
            state: Mutex::new(State::Downloading),
            heard: Mutex::new(None),
            notify: Box::new(notify),
        });
        let job = Job {
            store: store.clone(),
            tagger,
            graphics,
            shared: Arc::clone(&shared),
            answered: Cell::new(false),
        };
        let spawned = thread::Builder::new()
            .name("download".to_owned())
            .spawn(move || job.run());
        if let Err(error) = spawned {
            shared.set(State::Failed(Failure::file(error)));
        }
        Self {
            tagger,
            shared,
            server: store.host().to_owned(),
            quiet: store.quiet,
        }
    }

    pub fn progress(&self) -> Progress {
        let mut state = self.shared.state().clone();
        // Shown at once, though the thread may take a while to notice.
        if !state.over() && self.shared.stop.load(Ordering::Relaxed) == CANCEL {
            state = State::Cancelled;
        }
        Progress {
            state,
            done: self.shared.done.load(Ordering::Relaxed),
            total: self.shared.total,
        }
    }

    /// What to tell the user while nothing is arriving, though the download is
    /// still being tried. This changes without `notify` being called, so ask
    /// again from time to time.
    pub fn stalled(&self) -> Option<String> {
        let silent = lock(&self.shared.heard).is_some_and(|heard| heard.elapsed() >= self.quiet);
        (silent && self.progress().state == State::Downloading).then(|| {
            format!(
                "Nothing is arriving from {}. Check your internet connection. Still trying…",
                self.server
            )
        })
    }

    /// Whether the work has stopped. Unlike [`Download::progress`], not true of
    /// a cancelled download until what had arrived of it is gone.
    pub fn ended(&self) -> bool {
        self.shared.state().over()
    }

    /// Stops the download and removes what has arrived of it.
    pub fn cancel(&self) {
        self.shared.stop.store(CANCEL, Ordering::Relaxed);
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        // A cancel stays a cancel.
        let _ = self
            .shared
            .stop
            .compare_exchange(RUN, QUIT, Ordering::Relaxed, Ordering::Relaxed);
    }
}

struct Job {
    store: Store,
    tagger: &'static Tagger,
    graphics: bool,
    shared: Arc<Shared>,
    /// Whether the server has answered any request.
    answered: Cell<bool>,
}

impl Job {
    fn run(self) {
        match self.locked() {
            Ok(()) => self.shared.set(State::Done),
            Err(Stopped::Failed(failure)) => self.shared.set(State::Failed(failure)),
            Err(Stopped::Told) => self.shared.set(State::Cancelled),
        }
    }

    /// Does the work once nothing else is using this tagger's files.
    fn locked(&self) -> Result<(), Stopped> {
        fs::create_dir_all(&self.store.folder)?;
        let lock = self.store.lock_file(self.tagger)?;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                // A download just cancelled may still be letting go.
                Err(fs::TryLockError::WouldBlock) => self.pause(Duration::from_millis(100))?,
                Err(fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
        let result = self.fetch_all();
        // Looked at here, so that only the holder of the lock removes anything.
        // A download that got as far as the end stays.
        if result.is_err() && self.shared.stop.load(Ordering::Relaxed) == CANCEL {
            remove(&self.store.partial(self.tagger))?;
            return Err(Stopped::Told);
        }
        result
    }

    fn fetch_all(&self) -> Result<(), Stopped> {
        self.shared.check_stop()?;
        let complete = self.store.complete(self.tagger);
        // What a delete that was cut short left.
        remove(&self.store.deleting(self.tagger))?;
        if complete.is_dir() {
            self.shared.count(self.shared.total);
            return Ok(());
        }

        let partial = self.store.partial(self.tagger);
        // Parts of another version would only fail their checksums.
        if fs::read_to_string(partial.join(VERSION)).is_ok_and(|was| was != self.tagger.version) {
            remove(&partial)?;
        }
        fs::create_dir_all(&partial)?;
        fs::write(partial.join(VERSION), self.tagger.version)?;

        self.remove_unwanted(&partial)?;

        let here: u64 = self
            .tagger
            .files(self.graphics)
            .map(|file| {
                length(&partial.join(file.name))
                    .max(length(&partial.join(part_name(file.name))))
                    .min(file.bytes)
            })
            .sum();
        self.shared.count(here);
        let needed = (self.shared.total - here).saturating_add(SPARE);
        let free = (self.store.free_space)(&partial)?;
        if here < self.shared.total && free < needed {
            return Err(Failure::DiskFull {
                short: Some(needed - free),
            }
            .into());
        }

        let agent = self.agent();
        self.shared.hear();
        let mut before = 0;
        for file in self.tagger.files(self.graphics) {
            let done = partial.join(file.name);
            if length(&done) != file.bytes {
                let part = partial.join(part_name(file.name));
                self.fetch(&agent, file, &part, before)?;
                self.check(file, &part)?;
                fs::rename(&part, &done)?;
            }
            before += file.bytes;
            self.shared.count(before);
        }

        write_through(
            &partial.join(SETTINGS),
            self.tagger.settings_file(self.graphics).as_bytes(),
        )?;
        fs::remove_file(partial.join(VERSION))?;
        sync_folder(&partial)?;
        self.shared.check_stop()?;
        rename_folder(&partial, &complete)?;
        sync_folder(&self.store.folder)?;
        Ok(())
    }

    /// Removes what an earlier try left in `partial` that this one does not
    /// take: the model for a computer with or without a graphics card, or one
    /// that an older version of the app chose.
    fn remove_unwanted(&self, partial: &Path) -> io::Result<()> {
        for entry in fs::read_dir(partial)? {
            let entry = entry?;
            let name = entry.file_name();
            let wanted = name == *VERSION
                || self
                    .tagger
                    .files(self.graphics)
                    .any(|file| name == *file.name || name == *part_name(file.name));
            if !wanted {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }

    fn agent(&self) -> ureq::Agent {
        let secure = self.store.server.starts_with("https://");
        let mut config = ureq::Agent::config_builder()
            .user_agent(CLIENT)
            .https_only(secure)
            .http_status_as_error(false)
            .timeout_connect(Some(self.store.silence))
            .timeout_recv_response(Some(self.store.silence))
            .timeout_per_read(Some(self.store.silence))
            .tls_config(
                TlsConfig::builder()
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            );
        // Only the tests' own server is not secure, and it is on this computer.
        if !secure {
            config = config.proxy(None);
        }
        config.build().into()
    }

    /// Brings `part` to the size of `file`, trying again after lost connections.
    fn fetch(
        &self,
        agent: &ureq::Agent,
        file: &File,
        part: &Path,
        before: u64,
    ) -> Result<(), Stopped> {
        let mut tries = 0;
        loop {
            let had = length(part);
            let failure = match self.request(agent, file, part, before) {
                Ok(()) => return Ok(()),
                Err(Stopped::Failed(failure)) if failure.passing() => failure,
                Err(stopped) => return Err(stopped),
            };
            if length(part) > had {
                tries = 0;
            }
            let most = if self.answered.get() {
                self.store.waits.len()
            } else {
                TRIES_UNANSWERED
            };
            let Some(&wait) = self.store.waits[..most.min(self.store.waits.len())].get(tries)
            else {
                return Err(failure.into());
            };
            tries += 1;
            self.pause(wait)?;
        }
    }

    /// One request for what `part` still lacks.
    fn request(
        &self,
        agent: &ureq::Agent,
        file: &File,
        part: &Path,
        before: u64,
    ) -> Result<(), Stopped> {
        self.shared.check_stop()?;
        let mut here = length(part);
        if here == file.bytes {
            return Ok(());
        }
        if here > file.bytes {
            fs::remove_file(part)?;
            here = 0;
        }

        let server = &self.store.server;
        let url = format!(
            "{server}/{}/resolve/{}/{}",
            self.tagger.repository, self.tagger.version, file.name
        );
        let mut request = agent.get(&url);
        if here > 0 {
            request = request.header("Range", format!("bytes={here}-"));
        }
        let host = self.store.host();
        let lost = |detail: String| {
            eprintln!("download from {host}: {detail}");
            Failure::NoConnection {
                server: host.to_owned(),
            }
        };
        let refused = |status| Failure::Refused {
            server: host.to_owned(),
            status,
        };
        let response = request.call().map_err(|error| lost(error.to_string()))?;
        self.answered.set(true);

        let status = response.status().as_u16();
        let starts_here = || {
            response
                .headers()
                .get("Content-Range")
                .and_then(|range| range.to_str().ok())
                .is_some_and(|range| range.starts_with(&format!("bytes {here}-")))
        };
        match status {
            206 if here > 0 && starts_here() => {}
            // The whole file, whether or not it was asked from the middle.
            200 => here = 0,
            // The part does not fit what the server has: start the file again.
            206 | 416 if here > 0 => {
                fs::remove_file(part)?;
                // With no part left, this cannot happen twice.
                return self.request(agent, file, part, before);
            }
            // Hugging Face answers 401 for a repository that is gone.
            401 | 404 | 410 => {
                return Err(Failure::Gone {
                    server: host.to_owned(),
                    file: file.name.to_owned(),
                }
                .into());
            }
            _ => return Err(refused(status).into()),
        }

        let wrong = || Failure::WrongFile {
            file: file.name.to_owned(),
        };
        // Found out before the bytes are mixed with what has arrived.
        let length = response.body().content_length();
        if length.is_some_and(|length| length != file.bytes - here) {
            return Err(wrong().into());
        }

        let mut out = fs::File::options()
            .create(true)
            .write(true)
            .truncate(here == 0)
            .append(here > 0)
            .open(part)?;
        let mut body = response.into_body().into_reader();
        let mut buffer = vec![0; BUFFER];
        self.shared.count(before + here);
        loop {
            self.shared.check_stop()?;
            let read = match body.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(lost(error.to_string()).into()),
            };
            self.shared.hear();
            here += read as u64;
            if here > file.bytes {
                drop(out);
                fs::remove_file(part)?;
                return Err(wrong().into());
            }
            out.write_all(&buffer[..read])?;
            self.shared.count(before + here);
        }
        if here < file.bytes {
            return Err(lost("the download was cut off".to_owned()).into());
        }
        Ok(())
    }

    /// Removes `part` unless it is exactly `file`.
    fn check(&self, file: &File, part: &Path) -> Result<(), Stopped> {
        self.shared.set(State::Checking);
        let mut input = fs::File::open(part)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; BUFFER];
        let mut told = Instant::now();
        loop {
            self.shared.check_stop()?;
            let read = input.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            if told.elapsed() > Duration::from_millis(100) {
                (self.shared.notify)();
                told = Instant::now();
            }
        }
        if hex(&hasher.finalize()) != file.sha256 {
            drop(input);
            fs::remove_file(part)?;
            return Err(Failure::WrongFile {
                file: file.name.to_owned(),
            }
            .into());
        }
        // On the disk before the folder is called complete.
        fs::File::options().write(true).open(part)?.sync_all()?;
        self.shared.hear();
        self.shared.set(State::Downloading);
        Ok(())
    }

    /// Waits, unless told to stop.
    fn pause(&self, wait: Duration) -> Result<(), Stopped> {
        let until = Instant::now() + wait;
        loop {
            self.shared.check_stop()?;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            thread::sleep(left.min(Duration::from_millis(20)));
        }
    }
}

fn part_name(name: &str) -> String {
    format!("{name}.part")
}

/// The size of the file at `path`, or 0 if there is none.
fn length(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |metadata| metadata.len())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn write_through(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

/// Windows refuses while something else, such as a virus scanner, still has one
/// of the new files open.
fn rename_folder(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied && tries < 50 => {
                tries += 1;
                thread::sleep(Duration::from_millis(100));
            }
            done => return done,
        }
    }
}

/// Makes a rename in `folder` last through a power cut.
fn sync_folder(folder: &Path) -> io::Result<()> {
    // Windows cannot open a folder this way, and writes renames through.
    if cfg!(unix) {
        fs::File::open(folder)?.sync_all()?;
    }
    Ok(())
}
