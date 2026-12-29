//! Runs all tests of small projects through a backend: with the real Cargo, Node and pytest, and with a pretend pytest for what those do
//! only on a bad day. Python takes that one from the folder of the project, before any that is installed.

use crate::debug::{PYTHON, accept, expect_end, failed, launch, stack, start_backend, stop};
use crate::end;
use crate::support::{Interface, empty_folder, saved, text_of};
use protocol::{DebugRequest, Event, Failure, Request, Response, TestRunner};
use serde_json::json;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::{env, fs};

pub const TESTS: [(&str, fn()); 13] = [
    ("cargo_runs_the_tests_of_all_packages", with_cargo),
    ("node_and_pytest_run_the_tests_of_the_open_folder", with_node_and_pytest),
    ("a_missing_test_runner_is_explained", missing_runners),
    ("cargo_runs_no_project_around_the_open_folder", no_manifest),
    ("a_python_without_pytest_is_named", without_pytest),
    ("the_tests_get_no_input", no_input),
    ("tests_and_programs_run_one_at_a_time", one_at_a_time),
    ("whatever_ends_the_tests_ends_all_that_they_have_started", nothing_is_left),
    ("what_the_tests_leave_running_ends_with_them", left_running),
    ("a_build_of_cargo_can_be_stopped", stopped_build),
    ("tests_that_never_stop_printing_hold_up_nothing_else", endless_output),
    ("a_character_that_is_printed_in_two_pieces_stays_whole", split_character),
    ("a_slow_window_gets_the_final_test_summary", slow_output),
];

pub fn run_tests(runner: TestRunner) -> Request {
    Request::Debug(DebugRequest::RunTests(runner))
}

/// Starts the tests, and returns the command.
fn start(interface: &mut Interface, runner: TestRunner) -> String {
    match interface.ask(run_tests(runner)) {
        Ok(Response::TestsStarted { command }) => command,
        other => panic!("{other:?}"),
    }
}

/// Waits for the end of the tests. Returns what they have printed and their exit code.
fn result(interface: &mut Interface) -> (String, Option<i32>) {
    let mut output = String::new();
    loop {
        match interface.next_news() {
            Event::Output { text } => output += &text,
            Event::DebugEnded { exit } => return (output, exit),
            _ => {}
        }
    }
}

fn write(folder: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let file = folder.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
}

/// The backend sees the home folder of the user, because rustup keeps the real Cargo there.
fn start_with_cargo(name: &str) -> (Child, Interface, PathBuf) {
    let project = empty_folder(name);
    let (child, mut interface) = crate::start_backend();
    interface.open(&project, true);
    (child, interface, project)
}

/// The first package has a test that fails. Those of the second run nevertheless.
fn with_cargo() {
    let (child, mut interface, project) = start_with_cargo("tests-cargo");
    let test = |name, sum| format!("#[test]\nfn {name}() {{\n    assert_eq!(1 + 1, {sum});\n}}\n");
    write(
        &project,
        &[
            ("Cargo.toml", "[package]\nname = \"first\"\nedition = \"2024\"\n[workspace]\nmembers = [\"second\"]\n"),
            ("src/lib.rs", &test("is_wrong", 3)),
            ("second/Cargo.toml", "[package]\nname = \"second\"\nedition = \"2024\"\n"),
            ("second/src/lib.rs", &test("is_right", 2)),
        ],
    );
    let command = start(&mut interface, TestRunner::Cargo);
    assert!(command.ends_with(" test --workspace --no-fail-fast"), "{command}");
    let (output, exit) = result(&mut interface);
    assert!(output.contains("test is_wrong ... FAILED") && output.contains("test is_right ... ok"), "{output}");
    assert_eq!(exit, Some(101));

    write(&project, &[("src/lib.rs", "")]);
    start(&mut interface, TestRunner::Cargo);
    assert_eq!(result(&mut interface).1, Some(0));
    end(child, interface);
}

