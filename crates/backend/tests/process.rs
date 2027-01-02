//! What can only be shown with a backend in a process of its own: being killed, frozen, or started with other settings.
//!
//! Cargo runs this file as a plain program. Its first argument can make it the backend or a debugger. Otherwise it is the test, also
//! with a filter such as `debugger` that Cargo passes on.

mod clone;
mod debug;
#[path = "../../dap/tests/support/fake_adapter.rs"]
mod fake_debugger;
#[allow(dead_code, reason = "most of it is for the tests of language servers alone")]
#[path = "language/fake.rs"]
mod fake_server;
mod git;
mod history;
mod ignored;
mod new_project;
mod program_run;
mod support;
mod test_run;
mod together;
#[cfg(target_os = "linux")]
mod trash;

use protocol::{
    DebugRequest, Failure, GitRequest, HistoryRequest, LanguageAsk, Place, Request, Response, ToBackend, frame,
};
#[cfg(unix)]
use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};
use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};
use support::{Interface, empty_folder, save_request, saved, stamp, text_of};
#[cfg(unix)]
use support::{names_in, wait_for_writing};
use text::Point;

fn main() {
    let arguments: Vec<_> = env::args().skip(1).collect();
    match &arguments[..] {
        [role] if role == "--backend" => support::run_backend(io::stdin(), io::stdout()).unwrap(),
        [role, name] if role == "find" => println!("{:?}", backend::find_tool(name, &["--stdio"])),
        // `--run` is a program that the debugger starts.
        [role, ..] if role == "--debugger" || role.starts_with("--run") => fake_debugger::main(),
        names => run_tests(names),
    }
}

/// Runs all tests, or those whose name has one of these parts in it. Options are for the usual test programs, and here they change nothing.
fn run_tests(names: &[String]) {
    let mut tests: Vec<(&str, fn())> = vec![
        ("a_backend_killed_while_saving_leaves_the_old_file_or_the_new_one", killed_while_saving),
        ("tools_are_found_on_path_or_in_the_users_settings", finding_tools),
        ("programs_are_debugged_one_after_another", debug::one_after_another),
        ("a_program_starts_only_after_the_end_of_the_old_one", debug::during_the_end),
        ("starts_and_ends_of_programs_take_turns_whatever_is_asked", debug::any_order),
        ("a_stuck_debugger_holds_up_nothing_else_and_can_be_stopped", debug::stuck_debuggers),
        ("the_end_of_the_backend_ends_the_debugged_program", debug::end_of_the_backend),
        ("a_missing_debugger_is_explained", debug::missing_debuggers),
        ("a_node_that_cannot_run_a_file_is_explained", debug::node_without_types),
        ("a_program_that_is_stopped_while_node_is_asked_never_starts", debug::stopped_before_the_start),
        ("a_breakpoint_stops_in_all_seven_languages", debug::all_seven_languages),
        ("a_python_program_runs_in_the_environment_of_the_folder", debug::python_environments),
        ("a_javascript_program_ends_even_if_its_debugger_is_lost", debug::lost_js_debug),
        ("tools_are_refused_until_the_open_folder_is_trusted", tools_need_trust),
        ("the_backend_ends_within_five_seconds_even_if_its_workers_are_stuck", stuck_workers),
        ("the_backend_ends_in_time_while_all_tools_are_stuck", together::end_of_all),
        ("another_folder_or_less_trust_waits_for_no_stuck_tool", together::other_folder),
    ];
    tests.extend(git::TESTS);
    tests.extend(history::TESTS);
    #[cfg(unix)]
    tests.extend(history::ONLY_ON_UNIX);
    tests.extend(test_run::TESTS);
    tests.extend(program_run::TESTS);
    tests.extend(ignored::TESTS);
    tests.extend(new_project::TESTS);
    #[cfg(unix)]
    tests.extend(new_project::ONLY_ON_UNIX);
    tests.extend(clone::TESTS);
    #[cfg(unix)]
    tests.extend(clone::ONLY_ON_UNIX);
    #[cfg(unix)]
    tests.push(("a_change_during_a_slow_save_gets_the_true_answer", changed_while_saving));
    #[cfg(unix)]
    tests.push(("a_link_that_takes_the_place_of_a_file_during_its_save_stays", link_while_saving));
    #[cfg(target_os = "linux")]
    tests.push(("a_link_that_takes_the_place_of_a_folder_during_a_save_is_not_followed", folder_link_while_saving));
    #[cfg(unix)]
    tests.push(("the_tests_run_the_same_if_nothing_can_be_reported", test_run::unwritable_reports));
    #[cfg(unix)]
    tests.push(("killed_tests_leave_the_list_of_programs", test_run::killed_tests));
    #[cfg(target_os = "linux")]
    tests.push(("the_interface_hears_that_changes_were_missed", missed_changes));
    #[cfg(target_os = "linux")]
    tests.extend(trash::TESTS);
    #[cfg(target_os = "linux")]
    tests.push(("what_went_to_the_trash_is_listed_as_deleted_and_can_be_put_back", history::trashed));
    #[cfg(target_os = "linux")]
    tests.push(("a_file_whose_group_cannot_be_kept_opens_to_nobody_new", foreign_group));
    if names.iter().all(|part| !part.starts_with('-')) {
        tests.retain(|(name, _)| names.is_empty() || names.iter().any(|part| name.contains(part)));
    }
    // All at once. A failure ends the program with an error when the scope ends.
    thread::scope(|scope| {
        for (name, test) in tests {
            thread::Builder::new().name(name.into()).spawn_scoped(scope, test).unwrap();
        }
    });
}

