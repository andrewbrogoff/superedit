//! Kills one of the two processes, and checks that nothing of superedit is left.
//!
//! Every process here is real, and is this same test program in another role (`roles.rs`), or a real debugger or language server.
//! The panels that will start such tools do not exist yet. So the backend here runs the real `run_backend` and `backend::run`,
//! and starts the tools beside them, as its own children.
//!
//! How do we know that a process is gone? It opened a connection to the test when it started, and the system closes that when it
//! ends, however it ends. This works the same on every system, and never mixes up processes. It also ends them all if a test fails.

mod roles;
mod superedit;

use protocol::{Event, Request, Response, ToBackend, ToUi, frame};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, thread};
use superedit::{Superedit, Witness, freeze, kill};

/// How long a test waits for something that must happen. Only a broken program takes this long, however slow the machine is.
const PATIENCE: Duration = Duration::from_secs(60);

fn main() {
    let arguments: Vec<_> = env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--backend"] => ::superedit::run_backend(roles::backend_with_tools),
        ["interface"] => roles::interface(),
        ["silent interface"] => roles::silent_interface(),
        ["tool", name] => roles::tool(name),
        _ => run_tests(),
    }
}

fn run_tests() {
    let mut tests: Vec<(&str, fn())> = vec![
        ("nothing_is_left_when_one_side_is_killed_while_idle", killed_while_idle),
        ("nothing_is_left_when_one_side_is_killed_during_a_save", killed_during_a_save),
        ("nothing_is_left_when_one_side_is_killed_during_cargo_check", killed_during_cargo_check),
        ("nothing_is_left_of_a_debugged_python_program", python_debugger),
        ("nothing_is_left_of_a_debugged_native_program", native_debugger),
        ("nothing_is_left_of_a_debugged_javascript_program", javascript_debugger),
        ("a_slow_interface_gets_everything_and_memory_stays_small", slow_interface),
        ("an_interface_that_never_reads_can_still_leave", never_reads),
        ("the_backend_ends_when_it_is_told_to", told_to_end),
        ("a_backend_that_talks_nonsense_is_killed", nonsense),
        ("a_backend_started_by_hand_harms_nobody", started_by_hand),
        ("an_interface_that_leaves_finishes_cleaning_up_first", leaving_after_a_crash),
    ];
    if cfg!(unix) {
        tests.push(("a_new_backend_starts_while_the_old_tools_get_time_to_end", new_backend_at_once));
        tests.push(("a_frozen_backend_is_killed", frozen_backend));
        tests.push(("tools_cannot_ask_questions_in_our_terminal", terminal));
    }
    #[cfg(unix)]
    tests.push(("a_stranger_with_the_number_of_an_ended_program_is_left_alone", stranger));
    // All at once. A failure ends the program with an error when the scope ends.
    thread::scope(|scope| {
        for (name, test) in tests {
            thread::Builder::new().name(name.into()).spawn_scoped(scope, test).unwrap();
        }
    });
}

/// Which process a test kills.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Interface,
    Backend,
}

const BOTH_SIDES: [Side; 2] = [Side::Interface, Side::Backend];

/// Kills one side, then checks that the backend and everything it started is gone.
///
/// If it was the backend, a new one must be there for the next request.
fn kill_and_check(side: Side, mut superedit: Superedit, tools: Vec<Witness>) {
    let backend = superedit.meet("backend");
    match side {
        Side::Interface => superedit.kill_interface(),
        Side::Backend => {
            backend.kill();
            superedit.wait_for_end_of_backend();
            assert!(matches!(superedit.ask(read_this_folder()), Ok(Response::Entries(_))));
        }
    }
    for witness in tools.into_iter().chain([backend]) {
        witness.wait_until_gone();
    }
    superedit.end();
}

fn read_this_folder() -> Request {
    Request::ReadDir { path: env!("CARGO_MANIFEST_DIR").into() }
}

/// Makes an empty folder for one test.
fn empty_folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("processes").join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// Starts superedit with one tool of each kind, and waits until they all run.
fn start_with_all_kinds_of_tools() -> (Superedit, Vec<Witness>) {
    let mut superedit = Superedit::start("polite stubborn debugged");
    let mut names = vec!["polite", "stubborn", "child-of-stubborn", "debugged", "child-of-debugged"];
    if cfg!(windows) {
        // Elsewhere this one would escape, as `cleanup.rs` explains.
        names.push("child-in-its-own-group");
    }
    let tools = names.into_iter().map(|name| superedit.meet(name)).collect();
    superedit.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
    (superedit, tools)
}

