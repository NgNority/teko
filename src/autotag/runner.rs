//! The app's side of the tagger's process: starts it when a picture is to be
//! tagged, starts another if it dies, and stops it when there is nothing to do.

use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::wire::{self, Reply};
use super::{ARGUMENT, Model, Prepared, Scores};

/// The process stops once it has had nothing to do for this long.
const IDLE: Duration = Duration::from_secs(60);
/// The longest that loading a model, or running one picture, is waited for. A
/// driver can hang rather than crash. Slow computers take minutes.
const PATIENCE: Duration = Duration::from_secs(600);
/// How often the graphics card may fail on a picture, with none run in between,
/// before the processor is used instead.
const CHANCES: u32 = 2;
/// How much of what the process printed is kept, to say why it died.
const KEPT: usize = 2000;

/// What a tagger runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    /// The graphics card, through DirectML on Windows and WebGPU elsewhere.
    Graphics,
    Processor,
}

impl Device {
    fn word(self) -> &'static str {
        match self {
            Device::Graphics => "graphics",
            Device::Processor => "processor",
        }
    }

    pub(super) fn from_word(word: &OsStr) -> Option<Self> {
        [Device::Graphics, Device::Processor]
            .into_iter()
            .find(|device| word == device.word())
    }
}

/// How to start the process.
pub(super) struct Launch {
    pub program: PathBuf,
    /// Before the tagger's folder and the device.
    pub args: Vec<OsString>,
    pub envs: Vec<(&'static str, String)>,
}

/// A running process. Dropping it stops it.
struct Process {
    device: Device,
    child: Child,
    input: ChildStdin,
    replies: Receiver<io::Result<Reply>>,
    /// The end of what it printed as errors.
    printed: Arc<Mutex<Vec<u8>>>,
    printing: Option<JoinHandle<()>>,
}

impl Process {
    fn start(launch: &Launch, model: &Model, device: Device) -> io::Result<Self> {
        let mut command = Command::new(&launch.program);
        command
            .args(&launch.args)
            .arg(model.folder())
            .arg(device.word())
            .envs(launch.envs.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let input = child.stdin.take().expect("it was piped");
        let mut output = io::BufReader::new(child.stdout.take().expect("it was piped"));
        let mut errors = child.stderr.take().expect("it was piped");

        let (sender, replies) = mpsc::channel();
        thread::spawn(move || {
            loop {
                let reply = wire::read_reply(&mut output);
                let over = reply.is_err();
                if sender.send(reply).is_err() || over {
                    break;
                }
            }
        });
        let printed = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&printed);
        let printing = thread::spawn(move || {
            let mut piece = [0; 1024];
            while let Ok(length @ 1..) = errors.read(&mut piece) {
                let mut kept = lock(&kept);
                kept.extend_from_slice(&piece[..length]);
                let over = kept.len().saturating_sub(KEPT);
                kept.drain(..over);
            }
        });
        Ok(Self {
            device,
            child,
            input,
            replies,
            printed,
            printing: Some(printing),
        })
    }

    /// The next reply, or why none will come. After an error the process is of
    /// no more use.
    fn reply(&mut self) -> Result<Reply, String> {
        match self.replies.recv_timeout(PATIENCE) {
            Ok(Ok(reply)) => Ok(reply),
            Err(RecvTimeoutError::Timeout) => Err("the tagger stopped answering".to_owned()),
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => Err(self.death()),
        }
    }