fn this_program() -> Command {
    Command::new(env::current_exe().unwrap())
}

fn start_backend() -> (Child, Interface) {
    start(this_program().arg("--backend"))
}

fn start(program: &mut Command) -> (Child, Interface) {
    let mut child = program.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let interface = Interface::new(child.stdin.take().unwrap(), child.stdout.take().unwrap());
    (child, interface)
}

fn end(mut child: Child, mut interface: Interface) {
    interface.close();
    assert!(child.wait().unwrap().success());
}

/// One request for each kind of tool that could run code from the opened folder.
fn tool_requests() -> [Request; 4] {
    let at = Place { path: "/a.py".into(), version: 1, point: Point { line: 0, utf16: 0 } };
    [
        Request::Language { at, ask: LanguageAsk::Complete },
        Request::Git(GitRequest::Status),
        Request::Debug(DebugRequest::Stop),
        Request::History(HistoryRequest::Deleted),
    ]
}

fn tools_need_trust() {
    let home = git::Home::new("trust", "");
    let trusted = home.repository("trusted");
    let stranger = home.repository("stranger");
    let (child, mut interface) = home.backend();
    let answers = |interface: &mut Interface| tool_requests().map(|request| interface.ask(request));
    let refused = [const { Err(Failure::Untrusted) }; 4];

    assert_eq!(answers(&mut interface), refused, "no folder is open");
    interface.open(&stranger, false);
    assert_eq!(answers(&mut interface), refused);
    // Looking at the files of a stranger is safe.
    let path = text_of(&stranger.join("file"));
    assert!(matches!(interface.ask(Request::ReadFile { path }), Ok(Response::File { .. })));

    interface.open(&trusted, true);
    let [language, git, debug, history] = answers(&mut interface);
    assert_eq!(language, Err(Failure::Stale), "the document is not open");
    assert!(
        matches!(&git, Ok(Response::Status { branch, files, .. }) if branch == "main" && files.is_empty()),
        "{git:?}"
    );
    assert_eq!(debug, Ok(Response::Done));
    assert!(matches!(history, Err(Failure::Unsupported(_))), "nobody has asked for a history");
    // Trust belongs to one folder. It does not carry over to the next.
    interface.open(&stranger, false);
    assert_eq!(answers(&mut interface), refused);
    end(child, interface);
}

/// Nobody reads the output, and there are so many requests that every worker has to wait for it.
fn stuck_workers() {
    let home = git::Home::new("stuck", "");
    let folder = home.repository("project");
    let mut requests =
        vec![Request::OpenFolder { path: text_of(&folder), trusted: true, chosen: Vec::new(), history: None }];
    for _ in 0..100 {
        requests.extend(tool_requests());
        // The answers repeat the path, so together they are more than a pipe holds.
        requests.push(Request::ReadFile { path: format!("/missing/{}", "x".repeat(2000)) });
    }
    let mut child = home.command().stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    for (body, id) in requests.into_iter().zip(1..) {
        frame::write_frame(&mut input, &ToBackend::Request { id, body }).unwrap();
    }
    drop(input);
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    assert!(child.wait().unwrap().success(), "it did not end in time");
}

