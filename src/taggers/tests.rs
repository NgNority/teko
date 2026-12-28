use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::download::Progress;
use super::*;
use crate::autotag::{Model, SETTINGS};
use crate::testing::TempDir;

/// What the server does with one request instead of answering it properly.
#[derive(Clone)]
enum Fault {
    /// Closes the connection after this much of the body.
    Cut(usize),
    /// Sends this much of the body, then nothing.
    Stall(usize),
    /// Sends the whole file though only the end was asked for.
    IgnoreRange,
    Status(u16),
    /// Sends the request on to another address, as Hugging Face does.
    Redirect,
    /// Answers with these bytes as the whole file.
    Instead(Vec<u8>),
}

#[derive(Default)]
struct Served {
    files: HashMap<String, Vec<u8>>,
    /// Taken one a request, by file name.
    faults: HashMap<String, VecDeque<Fault>>,
    /// The head of each request.
    requests: Vec<String>,
}

/// A small web server on this computer.
struct Server {
    address: String,
    served: Arc<Mutex<Served>>,
}

impl Server {
    fn new(files: &[(&str, &[u8])]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let served = Arc::new(Mutex::new(Served {
            files: files
                .iter()
                .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
                .collect(),
            ..Served::default()
        }));
        let shared = Arc::clone(&served);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = Arc::clone(&shared);
                thread::spawn(move || answer(stream, &shared));
            }
        });
        Self { address, served }
    }

    fn fault(&self, file: &str, faults: &[Fault]) {
        let mut served = self.served.lock().unwrap();
        served
            .faults
            .entry(file.to_owned())
            .or_default()
            .extend(faults.iter().cloned());
    }

    fn requests(&self) -> Vec<String> {
        self.served.lock().unwrap().requests.clone()
    }

    /// Where the download of each request for `file` started.
    fn starts(&self, file: &str) -> Vec<usize> {
        self.requests()
            .iter()
            .filter(|head| head.lines().next().unwrap().contains(file))
            .map(|head| range_start(head).unwrap_or(0))
            .collect()
    }
}

fn range_start(head: &str) -> Option<usize> {
    head.to_ascii_lowercase().lines().find_map(|line| {
        line.strip_prefix("range: bytes=")?
            .strip_suffix('-')?
            .parse()
            .ok()
    })
}

fn answer(mut stream: TcpStream, served: &Mutex<Served>) {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let path = head.split_whitespace().nth(1).unwrap().to_owned();
    let name = path.rsplit('/').next().unwrap();

    let (fault, file) = {
        let mut served = served.lock().unwrap();
        served.requests.push(head.clone());
        let fault = served.faults.get_mut(name).and_then(VecDeque::pop_front);
        (fault, served.files.get(name).cloned())
    };
    let reply = |stream: &mut TcpStream, status: &str, headers: &str, body: &[u8], send: usize| {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&body[..send.min(body.len())]);
    };
    match &fault {
        Some(Fault::Status(status)) => {
            return reply(&mut stream, &format!("{status} No"), "", b"", 0);
        }
        Some(Fault::Redirect) => {
            let header = format!("Location: /elsewhere{path}\r\n");
            return reply(&mut stream, "302 Found", &header, b"", 0);
        }
        Some(Fault::Instead(body)) => {
            return reply(&mut stream, "200 OK", "", body, body.len());
        }
        _ => {}
    }
    let Some(file) = file else {
        return reply(&mut stream, "404 Not Found", "", b"", 0);
    };
    let start = match fault {
        Some(Fault::IgnoreRange) => None,
        _ => range_start(&head),
    };
    let (status, headers, body) = match start {
        Some(start) => (
            "206 Partial Content",
            format!(
                "Content-Range: bytes {start}-{}/{}\r\n",
                file.len() - 1,
                file.len()
            ),
            &file[start..],
        ),
        None => ("200 OK", String::new(), &file[..]),
    };
    let send = match fault {
        Some(Fault::Cut(sent) | Fault::Stall(sent)) => sent,
        _ => body.len(),
    };
    reply(&mut stream, status, &headers, body, send);
    if matches!(fault, Some(Fault::Stall(_))) {
        // Until the other end gives up.
        let _ = stream.read(&mut byte);
    }
}

const MODEL: &str = "model.onnx";
const SMALL: &str = "model_small.onnx";
const TAGS: &str = "tags.txt";