fn with_node_and_pytest() {
    let (child, mut interface, project) = start_backend("tests-node", &json!({}), None);
    let test = "require('node:test')('sums', () => require('node:assert').equal(1 + 1, SUM))";
    write(&project, &[("a.test.js", &test.replace("SUM", "2"))]);
    assert!(start(&mut interface, TestRunner::Node).ends_with(" --test"));
    let (output, exit) = result(&mut interface);
    assert!(output.contains("sums"), "{output}");
    assert_eq!(exit, Some(0));
    write(&project, &[("a.test.js", &test.replace("SUM", "3"))]);
    start(&mut interface, TestRunner::Node);
    assert_eq!(result(&mut interface).1, Some(1));

    // Not everybody who runs these tests has it. The other tests here show what is asked of it.
    if Command::new(PYTHON).args(["-c", "import pytest"]).output().unwrap().status.success() {
        write(&project, &[("test_a.py", "def test_sum():\n    assert 1 + 1 == 3\n")]);
        start(&mut interface, TestRunner::Pytest);
        let (output, exit) = result(&mut interface);
        assert!(output.contains("test_a.py") && output.contains("1 failed"), "{output}");
        assert_eq!(exit, Some(1));
    }
    end(child, interface);
}

fn missing_runners() {
    let empty = empty_folder("no-runners");
    let (child, mut interface, _) = start_backend("missing-runners", &json!({}), Some(&empty));
    for (runner, tool, hint) in [
        (TestRunner::Cargo, "cargo", ". It comes with Rust, see https://rustup.rs"),
        (TestRunner::Node, "node", ". It is part of Node.js, see https://nodejs.org"),
        (TestRunner::Pytest, PYTHON, ""),
    ] {
        let reason = format!("{tool} was not found on PATH{hint}");
        assert_eq!(interface.ask(run_tests(runner)), Err(Failure::Unsupported(reason)));
    }
    assert!(!interface.news.iter().any(|event| matches!(event, Event::DebugStarted { .. })));
    end(child, interface);

    // It is there, but nothing that this computer can run.
    let wrong = empty_folder("wrong-runner").join(format!("node{}", env::consts::EXE_SUFFIX));
    fs::write(&wrong, "\0").unwrap();
    let tools = json!({ "node": [text_of(&wrong)] });
    let (child, mut interface, _) = start_backend("wrong-runner-setting", &tools, None);
    let answer = interface.ask(run_tests(TestRunner::Node));
    let Err(Failure::Failed(reason)) = &answer else { panic!("{answer:?}") };
    assert!(reason.starts_with(&format!("{} could not be started: ", text_of(&wrong))), "{reason}");
    end(child, interface);
}

/// The tests run in the environment of the folder, and pytest is not in there.
fn without_pytest() {
    // This setting is about the debugger alone.
    let (child, mut interface, project) = start_backend("without-pytest", &json!({ PYTHON: ["wrong"] }), None);
    let mut python = Command::new(PYTHON);
    let made = python.args(["-m", "venv", "--without-pip", ".venv"]).current_dir(&project).status().unwrap();
    assert!(made.success());
    let command = start(&mut interface, TestRunner::Pytest);
    let interpreter = command.strip_suffix(" -m pytest").unwrap();
    assert!(Path::new(interpreter).starts_with(project.join(".venv")), "{command}");
    let (output, exit) = result(&mut interface);
    let explanation = format!("pytest is missing in the Python that was used, {interpreter}.\nInstall pytest there");
    assert!(output.contains(&explanation), "{output}");
    assert_eq!(exit, Some(1));

    // Here pytest is there, and one of the tests says the same about another Python.
    let same = "import os\nprint('Testing', os.environ['VIRTUAL_ENV'])\nprint('python: No module named pytest')\n";
    write(&project, &[("pytest.py", same)]);
    start(&mut interface, TestRunner::Pytest);
    let (output, exit) = result(&mut interface);
    assert!(output.starts_with(&format!("Testing {}", text_of(&project.join(".venv")))), "{output}");
    assert!(!output.contains("pytest is missing"), "{output}");
    assert_eq!(exit, Some(0));

    // Only after the first line has reached the window does the test print the second.
    let listener = listen();
    let first = "python: No module named pytest";
    pretend(&project, &listener, &format!("print('{first}', flush=True)\n{WAITS}\nprint('and more')"));
    start(&mut interface, TestRunner::Pytest);
    interface.wait_for(|event| matches!(event, Event::Output { text } if text.trim_end() == first));
    accept(&listener).write_all(b"x").unwrap();
    let (output, exit) = result(&mut interface);
    assert_eq!((output.trim(), exit), ("and more", Some(0)));

    // Only a complete message of at most 8 KiB should prompt the user to install pytest.
    let first = format!("{:x>8192}", ": No module named pytest");
    pretend(
        &project,
        &listener,
        &format!(
            "sys.stdout.buffer.write(b{first:?})\nsys.stdout.flush()\nfriend = meet()\nsys.stdout.buffer.write(friend.recv(1))\nsys.exit(1)"
        ),
    );
    for extra in ["", "\n", "!"] {
        start(&mut interface, TestRunner::Pytest);
        let mut received = String::new();
        while received.len() < first.len() {
            match interface.next_news() {
                Event::Output { text } => received += &text,
                Event::DebugEnded { exit } => panic!("Python ended early with {exit:?}: {received}"),
                _ => {}
            }
        }
        assert_eq!(received, first);
        accept(&listener).write_all(extra.as_bytes()).unwrap();
        let (output, exit) = result(&mut interface);
        assert_eq!(exit, Some(1));
        if extra.is_empty() {
            assert!(output.contains(&explanation), "{output}");
        } else {
            assert_eq!(output, extra);
        }
    }
    end(child, interface);
}