/// Kills the backend at a random moment of a save, many times. Then a new one gets the same save again, as after a real crash.
fn killed_while_saving() {
    let folder = empty_folder("killed");
    let file = folder.join("file.txt");
    // Large, so that writing takes a while. Each text has its own letter, so a mix would show.
    let text = |round: u8| char::from(b'a' + round % 26).to_string().repeat(1 << 20);
    let mut old = text(0);

    let (child, mut interface) = start_backend();
    let id = interface.request(save_request(&file, &old, None));
    let begin = Instant::now();
    assert!(interface.answer(id) == saved(&old));
    let time_of_a_save = begin.elapsed();
    end(child, interface);

    for round in 1..=40 {
        let new = text(round);
        let save = save_request(&file, &new, Some(stamp(&old)));
        let (mut child, mut interface) = start_backend();
        // The first answer shows that the backend runs, so that the kill does not hit its start.
        interface.ask(Request::ReadDir { path: text_of(&folder) }).unwrap();
        interface.request(save.clone());
        let part = RandomState::new().hash_one(round) % 1000;
        let kill_at = Instant::now() + time_of_a_save * part as u32 / 1000;
        // Look all the time, because a mix that exists for a moment is one that a kill can leave behind.
        while Instant::now() < kill_at {
            check_is_whole(&file, &old, &new);
        }
        child.kill().unwrap();
        child.wait().unwrap();
        check_is_whole(&file, &old, &new);

        let (child, mut interface) = start_backend();
        assert!(interface.ask(save) == saved(&new), "round {round}: the repeated save failed");
        end(child, interface);
        assert!(fs::read_to_string(&file).unwrap() == new);
        old = new;
    }
}

fn check_is_whole(file: &Path, old: &str, new: &str) {
    let disk = fs::read_to_string(file).unwrap();
    assert!(disk == old || disk == new, "a mix of {} bytes", disk.len());
}

fn finding_tools() {
    let folder = empty_folder("tools");
    let [first, second, home] = ["first", "second", "home"].map(|name| folder.join(name));
    let settings = home.join(".config/superedit");
    for new in [&first, &second, &settings] {
        fs::create_dir_all(new).unwrap();
    }
    let windows = cfg!(windows);
    let on_both = if windows { "both.exe" } else { "both" };
    fs::write(first.join(on_both), "").unwrap();
    fs::write(second.join(on_both), "").unwrap();
    // How npm installs a tool on Windows: the file without an ending is for other systems and cannot be started there.
    let from_npm = if windows { "from-npm.cmd" } else { "from-npm" };
    fs::write(second.join("from-npm"), "").unwrap();
    fs::write(second.join(from_npm), "").unwrap();
    fs::create_dir(first.join("from-npm.exe")).unwrap();
    // pyenv does the same with a `.bat` file.
    let from_pyenv = if windows { "from-pyenv.bat" } else { "from-pyenv" };
    fs::write(second.join(from_pyenv), "").unwrap();
    if windows {
        fs::write(first.join("from-pyenv"), "").unwrap();
    }

    let find = |name: &str| {
        let output = this_program()
            .args(["find", name])
            .env("PATH", env::join_paths([Path::new("."), &first, &second]).unwrap())
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            // With "." on PATH, this would find a program that came with a project.
            .current_dir(&settings)
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim_end().to_string()
    };
    let command = |program: &str, args: &[&str]| format!("Ok(ToolCommand {{ program: {program:?}, args: {args:?} }})");

    for name in ["both", on_both] {
        assert_eq!(find(name), command(&text_of(&first.join(on_both)), &["--stdio"]));
    }
    assert_eq!(find("from-npm"), command(&text_of(&second.join(from_npm)), &["--stdio"]));
    assert_eq!(find("from-pyenv"), command(&text_of(&second.join(from_pyenv)), &["--stdio"]));
    fs::write(settings.join("planted"), "").unwrap();
    assert!(find("planted").contains("planted was not found on PATH"));

    let absolute = text_of(&folder.join("not on path"));
    let json = serde_json::json!({ "own": [absolute, "a b"], "both": ["from-npm"], "empty": [] }).to_string();
    fs::write(settings.join("tools.json"), json).unwrap();
    assert_eq!(find("own"), command(&absolute, &["a b"]));
    assert_eq!(find("both"), command(&text_of(&second.join(from_npm)), &[]));
    assert!(find("empty").contains("no program for empty"));

    // A mistake in the settings is explained. Quietly using another program would confuse the user.
    fs::write(settings.join("tools.json"), "{").unwrap();
    assert!(find("both").contains("tools.json"));
}