fn bytes(length: usize, seed: u8) -> Vec<u8> {
    (0..length)
        .map(|at| (at % 251) as u8 ^ seed)
        .collect::<Vec<_>>()
}

fn model() -> Vec<u8> {
    bytes(900_000, 1)
}

fn tags() -> Vec<u8> {
    bytes(5_000, 3)
}

fn file(name: &'static str, contents: &[u8]) -> File {
    let sha256: String = Sha256::digest(contents)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    File {
        name,
        bytes: contents.len() as u64,
        sha256: sha256.leak(),
    }
}

/// A tagger of a model and a list of tags, with another model for computers
/// without a graphics card.
fn tagger() -> &'static Tagger {
    Box::leak(Box::new(Tagger {
        id: "test",
        name: "Test tagger",
        kind: Kind::Anime,
        description: "",
        repository: "someone/test",
        version: "abc123",
        model: file(MODEL, &model()),
        model_without_graphics: Some(file(SMALL, &bytes(400_000, 2))),
        other: Box::leak(Box::new([file(TAGS, &tags())])),
        settings: "tags = tags.txt\n",
    }))
}

fn server() -> Server {
    Server::new(&[
        (MODEL, &model()),
        (SMALL, &bytes(400_000, 2)),
        (TAGS, &tags()),
    ])
}

const WAITS: [Duration; 3] = [Duration::from_millis(5); 3];

fn store(folder: &TempDir, server: &Server) -> Store {
    let mut store = Store::new(folder.path().join("taggers"));
    store.server.clone_from(&server.address);
    store.waits = &WAITS;
    store.silence = Duration::from_millis(500);
    store
}

fn until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(30), "took too long");
        thread::sleep(Duration::from_millis(5));
    }
}

fn finish(download: &Download) -> State {
    until(|| download.progress().state.over());
    download.progress().state
}

fn download(store: &Store, tagger: &'static Tagger) -> State {
    finish(&Download::start(store, tagger, true, || {}))
}

/// The download of `tagger` is complete and right.
fn assert_downloaded(store: &Store, tagger: &'static Tagger) {
    let folder = store.path(tagger).expect("not downloaded");
    assert_eq!(fs::read(folder.join(MODEL)).unwrap(), model());
    assert_eq!(fs::read(folder.join(TAGS)).unwrap(), tags());
    let mut names: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, [MODEL, SETTINGS, TAGS]);
    assert_eq!(store.unfinished(tagger), 0);
    assert!(!store.partial(tagger).exists());
}

