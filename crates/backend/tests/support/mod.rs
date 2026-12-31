//! Talks to a backend the way the interface does. Used by all the tests of this crate.
#![allow(dead_code, reason = "each test file uses its own part of this")]

use protocol::{Event, Failure, RealPlace, Request, Response, Snapshot, Stamp, ToBackend, ToUi, frame};
use std::collections::{HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{fs, thread};

/// How long a test waits for something that must happen. Only a broken backend takes this long, however slow the machine is.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// Whether the installed Node gives us the counts we need.
pub fn node_reports() -> bool {
    let bytes = std::process::Command::new("node").arg("--version").output().unwrap().stdout;
    let version = semver::Version::parse(String::from_utf8(bytes).unwrap().trim().trim_start_matches('v')).unwrap();
    matches!((version.major, version.minor), (22, 15..) | (23, 9..) | (24.., _))
}

/// Runs a backend between two pipes, as the program does.
pub fn run_backend(input: impl Read, mut output: impl Write + Send + 'static) -> io::Result<()> {
    backend::run(input, move |message| frame::write_frame(&mut output, message))
}

/// The interface's side of the two pipes.
pub struct Interface {
    /// Dropping this is how an interface ends the backend.
    output: Option<Box<dyn Write>>,
    received: Receiver<ToUi>,
    /// News that arrived while waiting for something else.
    pub news: VecDeque<Event>,
    answers: Vec<(u64, Result<Response, Failure>)>,
    /// Every request that was answered, also if the test has taken the answer already.
    answered: HashSet<u64>,
    last_id: u64,
}

impl Interface {
    /// Starts a backend on a thread. The receiver gets the result of `backend::run`.
    pub fn with_backend() -> (Self, Receiver<io::Result<()>>) {
        let (backend_input, to_backend) = io::pipe().unwrap();
        let (from_backend, backend_output) = io::pipe().unwrap();
        let (ended, end) = mpsc::channel();
        thread::spawn(move || {
            let _ = ended.send(run_backend(backend_input, backend_output));
        });
        (Self::new(to_backend, from_backend), end)
    }

    pub fn new(to_backend: impl Write + 'static, mut from_backend: impl Read + Send + 'static) -> Self {
        let (sender, received) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(message)) = frame::read_frame(&mut from_backend) {
                let _ = sender.send(message);
            }
        });
        Self {
            output: Some(Box::new(to_backend)),
            received,
            news: VecDeque::new(),
            answers: Vec::new(),
            answered: HashSet::new(),
            last_id: 0,
        }
    }

    pub fn send(&mut self, message: &ToBackend) {
        frame::write_frame(self.output.as_mut().unwrap(), message).unwrap();
    }

    pub fn request(&mut self, body: Request) -> u64 {
        self.last_id += 1;
        self.send(&ToBackend::Request { id: self.last_id, body });
        self.last_id
    }

    /// Waits for the answer to one request.
    pub fn answer(&mut self, id: u64) -> Result<Response, Failure> {
        loop {
            if let Some(index) = self.answers.iter().position(|(answered, _)| *answered == id) {
                return self.answers.remove(index).1;
            }
            self.receive();
        }
    }

    pub fn ask(&mut self, body: Request) -> Result<Response, Failure> {
        let id = self.request(body);
        self.answer(id)
    }

    pub fn open(&mut self, folder: &Path, trusted: bool) {
        let request = Request::OpenFolder { path: text_of(folder), trusted, chosen: Vec::new(), history: None };
        assert_eq!(self.ask(request), Ok(Response::Done));
    }

    /// All files that the backend finds in a folder, sorted, and whether there are more.
    #[track_caller]
    pub fn list(&mut self, folder: &Path) -> (Vec<String>, bool) {
        let id = self.request(Request::ListFiles { path: text_of(folder) });
        let Ok(Response::Paths { more, .. }) = self.answer(id) else { panic!("{} is not listed", folder.display()) };
        let mut found = Vec::new();
        self.news.retain(|event| match event {
            Event::Paths { id: of, paths } if *of == id => {
                found.extend(paths.clone());
                false
            }
            _ => true,
        });
        found.sort();
        (found, more)
    }

    pub fn save(&mut self, path: &Path, text: &str, expected: Option<Stamp>) -> Result<Response, Failure> {
        self.ask(save_request(path, text, expected))
    }

    /// Takes the next piece of news, and waits for it if there is none yet.
    pub fn next_news(&mut self) -> Event {
        while self.news.is_empty() {
            self.receive();
        }
        self.news.pop_front().unwrap()
    }

    /// Skips news until some arrives that the test waits for.
    pub fn wait_for(&mut self, mut wanted: impl FnMut(&Event) -> bool) -> Event {
        loop {
            let event = self.next_news();
            if wanted(&event) {
                return event;
            }
        }
    }

    pub fn close(&mut self) {
        self.output = None;
    }

    /// Ends the backend and waits until it has stopped. A test that uses its folder again needs that.
    pub fn end(mut self, end: Receiver<io::Result<()>>) {
        self.close();
        end.recv_timeout(PATIENCE).expect("the backend did not end").unwrap();
    }

    /// Whether a request has been answered already, without waiting for that.
    pub fn is_answered(&mut self, id: u64) -> bool {
        self.has_news();
        self.answered.contains(&id)
    }

    /// Whether more news is here already, without waiting for any.
    pub fn has_news(&mut self) -> bool {
        while let Ok(message) = self.received.try_recv() {
            self.keep(message);
        }
        !self.news.is_empty()
    }

    fn receive(&mut self) {
        let message = self.received.recv_timeout(PATIENCE).expect("the backend said nothing more");
        self.keep(message);
    }

    fn keep(&mut self, message: ToUi) {
        match message {
            ToUi::Event(event) => self.news.push_back(event),
            ToUi::Response { id, result } => {
                assert!((1..=self.last_id).contains(&id), "an answer to a request that was never made: {id}");
                assert!(self.answered.insert(id), "two answers to request {id}");
                self.answers.push((id, result));
            }
        }
    }
}

