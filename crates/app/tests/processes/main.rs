//! Kills one of the two processes, and checks that nothing of superedit is left.
//!
//! Every process here is real, and is this same test program in another role (`roles.rs`), or a real debugger or language server.
//! The panels that will start such tools do not exist yet. So the backend here runs the real `run_backend` and `backend::run`,
//! and starts the tools beside them, as its own children. The agent test plays the backend to control the order of its reports.
//!
//! How do we know that a process is gone? It opened a connection to the test when it started, and the system closes that when it
//! ends, however it ends. This works the same on every system, and never mixes up processes. It also ends them all if a test fails.

mod agent;
mod roles;
#[cfg(unix)]
mod shell;
mod superedit;
#[cfg(unix)]
mod terminals;
#[cfg(unix)]
mod trust;
mod typist;

use protocol::{Event, GitRequest, Request, Response, Side as Staged, ToBackend, ToUi, frame};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, thread};
use superedit::{Superedit, Witness, freeze};

/// How long a test waits for something that must happen. Only a broken program takes this long, however slow the machine is.
const PATIENCE: Duration = Duration::from_secs(60);

fn main() {
    let arguments: Vec<_> = env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        #[cfg(unix)]
        ["--terminal-child", ..] => {
            let _connection = roles::report("starter");
            let args = env::args_os().skip(2).collect::<Vec<_>>();
            // On success exec does not return.
            let _ = backend::terminal::child(&args);
            std::process::exit(1);
        }
        #[cfg(unix)]
        ["terminals"] => terminals::test(),
        ["agent server"] => agent::serve(),
        ["--backend"] if env::var(roles::TOOLS).as_deref() == Ok("agent") => ::superedit::run_backend(agent::backend),
        ["--backend"] => ::superedit::run_backend(roles::backend_with_tools),
        ["interface"] => roles::interface(),
        ["silent interface"] => roles::silent_interface(),
        ["hasty interface"] => roles::hasty_interface(),
        ["interface in terminal"] => roles::interface_in_terminal(),
        ["typist"] => typist::typist(),
        #[cfg(unix)]
        ["user of a shell"] => shell::user(),
        #[cfg(unix)]
        ["user who stops trusting"] => trust::user(),
        ["tool", name] => roles::tool(name),
        ["asks for a window"] => ::superedit::new_window(Path::new("folder")).unwrap(),
        // What `new_window` has started. It ends here whatever it was given, because the tests would start it again.
        _ if env::var_os(roles::ADDRESS).is_some() => {
            #[cfg(unix)]
            assert_eq!(nix::unistd::getpgrp(), nix::unistd::getpid(), "Ctrl+C for the first window would end this one");
            drop(roles::report(&format!("window:{}", arguments.join(":"))));
        }
        _ => run_tests(),
    }
}