/// A pretend pytest. `meet` connects to the test and returns the connection, which ends with the program at the latest. `start` lets
/// another Python do something, which also has `meet`.
fn pretend(project: &Path, listener: &TcpListener, script: &str) {
    let port = listener.local_addr().unwrap().port();
    let helpers = format!(
        "import os, signal, socket, subprocess, sys, time\n\
         def meet():\n    return socket.create_connection((\"127.0.0.1\", {port}))\n\
         def start(script, **how):\n    \
             return subprocess.Popen([sys.executable, \"-c\", \"from pytest import *\\n\" + script], **how)\n"
    );
    // Whoever takes only the helpers from here has another name.
    let script = script.replace('\n', "\n    ");
    write(project, &[("pytest.py", &format!("{helpers}if __name__ == \"__main__\":\n    {script}\n"))]);
}

fn listen() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").unwrap()
}

/// Goes on until somebody ends it, but not for longer than the test is there.
const WAITS: &str = "friend = meet()\nfriend.recv(1)";

fn one_at_a_time() {
    let (child, mut interface, project) = start_backend("tests-one-at-a-time", &json!({}), None);
    let listener = listen();
    pretend(&project, &listener, &format!("print(os.getpid())\n{WAITS}"));
    start(&mut interface, TestRunner::Pytest);
    let started = interface.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
    let mut friend = accept(&listener);
    let still_running = failed("the tests are still running");
    assert_eq!(interface.ask(run_tests(TestRunner::Node)), still_running);
    assert_eq!(interface.ask(launch("program")), still_running);
    assert_eq!(interface.ask(stack()), failed("no program is being debugged"));
    friend.write_all(b"x").unwrap();
    let (output, exit) = result(&mut interface);
    assert_eq!(exit, Some(0));
    // `app` ends the tests by this number if it has to. On Windows, `python` can be a program that starts the real one.
    assert!(cfg!(windows) || started == Event::DebugStarted { pid: output.trim().parse().ok() }, "{output}");

    // As soon as their end is told, they can run again. And without waiting for that after a stop.
    start(&mut interface, TestRunner::Pytest);
    let first = accept(&listener);
    let again = [stop(), run_tests(TestRunner::Pytest)].map(|request| interface.request(request));
    assert_eq!(interface.answer(again[0]), Ok(Response::Done));
    assert!(matches!(interface.answer(again[1]), Ok(Response::TestsStarted { .. })));
    expect_end(first);
    assert_eq!(result(&mut interface).1, None);
    accept(&listener).write_all(b"x").unwrap();
    assert_eq!(result(&mut interface).1, Some(0));
    end(child, interface);
}

/// The tests have started a program, and that has started another one.
fn nothing_is_left() {
    for name in ["stop", "other-folder", "less-trust", "no-backend"] {
        let (mut child, mut interface, project) = start_backend(&format!("tests-{name}"), &json!({}), None);
        let listener = listen();
        // Those two get killed once they had their time. The end of the backend is too soon for that, so there `app` does it.
        let ignore = if name == "stop" { "signal.signal(signal.SIGINT, signal.SIG_IGN)\n" } else { "" };
        let family = format!("start({:?})", format!("{ignore}start({:?})\n{WAITS}", format!("{ignore}{WAITS}")));
        pretend(&project, &listener, &format!("{family}\ntry:\n    meet().recv(1)\nfinally:\n    print('tidy')"));
        start(&mut interface, TestRunner::Pytest);
        let friends = [accept(&listener), accept(&listener), accept(&listener)];
        match name {
            "stop" => assert_eq!(interface.ask(stop()), Ok(Response::Done)),
            "other-folder" => interface.open(project.parent().unwrap(), true),
            "less-trust" => interface.open(&project, false),
            _ => interface.close(),
        }
        friends.into_iter().for_each(expect_end);
        if name == "no-backend" {
            assert!(child.wait().unwrap().success());
            continue;
        }
        let (output, exit) = result(&mut interface);
        assert_eq!(exit, None, "{name}");
        // Windows cannot ask them to end.
        assert!(cfg!(windows) || output.contains("tidy"), "{name}: {output}");
        end(child, interface);
    }
}