/// Starting a separate `kill` can take longer than the whole read. Wait for the backend to stop before touching its files.
#[cfg(unix)]
fn freeze(child: &Child) -> Frozen<'_> {
    let pid = Pid::from_child(child);
    kill_process(pid, Signal::STOP).unwrap();
    let stopped = rustix::io::retry_on_intr(|| waitpid(Some(pid), WaitOptions::UNTRACED)).unwrap();
    assert!(stopped.is_some_and(|(_, status)| status.stopped()));
    Frozen(child)
}

/// Even a failed assertion must not leave a stopped backend behind.
#[cfg(unix)]
struct Frozen<'a>(&'a Child);

#[cfg(unix)]
impl Drop for Frozen<'_> {
    fn drop(&mut self) {
        let resumed = kill_process(Pid::from_child(self.0), Signal::CONT);
        if !thread::panicking() {
            resumed.unwrap();
        }
    }
}

/// Freezes the backend while it writes the text, until it is too late for another try.
#[cfg(unix)]
fn changed_while_saving() {
    let folder = empty_folder("slow");
    let file = folder.join("file.txt");
    let ours = "x".repeat(text::MAX_BYTES);
    let (child, mut interface) = start_backend();
    for (change, right) in [("theirs", Err(Failure::Conflict)), (&ours, saved(&ours))] {
        // Sometimes the save is over before it freezes. That cannot happen every time.
        let was_right = (0..100).any(|_| {
            fs::write(&file, "old").unwrap();
            let id = interface.request(save_request(&file, &ours, Some(stamp("old"))));
            wait_for_writing(&file, 3);
            let frozen = freeze(&child);
            let is_frozen = names_in(&folder).len() == 2;
            if is_frozen {
                fs::write(&file, change).unwrap();
                thread::sleep(Duration::from_secs(1));
            }
            drop(frozen);
            let answer = interface.answer(id);
            assert!(!matches!(answer, Err(Failure::Failed(_))), "{answer:?}");
            is_frozen && answer == right
        });
        assert!(was_right);
        assert!(fs::read_to_string(&file).unwrap() == change);
        assert_eq!(names_in(&folder), ["file.txt"]);
    }
    end(child, interface);
}

/// Freezes the backend while it writes the text, and puts a link where the file is or will be. The save would take the link
/// away. It has found the real place of the file before, so it would not even notice.
#[cfg(unix)]
fn link_while_saving() {
    let folder = empty_folder("slow-link");
    let (file, other) = (folder.join("file.txt"), empty_folder("slow-link-other").join("other.txt"));
    let ours = "x".repeat(text::MAX_BYTES);
    let (child, mut interface) = start_backend();
    let gone = "it is a link to a file that is gone";
    for (old, right) in [(Some("old"), Err(Failure::Conflict)), (None, Err(Failure::Failed(gone.into())))] {
        // Sometimes the save is over before it freezes. That cannot happen every time.
        let was_right = (0..100).any(|_| {
            for name in [&file, &other] {
                let _ = fs::remove_file(name);
                if let Some(old) = old {
                    fs::write(name, old).unwrap();
                }
            }
            let id = interface.request(save_request(&file, &ours, old.map(stamp)));
            let is_writing = || names_in(&folder).iter().any(|name| name.contains(".superedit-"));
            let start = Instant::now();
            while !is_writing() && !interface.is_answered(id) {
                assert!(start.elapsed() < support::PATIENCE, "the save did not create a temporary file");
            }
            let frozen = freeze(&child);
            let is_frozen = is_writing();
            if is_frozen {
                let _ = fs::remove_file(&file);
                std::os::unix::fs::symlink(&other, &file).unwrap();
            }
            drop(frozen);
            let answer = interface.answer(id);
            let is_right = match (&answer, &right) {
                (Err(Failure::Failed(why)), Err(Failure::Failed(reason))) => why.contains(reason),
                _ => answer == right,
            };
            is_frozen && is_right && file.is_symlink() && names_in(&folder) == ["file.txt"]
        });
        assert!(was_right, "{old:?}");
        assert_eq!(fs::read_to_string(&other).ok().as_deref(), old);
    }
    end(child, interface);
}