fn run_tests() {
    let mut tests: Vec<(&str, fn())> = vec![
        ("an_agent_discards_old_reports_while_verifying_a_file", agent::test),
        ("nothing_is_left_when_one_side_is_killed_while_idle", killed_while_idle),
        ("nothing_is_left_when_one_side_is_killed_during_a_save", killed_during_a_save),
        ("no_text_is_lost_when_one_side_is_killed_while_typing_and_saving", killed_while_typing),
        ("nothing_is_left_when_one_side_is_killed_during_cargo_check", killed_during_cargo_check),
        ("nothing_is_left_of_a_debugged_python_program", python_debugger),
        ("nothing_is_left_of_a_debugged_native_program", native_debugger),
        ("nothing_is_left_of_a_debugged_javascript_program", javascript_debugger),
        ("nothing_is_left_of_a_hook_that_hangs", hanging_hook),
        ("a_slow_interface_gets_everything_and_memory_stays_small", slow_interface),
        ("an_interface_that_never_reads_can_still_leave", never_reads),
        ("the_backend_ends_when_it_is_told_to", told_to_end),
        ("a_backend_that_talks_nonsense_is_killed", nonsense),
        ("a_backend_started_by_hand_harms_nobody", started_by_hand),
        ("an_interface_that_leaves_finishes_cleaning_up_first", leaving_after_a_crash),
        ("an_interface_leaves_at_once_after_a_clean_end", leaving_after_a_clean_end),
        ("the_tools_of_a_dead_backend_end_while_the_interface_is_busy", busy_interface),
        ("a_search_in_all_files_goes_through_both_processes", search_in_all_files),
        ("a_new_window_is_this_program_once_more_with_only_the_folder", new_window),
    ];
    if cfg!(unix) {
        tests.push(("a_new_backend_starts_while_the_old_tools_get_time_to_end", new_backend_at_once));
        tests.push(("a_frozen_backend_is_killed", frozen_backend));
        tests.push(("what_a_hook_has_left_in_the_background_goes_on", background_of_a_hook));
        tests.push(("a_group_is_left_alone_after_its_debugged_program_has_ended", ended_program));
        tests.push((
            "a_frozen_backend_is_killed_even_if_the_interface_leaves_at_once",
            frozen_backend_and_hasty_interface,
        ));
        tests.push(("tools_cannot_ask_questions_in_our_terminal", terminal));
    }
    if cfg!(target_os = "linux") {
        tests.push(("a_backend_can_be_started_after_an_update_deleted_the_program", updated_program));
    }
    #[cfg(unix)]
    tests.push(("nothing_is_left_of_a_recording_of_the_local_history", stuck_recording));
    #[cfg(unix)]
    tests.push(("terminal_sessions_are_guarded", terminals::test));
    #[cfg(unix)]
    tests.push(("a_real_shell_runs_a_command_in_the_window", shell::test));
    #[cfg(unix)]
    tests.push(("nothing_is_left_when_the_user_stops_trusting_the_folder", trust::test));
    #[cfg(unix)]
    tests.push(("a_hook_can_tidy_up_when_the_interface_leaves", hook_that_tidies_up_at_the_end));
    #[cfg(unix)]
    tests.push(("a_stranger_is_left_alone_even_if_the_interface_is_busy", stranger_and_busy_interface));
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

/// How long anything may survive after one side was killed.
const LIMIT: Duration = Duration::from_secs(5);

/// Runs a test once for each side. The test kills that side, and returns how long it took until nothing was left.
///
/// A busy machine can exceed the limit even if superedit does everything right, so then the test runs again. Most of the work on
/// the machine is that of the other tests, and they end. If superedit waits too long by itself, it does so every time.
fn kill_each_side(test: impl Fn(Side) -> Duration) {
    for side in [Side::Interface, Side::Backend] {
        let times = (0..10).map(|_| test(side)).take_while(|time| *time > LIMIT).collect::<Vec<_>>();
        assert!(times.len() < 10, "after the end of the {side:?}, something was left for {times:?}");
    }
}

/// Kills one side, then checks that the backend and everything it started is gone. Returns how long that took.
///
/// If it was the backend, a new one must be there for the next request.
fn kill_and_check(side: Side, mut superedit: Superedit, tools: Vec<Witness>) -> Duration {
    let backend = superedit.meet("backend");
    let start = Instant::now();
    match side {
        Side::Interface => superedit.kill_interface(),
        Side::Backend => {
            backend.kill();
            superedit.wait_for_end_of_backend();
        }
    }
    for witness in tools.into_iter().chain([backend]) {
        witness.wait_until_gone();
    }
    let time = start.elapsed();
    if side == Side::Backend {
        assert!(matches!(superedit.ask(read_this_folder()), Ok(Response::Entries(_))));
    }
    superedit.end();
    time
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
    kill_each_side(|side| {
        let (superedit, tools) = start_with_all_kinds_of_tools();
        kill_and_check(side, superedit, tools)
    });
}

fn killed_during_a_save() {
    kill_each_side(|side| {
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
        let time = kill_and_check(side, superedit, tools);
        assert!(!file.exists() || fs::read_to_string(&file).unwrap() == text, "only a part was saved");
        time
    });
}

/// Someone types and saves all the time, so most kills come during a save.
///
/// A busy disk can be stuck for longer than superedit promises. Then the last digits may be missing, but not in most of the rounds.
fn killed_while_typing() {
    let folder = empty_folder("typing").join("project");
    fs::create_dir(&folder).unwrap();
    let file = folder.join(typist::FILE);
    fs::write(&file, "").unwrap();
    let saved = || typist::count(&fs::read_to_string(&file).unwrap());
    let start = || {
        let mut superedit = Superedit::prepare();
        superedit.run("typist", &folder, "");
        let mut typist = superedit.meet("interface");
        let found = typist.next_number();
        (superedit, typist, found)
    };

    let (mut safe, mut lost) = (0, Vec::new());
    for round in 0..8 {
        let (mut superedit, mut typist, found) = start();
        lost.extend((found < safe).then(|| safe - found));

        // Each round kills at another moment between two saves.
        let enough = found + 10 + round;
        typist.wait_for_number(enough);
        let backend = superedit.meet("backend");
        backend.kill();
        backend.wait_until_gone();
        let backend = superedit.meet("backend");
        typist.wait_for_number(enough + 10);

        superedit.kill_interface();
        safe = typist.last_number().unwrap_or(enough + 10);
        backend.wait_until_gone();
        saved(); // Whichever save was the last, all of it is there.
    }

    let (mut superedit, mut typist, found) = start();
    lost.extend((found < safe).then(|| safe - found));
    assert!(lost.len() < 4, "so many digits were lost although they had been typed long enough before: {lost:?}");
    typist.wait_for_number(found + 10);
    superedit.close_input();
    let last = typist.last_number();
    superedit.meet("backend").wait_until_gone();
    assert_eq!(Some(saved()), last);
}

/// rust-analyzer runs Cargo in a group of its own, and Cargo runs a build script that never ends.
fn killed_during_cargo_check() {
    kill_each_side(|side| {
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
        kill_and_check(side, superedit, vec![build])
    });
}

fn python_debugger() {
    debugger("debugpy");
}

fn native_debugger() {
    debugger("lldb");
}

fn javascript_debugger() {
    debugger("js-debug");
}

/// Lets a debugger end its program, together with what that has started. Then stops debuggers from cleaning up after themselves, so
/// that their programs would go on for ever. Windows cannot freeze programs.
fn debugger(name: &str) {
    let start = |case: &str| {
        let folder = empty_folder(&format!("{name}-{case}")).join("debugged-program");
        fs::create_dir(&folder).unwrap();
        let mut superedit = Superedit::start_in(&folder, name);
        let programs = ["debugged-program", "child-of-debugged-program"].map(|name| superedit.meet(name));
        superedit.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
        (superedit, programs)
    };
    let (mut superedit, programs) = start("clean end");
    superedit.close_input();
    programs.into_iter().for_each(Witness::wait_until_gone);
    superedit.end();

    kill_each_side(|side| {
        let (mut superedit, programs) = start(&format!("{side:?}"));
        if cfg!(unix) {
            freeze(&superedit.only_child_of_backend());
        }
        kill_and_check(side, superedit, programs.into())
    });
}

/// Commits a file with a hook that runs this script. In it, `$tool` starts this program as a tool.
fn commit_with_hook(name: &str, script: &str) -> Superedit {
    let folder = empty_folder(name);
    let git = |arguments: &[&str]| {
        let mut git = Command::new("git");
        without_settings(&mut git, &folder);
        assert!(git.current_dir(&folder).args(arguments).status().unwrap().success(), "git {arguments:?} failed");
    };
    git(&["init", "--quiet"]);
    let hook = folder.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let program = env::current_exe().unwrap().to_str().unwrap().replace('\\', "/");
    fs::write(&hook, format!("#!/bin/sh\ntool=\"{program}\"\n{script}\n")).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    fs::write(folder.join("file"), "text").unwrap();

    let mut superedit = Superedit::prepare();
    superedit.run_with("interface", &folder, "", |command| without_settings(command, &folder));
    let path = |path: &Path| path.to_str().unwrap().to_owned();
    superedit
        .ask(Request::OpenFolder { path: path(&folder), trusted: true, chosen: Vec::new(), history: None })
        .unwrap();
    let paths = vec![path(&folder.join("file"))];
    superedit.ask(Request::Git(GitRequest::ApplyFiles { paths, side: Staged::Unstaged, solved: false })).unwrap();
    let Ok(Response::Status { stamp: seen, .. }) = superedit.ask(Request::Git(GitRequest::Status)) else {
        panic!("no status")
    };
    superedit.request(Request::Git(GitRequest::Commit { message: "message".into(), seen }));
    superedit
}

/// Lets Git see neither the settings of the person who runs the tests nor the repository around the folder.
fn without_settings(command: &mut Command, folder: &Path) {
    for (name, _) in env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("GIT_")) {
        command.env_remove(name);
    }
    command.env("GIT_CONFIG_GLOBAL", folder.join("no-settings")).env("GIT_CONFIG_NOSYSTEM", "1");
    command.env("GIT_CEILING_DIRECTORIES", folder.parent().unwrap());
    for name in ["GIT_AUTHOR_NAME", "GIT_AUTHOR_EMAIL", "GIT_COMMITTER_NAME", "GIT_COMMITTER_EMAIL"] {
        command.env(name, "test");
    }
}

