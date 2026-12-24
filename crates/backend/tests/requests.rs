//! Who may ask for what, and how the backend ends.

mod support;

use protocol::{
    DebugRequest, Failure, GitRequest, LanguageAsk, MAX_MESSAGE_BYTES, Place, Request, Response, ToBackend, frame,
};
use std::io::{self, Write};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use support::{Interface, PATIENCE, empty_folder, save_request, text_of};
use text::Point;

/// One request for each kind of tool that could run code from the opened folder.
fn tool_requests() -> [Request; 3] {
    let at = Place { path: "/a.py".into(), version: 1, point: Point { line: 0, utf16: 0 } };
    [
        Request::Language { at, ask: LanguageAsk::Complete },
        Request::Git(GitRequest::Status),
        Request::Debug(DebugRequest::Stop),
    ]
}

#[test]
fn tools_are_refused_until_the_open_folder_is_trusted() {
    let trusted = empty_folder("trusted");
    let stranger = empty_folder("stranger");
    std::fs::write(stranger.join("file.txt"), "text").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    let answers = |interface: &mut Interface| tool_requests().map(|request| interface.ask(request));
    let refused = [Err(Failure::Untrusted), Err(Failure::Untrusted), Err(Failure::Untrusted)];

    assert_eq!(answers(&mut interface), refused, "no folder is open");
    interface.open(&stranger, false);
    assert_eq!(answers(&mut interface), refused);
    // Looking at the files of a stranger is safe.
    let path = text_of(&stranger.join("file.txt"));
    assert!(matches!(interface.ask(Request::ReadFile { path }), Ok(Response::File { .. })));

    interface.open(&trusted, true);
    for answer in answers(&mut interface) {
        assert!(matches!(answer, Err(Failure::Unsupported(_))), "{answer:?}");
    }
    // Trust belongs to one folder. It does not carry over to the next.
    interface.open(&stranger, false);
    assert_eq!(answers(&mut interface), refused);
}

#[test]
fn opening_something_that_is_not_a_folder_fails() {
    let folder = empty_folder("not-a-folder");
    std::fs::write(folder.join("file.txt"), "").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    for name in ["missing", "file.txt"] {
        let path = text_of(&folder.join(name));
        let answer = interface.ask(Request::OpenFolder { path: path.clone(), trusted: false });
        assert!(matches!(&answer, Err(Failure::Failed(reason)) if reason.contains(&path)), "{answer:?}");
    }
}

#[test]
fn an_answer_too_large_to_send_becomes_a_failure() {
    let (mut interface, _end) = Interface::with_backend();
    // The request just fits into a message. The answer repeats the path and adds a reason, so it does not.
    let request = |path: String| Request::ReadFile { path };
    let empty = serde_json::to_vec(&ToBackend::Request { id: 1, body: request(String::new()) }).unwrap();
    let answer = interface.ask(request("x".repeat(MAX_MESSAGE_BYTES - empty.len())));
    assert!(matches!(&answer, Err(Failure::Failed(reason)) if reason.contains("too large")), "wrong answer");
    // The pipe still works.
    assert!(matches!(interface.ask(request("/missing".into())), Err(Failure::Failed(_))));
}

#[test]
fn input_that_makes_no_sense_ends_the_backend_with_an_error() {
    let result = backend::run(&b"\x02\0\0\0{]"[..], io::sink());
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
}

/// A pipe that nobody reads: a write to it never ends.
struct Stuck;

impl Write for Stuck {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        loop {
            thread::park();
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A pipe whose reader is gone.
struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Runs a backend to its end, with so many requests that every worker has to wait for the output. Returns how long it took.
fn time_to_end(folder_name: &str, output: impl Write + Send + 'static) -> Duration {
    let mut input = Vec::new();
    let mut requests = vec![Request::OpenFolder { path: text_of(&empty_folder(folder_name)), trusted: true }];
    for _ in 0..100 {
        requests.extend(tool_requests());
        requests.push(Request::ReadFile { path: "/missing".into() });
    }
    for (body, id) in requests.into_iter().zip(1..) {
        frame::write_frame(&mut input, &ToBackend::Request { id, body }).unwrap();
    }
    let (ended, end) = mpsc::channel();
    thread::spawn(move || {
        let start = Instant::now();
        backend::run(input.as_slice(), output).unwrap();
        ended.send(start.elapsed()).unwrap();
    });
    end.recv_timeout(PATIENCE).expect("the backend did not end")
}

#[test]
fn the_backend_ends_within_five_seconds_even_if_its_workers_are_stuck() {
    let time = time_to_end("stuck", Stuck);
    assert!(time < Duration::from_secs(5), "it took {time:?}");
}

#[test]
fn the_backend_does_not_get_stuck_when_the_interface_has_died() {
    // Well below the limit for stuck workers, which must not be needed here.
    let time = time_to_end("broken", Broken);
    assert!(time < Duration::from_secs(2), "it took {time:?}");
}

/// The process ends when `backend::run` returns, so returning too early would throw saves away.
#[test]
fn saves_are_finished_even_if_the_interface_has_died() {
    let folder = empty_folder("died");
    let [first, second] = ["first", "second"].map(|name| folder.join(name));
    let text = "x".repeat(1 << 20);
    let mut input = Vec::new();
    // The answer to the first request shows the backend that nobody listens any more.
    let missing = Request::ReadFile { path: "/missing".into() };
    let requests = [missing, save_request(&first, &text, None), save_request(&second, &text, None)];
    for (body, id) in requests.into_iter().zip(1..) {
        frame::write_frame(&mut input, &ToBackend::Request { id, body }).unwrap();
    }
    backend::run(input.as_slice(), Broken).unwrap();
    for file in [first, second] {
        assert!(std::fs::read_to_string(&file).unwrap() == text);
    }
}