pub fn save_request(path: &Path, text: &str, expected: Option<Stamp>) -> Request {
    Request::Save { snapshot: Snapshot { path: text_of(path), version: 7, text: text.into() }, expected }
}

/// Waits until a save of `file` has made its temporary file, or is over already. Before it, the file had `old_size` bytes.
pub fn wait_for_writing(file: &Path, old_size: u64) {
    let start = Instant::now();
    while names_in(file.parent().unwrap()).len() < 2 && fs::metadata(file).unwrap().len() == old_size {
        assert!(start.elapsed() < PATIENCE, "nothing was written");
    }
}

pub fn saved(text: &str) -> Result<Response, Failure> {
    Ok(Response::Saved { version: 7, stamp: stamp(text) })
}

pub fn stamp(text: &str) -> Stamp {
    Stamp::of(text.as_bytes())
}

/// The stamp of a file that holds `text`, as things are on the disk now: with the place where it really is if a link leads there.
pub fn stamp_at(path: &Path, text: &str) -> Stamp {
    Stamp::of_file(&RealPlace::of(path).unwrap(), text.as_bytes())
}

/// The path as the backend writes it. On Windows this turns `/` into `\\`.
pub fn text_of(path: &Path) -> String {
    path.components().collect::<PathBuf>().into_os_string().into_string().unwrap()
}

/// Makes an empty folder for one test. What an earlier run left there is deleted, even if that run was stopped halfway.
pub fn empty_folder(name: &str) -> PathBuf {
    let folder = PathBuf::from(text_of(&Path::new(env!("CARGO_TARGET_TMPDIR")).join("backend").join(name)));
    #[cfg(unix)]
    open_folders(&folder);
    if let Err(error) = fs::remove_dir_all(&folder) {
        assert_eq!(error.kind(), io::ErrorKind::NotFound, "{}: {error}", folder.display());
    }
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// Gives back the right to open every folder in this one when the test ends, also if it fails. Otherwise `cargo clean` could not
/// delete them.
#[cfg(unix)]
pub struct OpenAgain<'a>(pub &'a Path);

#[cfg(unix)]
impl Drop for OpenAgain<'_> {
    fn drop(&mut self) {
        open_folders(self.0);
    }
}

/// Some tests take away the right to change a folder, and then nobody can delete what is in it.
#[cfg(unix)]
fn open_folders(folder: &Path) {
    let _ = fs::set_permissions(folder, std::os::unix::fs::PermissionsExt::from_mode(0o755));
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        // A link is not a folder here, so nothing outside is touched.
        if entry.file_type().unwrap().is_dir() {
            open_folders(&entry.path());
        }
    }
}

/// The names in a folder, sorted.
pub fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> =
        fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}