/// Freezes the backend while it reads the file that it is about to replace, moves the folder away and puts a link to another
/// folder there, with a file that holds the same. The save would replace that file.
#[cfg(target_os = "linux")]
fn folder_link_while_saving() {
    let folder = empty_folder("slow-folder");
    let [real, aside, other] = ["real", "aside", "other"].map(|name| folder.join(name));
    let (old, ours) = ("o".repeat(text::MAX_BYTES), "x".repeat(text::MAX_BYTES));
    fs::create_dir(&other).unwrap();
    fs::write(other.join("file.txt"), &old).unwrap();
    let (child, mut interface) = start_backend();
    let files = format!("/proc/{}/fd", child.id());
    let is_open = || {
        let is_it = |open: fs::DirEntry| fs::read_link(open.path()).is_ok_and(|path| path.ends_with("real/file.txt"));
        fs::read_dir(&files).unwrap().flatten().any(is_it)
    };
    // Sometimes it freezes too early or too late. That cannot happen every time.
    let was_refused = (0..100).any(|_| {
        fs::create_dir(&real).unwrap();
        fs::write(real.join("file.txt"), &old).unwrap();
        let id = interface.request(save_request(&real.join("file.txt"), &ours, Some(stamp(&old))));
        let start = Instant::now();
        while !is_open() && !interface.is_answered(id) {
            assert!(start.elapsed() < support::PATIENCE, "the save did not open the original file");
        }
        let frozen = freeze(&child);
        let is_frozen = is_open() && names_in(&real).len() == 1;
        if is_frozen {
            fs::rename(&real, &aside).unwrap();
            std::os::unix::fs::symlink(&other, &real).unwrap();
        }
        drop(frozen);
        let answer = interface.answer(id);
        let is_untouched = fs::read_to_string(other.join("file.txt")).unwrap() == old;
        let _ = fs::remove_file(&real);
        for made in [&real, &aside] {
            let _ = fs::remove_dir_all(made);
        }
        is_frozen && answer == Err(Failure::Conflict) && is_untouched && names_in(&other) == ["file.txt"]
    });
    assert!(was_refused);
    end(child, interface);
}

/// Freezes the backend, so that more changes pile up in the system than it keeps for a program.
#[cfg(target_os = "linux")]
fn missed_changes() {
    use protocol::Event;

    let home = git::Home::new("lost", "");
    let folder = home.repository("project");
    let (child, mut interface) = home.backend();
    interface.open(&folder, true);
    let limit: usize = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events").unwrap().trim().parse().unwrap();

    let frozen = freeze(&child);
    // Two files in turn, because the system counts equal changes in a row as one.
    for _ in 0..=limit {
        fs::write(folder.join("a"), "").unwrap();
        fs::write(folder.join("b"), "").unwrap();
    }
    // The news of this one is certainly lost. The backend must find the folder by itself.
    fs::create_dir(folder.join("made-meanwhile")).unwrap();
    // Nor does anybody say that this is no repository any more.
    fs::rename(folder.join(".git"), folder.with_file_name("gone")).unwrap();
    drop(frozen);

    // Once it hears this, all folders are watched again.
    interface.wait_for(|event| *event == Event::ChangesMissed);
    let path = text_of(&folder.join("made-meanwhile/file"));
    fs::write(&path, "text").unwrap();
    interface.wait_for(|event| *event == Event::FileChanged { path: path.clone(), stamp: Some(stamp("text")) });
    end(child, interface);
}

/// Runs the backend where the system knows no groups, so none can be kept. For a user outside a file's group it is the same.
#[cfg(target_os = "linux")]
fn foreign_group() {
    use std::os::unix::fs::PermissionsExt;
    let folder = empty_folder("foreign-group");
    let (child, mut interface) =
        start(Command::new("unshare").arg("--user").arg(env::current_exe().unwrap()).arg("--backend"));
    for (before, after) in [(0o660, 0o600), (0o775, 0o755), (0o600, 0o600), (0o604, 0o600)] {
        let file = folder.join(format!("{before:o}"));
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(before)).unwrap();
        assert_eq!(interface.save(&file, "new", Some(stamp("old"))), saved("new"));
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o7777, after);
    }
    end(child, interface);
}