/// The hook starts a program, which starts another one. All of them are in the group of Git, and not in that of the backend.
fn hanging_hook() {
    let start = |name: &str| {
        let mut superedit = commit_with_hook(&format!("hook-{name}"), "\"$tool\" tool stubborn");
        let hook = ["stubborn", "child-of-stubborn"].map(|name| superedit.meet(name));
        (superedit, hook)
    };
    kill_each_side(|side| {
        let (superedit, hook) = start(&format!("{side:?}"));
        kill_and_check(side, superedit, hook.into())
    });

    let (mut superedit, hook) = start("stop");
    superedit.request(Request::StopGit);
    hook.into_iter().for_each(Witness::wait_until_gone);
    let is_stopped = |message: &ToUi| {
        matches!(message, ToUi::Response { result: Ok(Response::CommitStopped { made: Some(false), .. }), .. })
    };
    while !is_stopped(&superedit.next_message()) {}
    superedit.end();
}

/// Git is stuck in the middle of a recording. Unlike a commit, it has no group of its own.
#[cfg(unix)]
fn stuck_recording() {
    kill_each_side(|side| {
        let home = empty_folder(&format!("history-{side:?}"));
        let folders = ["project", "programs", "state"].map(|name| home.join(name));
        folders.iter().for_each(|folder| fs::create_dir(folder).unwrap());
        let [project, programs, state] = folders;
        let (git, tool) = (programs.join("git"), env::current_exe().unwrap());
        let stuck = format!("case \"$*\" in *write-tree*) '{}' tool stubborn ;; esac", tool.display());
        fs::write(&git, format!("#!/bin/sh\nPATH=${{PATH#*:}}\n{stuck}\nexec git \"$@\"\n")).unwrap();
        fs::set_permissions(&git, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

        let mut superedit = Superedit::prepare();
        superedit.run_with("interface", &project, "", |command| {
            without_settings(command, &project);
            command.env("PATH", format!("{}:{}", programs.display(), env::var("PATH").unwrap()));
        });
        let path = |path: &Path| path.to_str().unwrap().to_owned();
        let open = Request::OpenFolder {
            path: path(&project),
            trusted: true,
            chosen: Vec::new(),
            history: Some(path(&state)),
        };
        superedit.ask(open).unwrap();
        let tools = ["stubborn", "child-of-stubborn"].map(|name| superedit.meet(name));
        kill_and_check(side, superedit, tools.into())
    });
}

/// It gets the signal of Ctrl+C before anything is killed, so it can bring back what it has put away.
#[cfg(unix)]
fn hook_that_tidies_up_at_the_end() {
    // If the parent signals readiness before forking, the child can miss Ctrl+C and hold up the trap.
    let superedit = commit_with_hook("hook-tidy", "trap 'echo > tidy; exit 1' INT\n(echo > started; exec sleep 60)");
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("processes/hook-tidy");
    let start = Instant::now();
    while !folder.join("started").exists() {
        assert!(start.elapsed() < PATIENCE, "the hook never started");
        thread::sleep(Duration::from_millis(5));
    }
    superedit.end();
    assert!(folder.join("tidy").exists());
}

/// The commit is over, so nobody can know any more whose group it is.
fn background_of_a_hook() {
    let script = "\"$tool\" tool background < /dev/null > /dev/null 2>&1 &";
    let mut superedit = commit_with_hook("hook-background", script);
    let mut background = superedit.meet("background");
    superedit.wait_for(|event| matches!(event, Event::GroupEnded { .. }));
    let backend = superedit.meet("backend");
    backend.kill();
    superedit.wait_for_end_of_backend();
    backend.wait_until_gone();
    assert!(background.is_there());
    superedit.end();
}

/// The lines come as news before the answer, and the processes still end as they should.
fn search_in_all_files() {
    let folder = empty_folder("search");
    fs::create_dir(folder.join("inside")).unwrap();
    fs::write(folder.join("inside/words.txt"), "one\ntwo needles\n").unwrap();
    fs::write(folder.join("other.txt"), "nothing\n").unwrap();
    let mut superedit = Superedit::start("");
    let query = text::Query { text: "Needle".into(), ..text::Query::default() };
    superedit.request(Request::Search {
        path: folder.to_str().unwrap().into(),
        query,
        only: "*.txt".into(),
        unsaved: vec![],
    });
    let mut found = Vec::new();
    let answer = loop {
        match superedit.next_message() {
            ToUi::Event(Event::Found { files, .. }) => found.extend(files),
            ToUi::Response { result, .. } => break result,
            ToUi::Event(_) => {}
        }
    };
    assert_eq!(answer, Ok(Response::Searched { left_out: Vec::new(), unread: 0, more: false }));
    let places: Vec<_> = found.iter().map(|file| (&*file.path, file.lines[0].start, &*file.lines[0].text)).collect();
    assert_eq!(places, [("inside/words.txt", text::Point { line: 1, utf16: 4 }, "two needles")]);
    superedit.end();
}

/// The backend sends far more than the interface takes.
fn slow_interface() {
    let mut superedit = Superedit::start("flood");
    let mut backend = superedit.meet("backend");
    let sent = backend.numbers_until_quiet();
    // The queues on the way hold 16 messages each, in two processes, and one more is in the hands of each thread and pipe.
    assert!(sent < 50, "{sent} messages were sent to an interface that takes none");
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
            let mut superedit = start("polite stubborn debugged slow");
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

/// The window closes, and the backend ends as it should. The interface must not wait for tools that are gone already.
fn leaving_after_a_clean_end() {
    let took_no_time = (0..20).any(|_| {
        let mut superedit = Superedit::start("polite");
        superedit.close_input();
        superedit.meet("backend").wait_until_gone();
        let start = Instant::now();
        superedit.end();
        start.elapsed() < Duration::from_secs(1)
    });
    assert!(took_no_time);
}

/// The interface takes no messages, so the end of the backend's output does not reach it.
fn busy_interface() {
    let mut superedit = Superedit::start("stubborn flood");
    let tools = ["stubborn", "child-of-stubborn"].map(|name| superedit.meet(name));
    let mut backend = superedit.meet("backend");
    backend.numbers_until_quiet();
    backend.kill();
    for witness in tools.into_iter().chain([backend]) {
        witness.wait_until_gone();
    }
    superedit.end();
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

fn new_window() {
    let mut superedit = Superedit::prepare();
    assert!(superedit.program(&["asks for a window"]).status().unwrap().success());
    superedit.meet("window:folder");
}

/// The debugged program gets no time, because its number could soon belong to a stranger.
fn new_backend_at_once() {
    // On a very slow machine, the two seconds can be over before the new backend has answered. That cannot happen every time.
    let worked = (0..20).any(|_| {
        let (mut superedit, tools) = start_with_all_kinds_of_tools();
        superedit.meet("backend").kill();
        superedit.wait_for_end_of_backend();
        assert!(matches!(superedit.ask(read_this_folder()), Ok(Response::Entries(_))));
        let [mut polite, mut stubborn, _, mut debugged, _] = <[Witness; 5]>::try_from(tools).ok().unwrap();
        debugged.last_words();
        let was_in_time = stubborn.is_there() && polite.last_words() == "goodbye";
        superedit.end();
        was_in_time
    });
    assert!(worked);
}

/// The group still exists, so only the news that the debugged program has ended can save it.
fn ended_program() {
    for side in [Side::Interface, Side::Backend] {
        let mut superedit = Superedit::start("ended stubborn");
        let others = ["stubborn", "child-of-stubborn", "backend"].map(|name| superedit.meet(name));
        let mut ended = superedit.meet("ended");
        superedit.wait_for(|event| matches!(event, Event::DebugEnded { .. }));
        match side {
            Side::Interface => superedit.kill_interface(),
            Side::Backend => others[2].kill(),
        }
        others.into_iter().for_each(Witness::wait_until_gone);
        // The debugged program is killed before the others, so it would be gone by now.
        assert!(ended.is_there());
        superedit.end();
    }
}

/// The system can give the number of an ended program to a new one, which may be anything. The interface takes no messages, so it
/// does not hear that the debugged program has ended before the backend dies.
#[cfg(unix)]
fn stranger_and_busy_interface() {
    use std::os::unix::process::CommandExt;
    let mut superedit = Superedit::prepare();
    let mut child = superedit.program(&["tool", "stranger"]).process_group(0).spawn().unwrap();
    let mut stranger = superedit.meet("stranger");
    superedit.run("silent interface", Path::new("."), &format!("ended:{} stubborn", child.id()));
    let tools = ["stubborn", "child-of-stubborn", "backend"].map(|name| superedit.meet(name));
    tools[2].kill();
    tools.into_iter().for_each(Witness::wait_until_gone);
    assert!(stranger.is_there());
    superedit.end();
    drop(stranger);
    child.wait().unwrap();
}

fn frozen_backend() {
    let mut superedit = Superedit::start("stubborn debugged");
    let witnesses = ["backend", "stubborn", "debugged", "child-of-debugged"].map(|name| superedit.meet(name));
    superedit.wait_for(|event| matches!(event, Event::DebugStarted { .. }));
    witnesses[0].freeze();
    // More than fits into a pipe, so the thread that writes is stuck too.
    superedit.request(Request::ReadDir { path: "x".repeat(1 << 20) });
    superedit.close_input();
    for witness in witnesses {
        witness.wait_until_gone();
    }
    superedit.end();
}

fn frozen_backend_and_hasty_interface() {
    let mut superedit = Superedit::prepare();
    superedit.run("hasty interface", Path::new("."), "stubborn");
    let witnesses = ["backend", "stubborn", "child-of-stubborn"].map(|name| superedit.meet(name));
    witnesses[0].freeze();
    superedit.end();
    witnesses.into_iter().for_each(Witness::wait_until_gone);
}

/// The backend must be the same version as the interface, so the new program at the old place would not do either.
fn updated_program() {
    let mut superedit = Superedit::prepare();
    superedit.program = empty_folder("update").join("superedit");
    fs::hard_link(env::current_exe().unwrap(), &superedit.program).unwrap();
    superedit.run("interface", Path::new("."), "");
    let backend = superedit.meet("backend");
    fs::remove_file(&superedit.program).unwrap();
    backend.kill();
    superedit.wait_for_end_of_backend();
    assert!(matches!(superedit.ask(read_this_folder()), Ok(Response::Entries(_))));
    superedit.end();
}

/// A Git hook can open the terminal by its name, and would wait there for an answer that nobody knows is needed.
fn terminal() {
    let mut superedit = Superedit::prepare();
    // Python runs a program in a new terminal.
    let mut python = superedit.command("python");
    python.args(["-c", "import pty, sys; pty.spawn(sys.argv[1:])"]).arg(env::current_exe().unwrap());
    python.arg("interface in terminal").env(roles::TOOLS, "terminal").stdin(Stdio::null()).stdout(Stdio::null());
    let mut python = python.spawn().unwrap();
    let interface = superedit.meet("interface-with-terminal");
    let backend = superedit.meet("backend-without-terminal");
    drop(interface);
    backend.wait_until_gone();
    python.wait().unwrap();
}