fn killed_while_idle() {
    for side in BOTH_SIDES {
        let (superedit, tools) = start_with_all_kinds_of_tools();
        kill_and_check(side, superedit, tools);
    }
}

fn killed_during_a_save() {
    for side in BOTH_SIDES {
        let (mut superedit, tools) = start_with_all_kinds_of_tools();
        let file = empty_folder(&format!("save-{side:?}")).join("file.txt");
        let text = "x".repeat(text::MAX_BYTES);
        superedit.request(Request::Save {
            snapshot: protocol::Snapshot { path: file.to_str().unwrap().into(), version: 1, text: text.clone() },
            expected: None,
        });
        // Something appears beside the file as soon as the save begins.
        let start = Instant::now();
        while fs::read_dir(file.parent().unwrap()).unwrap().next().is_none() {
            assert!(start.elapsed() < PATIENCE, "nothing was written");
        }
        kill_and_check(side, superedit, tools);
        assert!(!file.exists() || fs::read_to_string(&file).unwrap() == text, "only a part was saved");
    }
}

/// rust-analyzer runs Cargo in a group of its own, and Cargo runs a build script that never ends.
fn killed_during_cargo_check() {
    for side in BOTH_SIDES {
        let project = empty_folder(&format!("cargo-{side:?}"));
        fs::create_dir(project.join("src")).unwrap();
        fs::write(project.join("Cargo.toml"), "[package]\nname = \"slow\"\nedition = \"2024\"\n[workspace]\n").unwrap();
        fs::write(project.join("src/lib.rs"), "").unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/processes/endless_build.rs"),
            project.join("build.rs"),
        )
        .unwrap();
        let mut superedit = Superedit::start_in(&project, "rust-analyzer");
        let build = superedit.meet("build-script");
        kill_and_check(side, superedit, vec![build]);
    }
}

fn python_debugger() {
    debugger("debugpy", freeze);
}

fn native_debugger() {
    debugger("lldb", freeze);
}

/// js-debug never says which process it started, so nobody can end that by its number.
fn javascript_debugger() {
    debugger("js-debug", kill);
}

/// Stops the debugger from cleaning up after itself, so that its program would go on for ever. Windows cannot freeze programs.
fn debugger(name: &str, disable: fn(&str)) {
    for side in BOTH_SIDES {
        let folder = empty_folder(&format!("{name}-{side:?}")).join("debugged-program");
        fs::create_dir(&folder).unwrap();
        let mut superedit = Superedit::start_in(&folder, name);
        let program = superedit.meet("debugged-program");
        superedit.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
        if cfg!(unix) {
            disable(&superedit.only_child_of_backend());
        }
        kill_and_check(side, superedit, vec![program]);
    }
}

/// The backend sends far more than the interface takes.
fn slow_interface() {
    let mut superedit = Superedit::start("flood");
    let mut backend = superedit.meet("backend");
    let sent = backend.numbers_until_quiet();
    // The queues on the way hold 16 messages each, in two processes, and one more is in the hands of each thread and pipe.
    assert!((1..50).contains(&sent), "{sent} messages were sent to an interface that takes none");
    for number in 0..roles::FLOOD {
        match superedit.next_message() {
            ToUi::Event(Event::Output { text }) => assert_eq!(text.trim_start_matches('x'), number.to_string()),
            other => panic!("{other:?} instead of message {number}"),
        }
    }
    assert!(matches!(superedit.ask(read_this_folder()), Ok(Response::Entries(_))));
    superedit.end();
}

/// The interface drops its link, or only closes its outbox, while the backend waits for it to take messages.
fn never_reads() {
    let mut superedit = Superedit::start_silent("flood stubborn");
    let mut backend = superedit.meet("backend");
    backend.numbers_until_quiet();
    superedit.close_input();
    backend.wait_until_gone();
    superedit.end();

    let mut superedit = Superedit::start("flood");
    let mut backend = superedit.meet("backend");
    backend.numbers_until_quiet();
    superedit.close_input();
    backend.wait_until_gone();
    superedit.end();
}

/// The interface lives on, so only the closed outbox or the dropped link can be the reason for the end.
fn told_to_end() {
    for start in [Superedit::start, Superedit::start_silent] {
        let end = || {
            let mut superedit = start("polite stubborn debugged");
            let tools = ["polite", "stubborn", "child-of-stubborn", "debugged", "child-of-debugged"];
            let tools = tools.map(|name| superedit.meet(name));
            let mut backend = superedit.meet("backend");
            superedit.close_input();
            let last_words = backend.last_words();
            for witness in tools {
                witness.wait_until_gone();
            }
            superedit.end();
            last_words
        };
        // On a very slow machine, it can be killed before it has finished its work. That cannot happen every time.
        assert!((0..20).any(|_| end() == "finished"));
    }
}