#[test]
fn downloads_a_tagger_with_its_settings() {
    let folder = TempDir::new("download-whole");
    let (server, tagger) = (server(), tagger());
    let store = store(&folder, &server);
    let told = Arc::new(Mutex::new(0));
    let count = Arc::clone(&told);
    let first = Download::start(&store, tagger, true, move || *count.lock().unwrap() += 1);

    assert_eq!(finish(&first), State::Done);
    assert_downloaded(&store, tagger);
    let progress: Progress = first.progress();
    assert_eq!(progress.done, progress.total);
    assert_eq!(progress.percent(), 100);
    assert!(*told.lock().unwrap() > 0);
    assert_eq!(
        fs::read_to_string(store.path(tagger).unwrap().join(SETTINGS)).unwrap(),
        "name = Test tagger\nversion = abc123\nmodel = model.onnx\ntags = tags.txt\n"
    );
    // Asking again fetches nothing.
    assert_eq!(download(&store, tagger), State::Done);
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn takes_the_other_model_without_a_graphics_card() {
    let folder = TempDir::new("download-no-graphics");
    let (server, tagger) = (server(), tagger());
    let store = store(&folder, &server);
    let download = Download::start(&store, tagger, false, || {});

    assert_eq!(finish(&download), State::Done);
    let folder = store.path(tagger).unwrap();
    assert!(folder.join(SMALL).exists() && !folder.join(MODEL).exists());
    let settings = fs::read_to_string(folder.join(SETTINGS)).unwrap();
    assert!(
        settings.contains("model = model_small.onnx\n"),
        "{settings}"
    );
}

#[test]
fn sends_nothing_but_plain_requests_for_the_files() {
    let folder = TempDir::new("download-plain");
    let (server, tagger) = (server(), tagger());
    server.fault(MODEL, &[Fault::Cut(1000)]);

    assert_eq!(download(&store(&folder, &server), tagger), State::Done);
    let requests = server.requests();
    assert_eq!(
        requests[0].lines().next().unwrap(),
        "GET /someone/test/resolve/abc123/model.onnx HTTP/1.1"
    );
    for head in requests {
        for line in head.lines().skip(1).filter(|line| !line.is_empty()) {
            let (name, value) = line.split_once(": ").unwrap();
            match name.to_ascii_lowercase().as_str() {
                "user-agent" => assert_eq!(value, "booru-manager"),
                "accept" => assert_eq!(value, "*/*"),
                "host" | "range" => {}
                _ => panic!("sent {line}"),
            }
        }
    }
}

#[test]
fn carries_on_after_a_lost_connection() {
    let folder = TempDir::new("download-lost");
    let (server, tagger) = (server(), tagger());
    // More drops than there are tries, but each one gets further.
    server.fault(
        MODEL,
        &[
            Fault::Cut(100_000),
            Fault::Cut(100_000),
            Fault::Cut(100_000),
            Fault::Stall(100_000),
            Fault::Cut(100_000),
        ],
    );
    let store = store(&folder, &server);

    assert_eq!(download(&store, tagger), State::Done);
    assert_downloaded(&store, tagger);
    assert_eq!(
        server.starts(MODEL),
        [0, 100_000, 200_000, 300_000, 400_000, 500_000]
    );
}

#[test]
fn carries_on_where_it_stopped_after_a_restart() {
    let folder = TempDir::new("download-restart");
    let (server, tagger) = (server(), tagger());
    server.fault(MODEL, &[Fault::Stall(300_000)]);
    let store = store(&folder, &server);
    let first = Download::start(&store, tagger, true, || {});
    until(|| first.progress().done == 300_000);
    assert_eq!(first.progress().percent(), 33);
    drop(first);

    // Not taken for a downloaded one meanwhile.
    assert_eq!(store.path(tagger), None);
    assert!(store.unfinished(tagger) >= 300_000);
    let second = Download::start(&store, tagger, true, || {});
    assert_eq!(finish(&second), State::Done);
    assert_downloaded(&store, tagger);
    assert_eq!(server.starts(MODEL), [0, 300_000]);
}

#[test]
fn starts_a_file_again_if_the_server_sends_it_whole() {
    let folder = TempDir::new("download-whole-again");
    let (server, tagger) = (server(), tagger());
    server.fault(MODEL, &[Fault::Cut(300_000), Fault::IgnoreRange]);
    let store = store(&folder, &server);

    assert_eq!(download(&store, tagger), State::Done);
    assert_downloaded(&store, tagger);
}

#[test]
fn keeps_its_place_through_a_redirect() {
    let folder = TempDir::new("download-redirect");
    let (server, tagger) = (server(), tagger());
    server.fault(MODEL, &[Fault::Cut(300_000), Fault::Redirect]);
    let store = store(&folder, &server);

    assert_eq!(download(&store, tagger), State::Done);
    assert_downloaded(&store, tagger);
    assert_eq!(server.starts(MODEL), [0, 300_000, 300_000]);
}

#[test]
fn tries_again_when_the_server_is_busy() {
    let folder = TempDir::new("download-busy");
    let (server, tagger) = (server(), tagger());
    server.fault(MODEL, &[Fault::Status(503), Fault::Status(429)]);
    let store = store(&folder, &server);

    assert_eq!(download(&store, tagger), State::Done);
    assert_downloaded(&store, tagger);
}

#[test]
fn says_there_is_no_connection_and_keeps_what_arrived() {
    let folder = TempDir::new("download-offline");
    let (server, tagger) = (server(), tagger());
    server.fault(MODEL, &[Fault::Cut(300_000)]);
    let again = [Fault::Cut(0), Fault::Cut(0), Fault::Cut(0), Fault::Cut(0)];
    server.fault(MODEL, &again);
    let mut store = store(&folder, &server);

    let State::Failed(failure) = download(&store, tagger) else {
        panic!("did not fail");
    };
    assert!(
        matches!(failure, Failure::NoConnection { .. }),
        "{failure:?}"
    );
    assert!(
        failure
            .to_string()
            .contains("Check your internet connection")
    );
    assert_eq!(store.path(tagger), None);
    assert!(store.unfinished(tagger) >= 300_000);

    // A server that is not there at all.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    store.server = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let state = download(&store, tagger);
    assert!(
        matches!(state, State::Failed(Failure::NoConnection { .. })),
        "{state:?}"
    );
    assert!(store.unfinished(tagger) >= 300_000);
}

#[test]
fn says_that_nothing_is_arriving_while_it_is_still_trying() {
    let folder = TempDir::new("download-stalled");
    let (server, tagger) = (server(), tagger());
    server.fault(MODEL, &[Fault::Stall(300_000)]);
    let mut store = store(&folder, &server);
    store.silence = Duration::from_secs(2);
    store.quiet = Duration::from_millis(100);
    let first = Download::start(&store, tagger, true, || {});

    until(|| first.progress().done == 300_000);
    until(|| first.stalled().is_some());
    let words = first.stalled().unwrap();
    assert!(
        words.starts_with("Nothing is arriving from 127.0.0.1"),
        "{words}"
    );
    assert_eq!(first.progress().state, State::Downloading);
    // It carries on by itself, and then has nothing to say.
    assert_eq!(finish(&first), State::Done);
    assert_eq!(first.stalled(), None);
}

#[test]
fn says_what_went_wrong_in_plain_words() {
    let lost = Failure::NoConnection {
        server: "example.org".to_owned(),
    };
    assert_eq!(
        lost.to_string(),
        "No connection to example.org. Check your internet connection and try again. \
         What has been downloaded is kept."
    );
    for code in [
        std::io::ErrorKind::PermissionDenied,
        std::io::ErrorKind::ReadOnlyFilesystem,
        std::io::ErrorKind::Other,
    ] {
        let words = Failure::file(code.into()).to_string();
        assert!(words.starts_with("Could not save or delete the tagger's files. "));
        assert!(!words.contains("error"), "{words}");
    }
}

#[test]
fn a_download_that_never_began_takes_no_room() {
    let folder = TempDir::new("download-never");
    let (server, tagger) = (server(), tagger());
    server.fault(MODEL, &[Fault::Status(404)]);
    let store = store(&folder, &server);

    let State::Failed(_) = download(&store, tagger) else {
        panic!("did not fail");
    };
    assert_eq!(store.unfinished(tagger), 0);
}

#[test]
fn leaves_out_a_model_that_an_earlier_version_of_the_app_chose() {
    let folder = TempDir::new("download-old-model");
    let (server, tagger) = (server(), tagger());
    let store = store(&folder, &server);
    let partial = store.partial(tagger);
    fs::create_dir_all(&partial).unwrap();
    fs::write(partial.join("version"), tagger.version).unwrap();
    for name in ["old.onnx", "old.onnx.part"] {
        fs::write(partial.join(name), [0; 30]).unwrap();
    }

    assert_eq!(download(&store, tagger), State::Done);
    assert_downloaded(&store, tagger);
}

#[test]
fn cancelling_removes_what_arrived() {
    let folder = TempDir::new("download-cancel");
    let (server, tagger) = (server(), tagger());
    server.fault(MODEL, &[Fault::Stall(300_000)]);
    let store = store(&folder, &server);
    let first = Download::start(&store, tagger, true, || {});
    until(|| first.progress().done == 300_000);
    assert_eq!(store.delete(tagger), Err(Failure::Busy));
    first.cancel();
    assert_eq!(first.progress().state, State::Cancelled);

    until(|| !store.partial(tagger).exists());
    assert_eq!(store.path(tagger), None);
    // Asked for again at once, it starts from the beginning.
    assert_eq!(download(&store, tagger), State::Done);
    assert_downloaded(&store, tagger);
    assert_eq!(server.starts(MODEL), [0, 0]);
}

#[test]
fn never_uses_a_file_with_the_wrong_checksum() {
    let folder = TempDir::new("download-checksum");
    let (server, tagger) = (server(), tagger());
    server.fault(TAGS, &[Fault::Instead(bytes(5_000, 9))]);
    let store = store(&folder, &server);

    let state = download(&store, tagger);
    let wrong = Failure::WrongFile {
        file: TAGS.to_owned(),
    };
    assert_eq!(state, State::Failed(wrong));
    assert_eq!(store.path(tagger), None);
    let partial = store.partial(tagger);
    assert!(!partial.join(TAGS).exists() && !partial.join("tags.txt.part").exists());

    // Only the wrong file is fetched again.
    assert_eq!(download(&store, tagger), State::Done);
    assert_downloaded(&store, tagger);
    assert_eq!(server.starts(MODEL), [0]);
}

#[test]
fn refuses_a_file_of_another_size() {
    let folder = TempDir::new("download-size");
    let (server, tagger) = (server(), tagger());
    for size in [4_000, 6_000] {
        server.fault(TAGS, &[Fault::Instead(bytes(size, 3))]);
        let state = download(&store(&folder, &server), tagger);
        assert!(
            matches!(state, State::Failed(Failure::WrongFile { .. })),
            "{state:?}"
        );
    }
}

#[test]
fn says_when_a_file_is_gone() {
    let folder = TempDir::new("download-gone");
    let tagger = tagger();
    let server = Server::new(&[(MODEL, &model())]);
    let store = store(&folder, &server);

    let State::Failed(failure) = download(&store, tagger) else {
        panic!("did not fail");
    };
    assert!(
        failure
            .to_string()
            .starts_with("tags.txt is no longer on 127.0.0.1")
    );
    assert_eq!(store.path(tagger), None);
    // Not asked for over and over.
    assert_eq!(server.starts(TAGS), [0]);
}

#[test]
fn checks_the_free_space_first() {
    let folder = TempDir::new("download-space");
    let (server, tagger) = (server(), tagger());
    let mut store = store(&folder, &server);
    store.free_space = |_| Ok(100_000_000);

    let State::Failed(failure) = download(&store, tagger) else {
        panic!("did not fail");
    };
    assert_eq!(
        failure,
        Failure::DiskFull {
            short: Some(905_000)
        }
    );
    assert_eq!(
        failure.to_string(),
        "Not enough free disk space: 1 MB more is needed."
    );
    assert_eq!(server.requests(), Vec::<String>::new());
}

#[test]
fn knows_how_much_room_the_disk_has() {
    let folder = TempDir::new("download-free");
    assert!(super::space::free(folder.path()).unwrap() > 0);
}

/// `/dev/full` takes no bytes, like a disk with no room.
#[cfg(target_os = "linux")]
#[test]
fn says_when_the_disk_fills_up() {
    let folder = TempDir::new("download-full");
    let (server, tagger) = (server(), tagger());
    let store = store(&folder, &server);
    let partial = store.partial(tagger);
    fs::create_dir_all(&partial).unwrap();
    std::os::unix::fs::symlink("/dev/full", partial.join("model.onnx.part")).unwrap();

    let state = download(&store, tagger);
    assert_eq!(state, State::Failed(Failure::DiskFull { short: None }));
    assert_eq!(store.path(tagger), None);
    assert!(partial.exists());
}

#[test]
fn lists_and_deletes_what_is_downloaded() {
    let folder = TempDir::new("download-list");
    let store = Store::new(folder.path().join("taggers"));
    assert_eq!(store.downloaded(), []);
    assert_eq!(store.delete(&BUILT_IN[0]), Ok(()));

    for (tagger, size) in [(&BUILT_IN[0], 10), (&BUILT_IN[3], 20)] {
        fs::create_dir_all(store.complete(tagger)).unwrap();
        fs::write(store.complete(tagger).join("model"), bytes(size, 0)).unwrap();
    }
    fs::create_dir_all(store.partial(&BUILT_IN[2])).unwrap();
    fs::write(store.partial(&BUILT_IN[2]).join("model.part"), [0; 30]).unwrap();

    let downloaded: Vec<Downloaded> = store.downloaded();
    let listed: Vec<_> = downloaded
        .iter()
        .map(|downloaded| (downloaded.tagger.id, downloaded.bytes))
        .collect();
    assert_eq!(listed, [("wd-canary", 10), ("joytag", 20)]);
    assert_eq!(store.unfinished(&BUILT_IN[2]), 30);

    for tagger in [&BUILT_IN[0], &BUILT_IN[2]] {
        assert_eq!(store.delete(tagger), Ok(()));
        assert_eq!(store.path(tagger), None);
        assert_eq!(store.unfinished(tagger), 0);
        assert!(!store.deleting(tagger).exists());
    }
    assert_eq!(store.downloaded().len(), 1);
}

#[test]
fn the_built_in_list_is_in_order() {
    for tagger in &BUILT_IN {
        assert!(!tagger.id.contains('.'), "{}", tagger.id);
        assert_eq!(
            BUILT_IN
                .iter()
                .filter(|other| other.id == tagger.id)
                .count(),
            1
        );
        assert_eq!(tagger.version.len(), 40, "{}", tagger.id);
        for file in tagger.files(true).chain(tagger.files(false)) {
            assert!(
                file.sha256.len() == 64
                    && file
                        .sha256
                        .bytes()
                        .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f')),
                "{}",
                file.name
            );
        }
        // Every list of tags the settings name is downloaded.
        for line in tagger.settings.lines() {
            let (key, value) = line.split_once(" = ").expect("not `key = value`");
            if matches!(key, "tags" | "thresholds") {
                assert!(tagger.other.iter().any(|file| file.name == value), "{line}");
            }
        }
    }
    // The first of each kind is the one to start with.
    let first = |kind| {
        BUILT_IN
            .iter()
            .find(|tagger| tagger.kind == kind)
            .unwrap()
            .id
    };
    assert_eq!(first(Kind::Anime), "wd-canary");
    assert_eq!(first(Kind::General), "ram-plus");
}

/// On Windows that file is faster on a graphics card too. On a Mac it makes the
/// grid stutter.
#[test]
fn pixai_takes_the_model_that_suits_the_system() {
    let pixai = BUILT_IN
        .iter()
        .find(|tagger| tagger.id == "pixai-v1")
        .unwrap();
    let with_graphics = if cfg!(windows) {
        "model_fp16_mha.onnx"
    } else {
        "model_fp16.onnx"
    };
    assert_eq!(pixai.model(true).name, with_graphics);
    assert_eq!(pixai.model(false).name, "model_fp16_mha.onnx");
}

/// Downloads every file of every tagger from Hugging Face, about 6 GB, into
/// the folder named by `BM_TAGGERS`:
///
/// `BM_TAGGERS=<folder> cargo test --release real_download -- --ignored --nocapture`
#[test]
#[ignore = "downloads several gigabytes"]
fn real_download() {
    let folder = std::env::var_os("BM_TAGGERS").expect("set BM_TAGGERS to a folder");
    let folder = std::path::PathBuf::from(folder);
    let with = Store::new(folder.join("taggers"));
    let without = Store::new(folder.join("taggers-without-graphics"));
    let mut wanted: Vec<_> = BUILT_IN
        .iter()
        .map(|tagger| (&with, tagger, true))
        .collect();
    wanted.extend(
        BUILT_IN
            .iter()
            .filter(|tagger| tagger.model_without_graphics.is_some())
            .map(|tagger| (&without, tagger, false)),
    );
    for (store, tagger, graphics) in wanted {
        let start = Instant::now();
        let download = Download::start(store, tagger, graphics, || {});
        let mut shown = 0;
        while !download.progress().state.over() {
            let percent = download.progress().percent();
            if percent >= shown + 10 {
                shown = percent;
                println!("{}: {percent}%", tagger.id);
            }
            thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(download.progress().state, State::Done, "{}", tagger.id);
        println!(
            "{}: {} bytes, every checksum right, in {:.0} s",
            tagger.id,
            tagger.download_bytes(graphics),
            start.elapsed().as_secs_f32()
        );
    }
}

/// The settings files that downloads write are ones the app can run.
#[test]
fn every_built_in_tagger_has_settings_that_are_read() {
    for tagger in &BUILT_IN {
        for graphics in [true, false] {
            let dir = TempDir::new(&format!("built-in-{}-{graphics}", tagger.id));
            for file in tagger.files(graphics) {
                let text = match file.name {
                    "selected_tags.csv" => "tag_id,name,category,count\n0,sky,0,1\n1,general,9,1\n",
                    "ram_tag_list_threshold.txt" => "0.5\n0.5\n",
                    _ => "sky\ncat\n",
                };
                fs::write(dir.path().join(file.name), text).unwrap();
            }
            let settings = tagger.settings_file(graphics);
            fs::write(dir.path().join(SETTINGS), settings).unwrap();
            let model = Model::open(dir.path()).unwrap();
            assert_eq!(
                (model.name(), model.version()),
                (tagger.name, tagger.version)
            );
        }
    }
}

#[test]
fn sizes_are_given_in_gigabytes() {
    let sizes: Vec<String> = BUILT_IN
        .iter()
        .map(|tagger| gigabytes(tagger.download_bytes(true)))
        .collect();
    assert_eq!(sizes, ["0.7 GB", "1 GB", "1.9 GB", "0.4 GB"]);
    assert_eq!(gigabytes(0), "0 GB");
    assert_eq!(gigabytes(1), "0.1 GB");
    assert_eq!(gigabytes(12_345_000_000), "12.3 GB");
}