/// It would be in the way of the next run.
fn left_running() {
    let (child, mut interface, project) = start_backend("tests-left-running", &json!({}), None);
    let listener = listen();
    let leave = |how: &str| {
        let script =
            "held = open('held', 'w')\nfriend = meet()\nprint(flush=True)\nfriend.recv(1)\nsys.stderr.write('late')";
        format!("start({script:?}, stdout=subprocess.PIPE{how}).stdout.readline()\nprint('done')\nsys.exit(3)")
    };
    // The child holds no output pipe that would make the backend wait for it.
    pretend(&project, &listener, &leave(", stderr=subprocess.DEVNULL"));
    start(&mut interface, TestRunner::Pytest);
    let friend = accept(&listener);
    let (output, exit) = result(&mut interface);
    fs::remove_file(project.join("held")).unwrap(); // On Windows the next run needs the child to have let go.
    expect_end(friend);
    assert_eq!((output.trim_end(), exit), ("done", Some(3)));

    // This one was set free on purpose. It still holds the output open, but what it prints is not about the tests any more.
    if cfg!(unix) {
        pretend(&project, &listener, &leave(", start_new_session=True"));
        start(&mut interface, TestRunner::Pytest);
        let mut free = accept(&listener);
        assert_eq!(result(&mut interface), ("done\n".into(), Some(3)));
        free.write_all(b"x").unwrap();
        expect_end(free);
        assert_eq!(interface.ask(stop()), Ok(Response::Done));
        interface.has_news();
        assert!(!interface.news.iter().any(|event| matches!(event, Event::Output { .. })));

        // A detached child can also keep writing. The window stops receiving it, but the child can finish.
        let script = "friend = meet()\nfriend.recv(1)\nsys.stdout.buffer.write(b'x' * 4_000_000)\nsys.stdout.flush()\nfriend.sendall(b'y')";
        pretend(&project, &listener, &format!("start({script:?}, start_new_session=True)"));
        start(&mut interface, TestRunner::Pytest);
        let mut free = accept(&listener);
        let started = interface.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
        let Event::DebugStarted { pid: Some(pid) } = started else { panic!("{started:?}") };
        assert!(git::wait_until(crate::support::PATIENCE, || !is_listed(pid)));
        free.write_all(b"x").unwrap();
        let (output, exit) = result(&mut interface);
        assert_eq!(exit, Some(0));
        assert!((1 << 19..4_000_000).contains(&output.len()), "received {} bytes", output.len());
        let mut done = [0];
        std::io::Read::read_exact(&mut free, &mut done).unwrap();
        assert_eq!(done, *b"y");
    }
    end(child, interface);
}

/// Cargo itself would look for a project further up.
fn no_manifest() {
    let (child, mut interface, project) = start_with_cargo("tests-no-manifest");
    write(&project, &[("Cargo.toml", "[package]\nname = \"outer\"\n"), ("inner/part/Cargo.toml", "")]);
    interface.open(&project.join("inner"), true);
    let reason = "the open folder has no Cargo.toml. Open the folder of the Rust project, which has one";
    assert_eq!(interface.ask(run_tests(TestRunner::Cargo)), failed(reason));
    end(child, interface);
}

fn is_listed(pid: u32) -> bool {
    Command::new("kill").args(["-0", &pid.to_string()]).output().unwrap().status.success()
}

/// These programs do not hear polite requests. On Linux and macOS, a program whose end nobody has asked for stays in the list.
#[cfg(unix)]
pub fn killed_tests() {
    let (child, mut interface, project) = start_backend("tests-killed", &json!({}), None);
    let listener = listen();
    pretend(&project, &listener, &format!("signal.signal(signal.SIGINT, signal.SIG_IGN)\n{WAITS}"));
    start(&mut interface, TestRunner::Pytest);
    let started = interface.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
    let Event::DebugStarted { pid: Some(pid) } = started else { panic!("{started:?}") };
    let tests = accept(&listener);
    assert!(is_listed(pid));
    assert_eq!(interface.ask(stop()), Ok(Response::Done));
    expect_end(tests);
    assert!(!is_listed(pid));
    end(child, interface);
}