    /// Stops the process, and says how it ended.
    fn death(&mut self) -> String {
        let _ = self.child.kill();
        let status = self.child.wait();
        if let Some(printing) = self.printing.take() {
            // Its end of the pipe is closed now.
            let _ = printing.join();
        }
        let mut why = "the tagger stopped unexpectedly".to_owned();
        if let Ok(status) = status {
            why += &format!(" ({status})");
        }
        let printed = String::from_utf8_lossy(&lock(&self.printed))
            .trim()
            .to_owned();
        if !printed.is_empty() {
            why += &format!(": {printed}");
        }
        why
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct State {
    process: Option<Process>,
    /// When the process last did something.
    used: Option<Instant>,
    /// Why the graphics card is no longer tried.
    given_up: Option<String>,
    /// Pictures the graphics card has failed on since it last ran one.
    failures: u32,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// The process that was started last, for the tests.
    pid: AtomicU32,
    /// What it runs on, readable while a picture is being run.
    device: Mutex<Option<Device>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing is left half done by a panic here.
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Runs one tagger on pictures, one at a time.
pub struct Runner {
    model: Arc<Model>,
    launch: Launch,
    shared: Arc<Shared>,
    /// Stops the process when it is idle.
    watcher: Option<JoinHandle<()>>,
}

impl Runner {
    /// Nothing is started before the first picture.
    pub fn new(model: Arc<Model>) -> io::Result<Self> {
        let launch = Launch {
            program: env::current_exe()?,
            args: vec![ARGUMENT.into()],
            envs: Vec::new(),
        };
        Ok(Self::with(model, launch, Device::Graphics, IDLE))
    }

    pub(super) fn with(model: Arc<Model>, launch: Launch, first: Device, idle: Duration) -> Self {
        let shared = Arc::new(Shared::default());
        if first == Device::Processor {
            lock(&shared.state).given_up = Some("the processor was asked for".to_owned());
        }
        let watched = Arc::clone(&shared);
        let watcher = thread::spawn(move || watch(&watched, idle));
        Self {
            model,
            launch,
            shared,
            watcher: Some(watcher),
        }
    }

    #[cfg(test)]
    pub fn model(&self) -> &Model {
        &self.model
    }

    /// What the last picture was run on. `None` before the first.
    pub fn device(&self) -> Option<Device> {
        *lock(&self.shared.device)
    }

    /// Why the graphics card is not in use.
    #[cfg(test)]
    pub fn why_not_graphics(&self) -> Option<String> {
        lock(&self.shared.state).given_up.clone()
    }

    /// The process that is running, if one is.
    #[cfg(test)]
    pub(super) fn process_id(&self) -> u32 {
        self.shared.pid.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(super) fn is_running(&self) -> bool {
        lock(&self.shared.state).process.is_some()
    }

    /// Runs a picture that [`Model::prepare`] made, loading the tagger first if
    /// no process is running. This takes as long as the model does: seconds on
    /// a slow computer.
    ///
    /// An error is the tagger's, not the picture's. The next picture starts a
    /// new process if the last one died.
    pub fn tag(&self, picture: &Prepared) -> Result<Scores, String> {
        let mut state = lock(&self.shared.state);
        let result = self.run(&mut state, picture);
        state.used = Some(Instant::now());
        drop(state);
        self.shared.changed.notify_all();
        result
    }

    fn run(&self, state: &mut State, picture: &Prepared) -> Result<Scores, String> {
        if state.process.is_none() {
            state.process = Some(self.start(state)?);
        }
        let process = state.process.as_mut().expect("just started");
        let device = process.device;
        let reply = match wire::write_picture(&mut process.input, picture) {
            Ok(()) => process.reply(),
            Err(_) => Err(process.death()),
        };
        let why = match reply {
            Ok(Reply::Scores(scores)) => {
                state.failures = 0;
                return self.model.scores(&scores);
            }
            Ok(Reply::Failed(why)) | Err(why) => why,
            Ok(other) => format!("the tagger sent {other:?}"),
        };
        // It may be in a bad way after an error.
        state.process = None;
        if device == Device::Graphics {
            state.failures += 1;
            if state.failures >= CHANCES {
                state.given_up = Some(why.clone());
            }
        }
        Err(why)
    }

    /// Starts a process with the model loaded, on the graphics card unless that
    /// has been given up.
    fn start(&self, state: &mut State) -> Result<Process, String> {
        loop {
            let device = match state.given_up {
                None => Device::Graphics,
                Some(_) => Device::Processor,
            };
            let mut process = Process::start(&self.launch, &self.model, device)
                .map_err(|error| format!("the tagger could not be started: {error}"))?;
            self.shared.pid.store(process.child.id(), Ordering::SeqCst);
            *lock(&self.shared.device) = Some(device);
            let why = match process.reply() {
                Ok(Reply::Ready) => return Ok(process),
                Ok(Reply::Broken(why)) => return Err(why),
                Ok(Reply::NoDevice(why)) | Err(why) => why,
                Ok(other) => format!("the tagger sent {other:?}"),
            };
            if device == Device::Processor {
                return Err(why);
            }
            state.given_up = Some(why);
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        {
            let mut state = lock(&self.shared.state);
            state.closed = true;
            state.process = None;
        }
        self.shared.changed.notify_all();
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}

/// Stops the process once it has been idle for `idle`.
fn watch(shared: &Shared, idle: Duration) {
    let mut state = lock(&shared.state);
    while !state.closed {
        let left = state
            .used
            .filter(|_| state.process.is_some())
            .map(|used| idle.saturating_sub(used.elapsed()));
        state = match left {
            Some(Duration::ZERO) => {
                state.process = None;
                state
            }
            Some(left) => {
                shared
                    .changed
                    .wait_timeout(state, left)
                    .unwrap_or_else(|poison| poison.into_inner())
                    .0
            }
            None => shared
                .changed
                .wait(state)
                .unwrap_or_else(|poison| poison.into_inner()),
        };
    }
}