fn nonsense() {
    let mut superedit = Superedit::start("nonsense");
    let backend = superedit.meet("backend");
    superedit.wait_for_end_of_backend();
    backend.wait_until_gone();
    superedit.end();
}

/// The user closes the window right after the backend has died, while its tools still have time to end by themselves.
fn leaving_after_a_crash() {
    let (mut superedit, tools) = start_with_all_kinds_of_tools();
    let backend = superedit.meet("backend");
    backend.kill();
    superedit.wait_for_end_of_backend();
    superedit.end();
    for witness in tools.into_iter().chain([backend]) {
        witness.wait_until_gone();
    }
}

/// The real program, without `connect`. If it killed the group it was started in, this test would not live to see it.
fn started_by_hand() {
    let start = |name: &str, input: &[u8]| {
        let file = empty_folder(name).join("input");
        fs::write(&file, input).unwrap();
        let input = fs::File::open(file).unwrap();
        Command::new(env!("CARGO_BIN_EXE_superedit")).arg("--backend").stdin(input).output().unwrap()
    };
    let mut input = Vec::new();
    frame::write_frame(&mut input, &ToBackend::Request { id: 1, body: read_this_folder() }).unwrap();
    let output = start("request", &input);
    assert!(output.status.success() && output.stderr.is_empty(), "{output:?}");
    let answer = frame::read_frame(&mut output.stdout.as_slice()).unwrap();
    assert!(matches!(answer, Some(ToUi::Response { id: 1, result: Ok(Response::Entries(_)) })), "{answer:?}");

    let output = start("nonsense", b"This is not a message.");
    assert!(String::from_utf8(output.stderr).unwrap().contains("the backend of superedit stopped"));
}

fn new_backend_at_once() {
    // On a very slow machine, the two seconds can be over before the new backend has answered. That cannot happen every time.
    let worked = (0..20).any(|_| {
        let (mut superedit, tools) = start_with_all_kinds_of_tools();
        superedit.meet("backend").kill();
        superedit.wait_for_end_of_backend();
        assert!(matches!(superedit.ask(read_this_folder()), Ok(Response::Entries(_))));
        let [mut polite, mut stubborn, ..] = <[Witness; 5]>::try_from(tools).ok().unwrap();
        let was_in_time = stubborn.is_there() && polite.last_words() == "goodbye";
        superedit.end();
        was_in_time
    });
    assert!(worked);
}

/// The system can give the number of an ended program to a new one, which may be anything.
#[cfg(unix)]
fn stranger() {
    use std::os::unix::process::CommandExt;
    for side in BOTH_SIDES {
        let mut superedit = Superedit::prepare();
        let mut child = superedit.program(&["tool", "stranger"]).process_group(0).spawn().unwrap();
        let mut stranger = superedit.meet("stranger");
        superedit.run("interface", Path::new("."), &format!("stubborn ended:{}", child.id()));
        let stubborn = superedit.meet("stubborn");
        superedit.wait_for(|event| matches!(event, Event::DebugEnded { .. }));
        kill_and_check(side, superedit, vec![stubborn]);
        // The debugged program is killed before the others, so it would be gone by now.
        assert!(stranger.is_there());
        drop(stranger);
        child.wait().unwrap();
    }
}

fn frozen_backend() {
    let mut superedit = Superedit::start("stubborn");
    let witnesses = ["backend", "stubborn"].map(|name| superedit.meet(name));
    witnesses[0].freeze();
    // More than fits into a pipe, so the thread that writes is stuck too.
    superedit.request(Request::Git(protocol::GitRequest::Commit { message: "x".repeat(1 << 20) }));
    superedit.close_input();
    for witness in witnesses {
        witness.wait_until_gone();
    }
    superedit.end();
}

/// A Git hook can open the terminal by its name, and would wait there for an answer that nobody knows is needed.
fn terminal() {
    let mut superedit = Superedit::prepare();
    // Python runs a program in a new terminal.
    let mut python = superedit.command("python");
    python.args(["-c", "import pty, sys; pty.spawn(sys.argv[1:])"]).arg(env::current_exe().unwrap());
    python.arg("silent interface").env(roles::TOOLS, "terminal").stdin(Stdio::null()).stdout(Stdio::null());
    let mut python = python.spawn().unwrap();
    superedit.meet("interface-with-terminal");
    superedit.meet("backend-without-terminal");
    // Then the terminal is gone, and so everything in it ends.
    python.kill().unwrap();
    python.wait().unwrap();
}