/// What the backend reads belongs to the window.
fn no_input() {
    let (child, mut interface, project) = start_backend("tests-no-input", &json!({}), None);
    pretend(&project, &listen(), "print(len(sys.stdin.read()))");
    start(&mut interface, TestRunner::Pytest);
    let (output, exit) = result(&mut interface);
    assert_eq!((output.trim(), exit), ("0", Some(0)));
    end(child, interface);
}

fn stopped_build() {
    let (child, mut interface, project) = start_with_cargo("tests-build");
    let listener = listen();
    let address = listener.local_addr().unwrap();
    let build = format!(
        "fn main() {{\n    let mut test = std::net::TcpStream::connect(\"{address}\").unwrap();\n    \
             let _ = std::io::Read::read(&mut test, &mut [0]);\n}}\n"
    );
    let package = "[package]\nname = \"slow\"\nedition = \"2024\"\n[workspace]\n";
    write(&project, &[("Cargo.toml", package), ("src/lib.rs", ""), ("build.rs", &build)]);
    start(&mut interface, TestRunner::Cargo);
    let script = accept(&listener);
    assert_eq!(interface.ask(stop()), Ok(Response::Done));
    expect_end(script);
    assert_eq!(result(&mut interface).1, None);
    end(child, interface);
}

/// They print a lot at first, and then little, because a slow disk can hold up the save, and this test keeps everything. They end after a
/// minute at the earliest, so whoever waits for their end gets an exit code.
fn endless_output() {
    let (child, mut interface, project) = start_backend("tests-endless", &json!({}), None);
    pretend(
        &project,
        &listen(),
        "print('x' * 2_000_000)\nfor _ in range(6000):\n    print('x' * 1000, flush=True)\n    time.sleep(0.01)",
    );
    start(&mut interface, TestRunner::Pytest);
    interface.wait_for(|event| matches!(event, Event::Output { .. }));
    assert_eq!(interface.save(&project.join("note"), "text", None), saved("text"));
    assert_eq!(interface.ask(stop()), Ok(Response::Done));
    assert_eq!(result(&mut interface).1, None);
    end(child, interface);
}

/// The first half of `é` comes long before the second one. The last byte belongs to no character.
fn split_character() {
    let (child, mut interface, project) = start_backend("tests-split-character", &json!({}), None);
    let listener = listen();
    let print = |bytes| format!("sys.stdout.buffer.write(b'{bytes}')\nsys.stdout.flush()\n");
    pretend(&project, &listener, &[&print("a\\xc3"), WAITS, "\n", &print("\\xa9b\\xffc\\xc3")].concat());
    start(&mut interface, TestRunner::Pytest);
    interface.wait_for(|event| *event == Event::Output { text: "a".into() });
    accept(&listener).write_all(b"x").unwrap();
    assert_eq!(result(&mut interface), ("éb\u{fffd}c\u{fffd}".into(), Some(0)));
    end(child, interface);
}

/// Fill the window's queue with small writes, leaving room for the final line in the runner's pipe.
fn slow_output() {
    let project = empty_folder("tests-slow-window");
    let listener = listen();
    pretend(
        &project,
        &listener,
        "friend = meet()\nfor _ in range(48):\n    print('.', end='', flush=True)\n    time.sleep(0.005)\nprint('summary')",
    );
    let (input, send) = std::io::pipe().unwrap();
    let (receive, mut output) = std::io::pipe().unwrap();
    let mut interface = Interface::new(send, receive);
    let mut first = true;
    let worker = std::thread::spawn(move || {
        backend::run(input, move |message| {
            if first && matches!(message, protocol::ToUi::Event(Event::Output { .. })) {
                first = false;
                expect_end(accept(&listener));
                std::thread::sleep(git::LAST_WORDS + std::time::Duration::from_millis(250));
            }
            protocol::frame::write_frame(&mut output, message)
        })
    });
    interface.open(&project, true);
    start(&mut interface, TestRunner::Pytest);
    let (text, exit) = result(&mut interface);
    assert_eq!(exit, Some(0));
    assert_eq!(text.trim_end(), ".".repeat(48) + "summary");
    interface.close();
    worker.join().unwrap().unwrap();
}
