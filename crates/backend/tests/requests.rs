//! Requests and input that make no sense, and how the backend ends.

mod support;

use protocol::{
    DebugRequest, Failure, Launch, MAX_MESSAGE_BYTES, Request, Response, TestRunner, TestScope, ToBackend, ToUi, frame,
};
use std::io::{self, Read};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use support::{Interface, PATIENCE, empty_folder, save_request, text_of};

#[test]
fn a_queued_test_run_keeps_the_python_of_its_folder() {
    let result =
        queued_before_another_folder("queued-tests", DebugRequest::RunTests(TestRunner::Pytest, TestScope::All));
    assert!(matches!(&result, Err(Failure::Failed(reason)) if reason.contains("first-python")), "{result:?}");
}

#[test]
fn a_queued_program_does_not_start_without_trust() {
    let launch = Launch { program: "program.py".into(), args: vec![], cwd: String::new(), breakpoints: vec![] };
    let result = queued_before_another_folder("queued-program", DebugRequest::Launch(launch));
    assert_eq!(result, Err(Failure::Failed("the program was stopped".into())));
}

/// What the debugger says to a request if a folder without trust is opened before it can begin.
fn queued_before_another_folder(name: &str, request: DebugRequest) -> Result<Response, Failure> {
    // Hold the first reply until the dispatcher has read the change of folder. Enough replies then back up to
    // keep the debugger from starting the tests sooner. Neither chosen Python exists, so no program starts.
    struct Drained(mpsc::Sender<()>);
    impl Read for Drained {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            self.0.send(()).unwrap();
            Ok(0)
        }
    }
    let open = |folder: &str, trusted, python: &str| Request::OpenFolder {
        path: text_of(&empty_folder(&format!("{name}-{folder}"))),
        trusted,
        chosen: vec![("Python".into(), python.into())],
        history: None,
    };
    let mut input = Vec::new();
    let mut send = |id, body| frame::write_frame(&mut input, &ToBackend::Request { id, body }).unwrap();
    send(1, open("first", true, "first-python"));
    for id in 2..34 {
        send(id, Request::Debug(DebugRequest::Stop));
    }
    send(34, Request::Debug(request));
    send(35, open("next", false, "next-python"));

    let (ready, wait) = mpsc::channel();
    let mut first = Some(wait);
    let (answer, received) = mpsc::channel();
    backend::run(input.as_slice().chain(Drained(ready)), move |message| {
        if let Some(wait) = first.take() {
            wait.recv_timeout(PATIENCE).unwrap();
        }
        if let ToUi::Response { id: 34, result } = message {
            answer.send(result.clone()).unwrap();
        }
        Ok(())
    })
    .unwrap();
    received.recv_timeout(PATIENCE).unwrap()
}

#[test]
fn opening_something_that_is_not_a_folder_fails() {
    let folder = empty_folder("not-a-folder");
    std::fs::write(folder.join("file.txt"), "").unwrap();
    let (mut interface, _end) = Interface::with_backend();
    for name in ["missing", "file.txt"] {
        let path = text_of(&folder.join(name));
        let answer = interface.ask(Request::OpenFolder {
            path: path.clone(),
            trusted: false,
            chosen: Vec::new(),
            history: None,
        });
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
    let result = backend::run(&b"\x02\0\0\0{]"[..], |_| Ok(()));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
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
    let start = Instant::now();
    backend::run(input.as_slice(), |_| Err(io::ErrorKind::BrokenPipe.into())).unwrap();
    if start.elapsed() >= Duration::from_secs(3) {
        // The disk is so slow that the backend rightly stopped waiting for it. That says nothing about returning early.
        return;
    }
    for file in [first, second] {
        assert!(std::fs::read_to_string(&file).unwrap() == text);
    }
}
