//! Runs the real program, as a user would. `SUPEREDIT_PROGRAM` can name another one, such as that of a package.

use journal::{Document, Journals};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Nothing takes this long, so a hang fails a test and does not block it.
const LIMIT: Duration = Duration::from_secs(60);

fn superedit() -> Command {
    let packaged = std::env::var_os("SUPEREDIT_PROGRAM");
    let mut command = Command::new(packaged.unwrap_or(env!("CARGO_BIN_EXE_superedit").into()));
    // On Linux, this keeps the tests out of the home folder.
    command.env("XDG_STATE_HOME", env!("CARGO_TARGET_TMPDIR"));
    command
}

fn run(command: &mut Command) -> Output {
    finish(command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap())
}

/// Waits for the end of a program.
fn finish(mut child: Child) -> Output {
    let deadline = Instant::now() + LIMIT;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("superedit was still running after a minute: {:?}", child.wait_with_output());
        }
        thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

/// Starts superedit with some code to show, and waits until it is there in colour. The window closes when the input ends.
fn show_code() -> Child {
    let mut child = superedit().arg("--smoke").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    let (send, lines) = mpsc::channel();
    // Reads to the end, because the program would fail if nobody read what it prints.
    thread::spawn(move || output.lines().for_each(|line| drop(send.send(line.unwrap()))));
    loop {
        match lines.recv_timeout(LIMIT) {
            Ok(line) if line == "in colour" => return child,
            Ok(_) => {}
            Err(error) => {
                child.kill().unwrap();
                panic!("superedit showed no colours: {error}, {}", child.wait().unwrap());
            }
        }
    }
}

#[test]
fn a_real_window_shows_code_in_colour_and_closing_it_ends_the_program() {
    let mut child = show_code();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(child.try_wait().unwrap(), None, "the window closed by itself");
    drop(child.stdin.take()); // This closes the window.
    let status = finish(child).status;
    assert!(status.success(), "{status}");
}

/// The unsaved text belongs to the folder that the program is started with, and its last line makes no sense. So we can see from
/// outside that it was found: superedit then keeps a copy for the user. The second start is without a folder.
#[test]
fn a_real_window_opens_its_folder_and_finds_the_text_that_a_crash_left_there_twice() {
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join("crash");
    let _ = fs::remove_dir_all(&home);
    let project = home.join("project");
    fs::create_dir_all(&project).unwrap();
    let below = if cfg!(target_os = "macos") { "Library/Application Support" } else { "" };
    let state = home.join(below).join("superedit");
    let project = project.canonicalize().unwrap();
    let entries = |folder: &Path| fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect::<Vec<_>>();
    let journals = state.join("journals");
    for arguments in [&[project.as_path()][..], &[]] {
        let _ = fs::remove_dir_all(&journals);
        let folder = project.to_str().unwrap().into();
        let document = Document::<()> { folder, path: None, stamp: None, text: "unsaved".into() };
        let before = Journals::new(&state);
        drop(before.create(document));
        assert!(before.finish(LIMIT));
        let journal = entries(&journals).into_iter().find(|path| path.is_dir()).unwrap();
        let text = entries(&journal).into_iter().find(|path| !path.ends_with("lock")).unwrap();
        File::options().append(true).open(text).unwrap().write_all(b"nonsense\n").unwrap();

        let mut command = superedit();
        command.args(arguments).stdin(Stdio::null());
        for variable in ["HOME", "XDG_STATE_HOME", "LOCALAPPDATA"] {
            command.env(variable, &home);
        }
        let mut child = command.spawn().unwrap();
        let start = Instant::now();
        let is_found =
            || entries(&journals).iter().any(|path| path.extension().is_some()) && state.join("folders.json").exists();
        while !is_found() && child.try_wait().unwrap().is_none() && start.elapsed() < LIMIT {
            thread::sleep(Duration::from_millis(20));
        }
        // Showing the text comes after finding it, and must not end the program.
        thread::sleep(Duration::from_millis(500));
        let end = child.try_wait().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(is_found() && end.is_none(), "the text was not found, or the window closed: {end:?}");
    }
}

/// Waits until a window has started its backend, and returns the number of that.
#[cfg(target_os = "linux")]
fn backend_of(window: &str) -> String {
    let start = Instant::now();
    let mut backend = String::new();
    while backend.is_empty() && start.elapsed() < LIMIT {
        thread::sleep(Duration::from_millis(20));
        let found = Command::new("pgrep").args(["--parent", window, "--full", "--", "--backend"]).output().unwrap();
        backend = String::from_utf8(found.stdout).unwrap();
    }
    backend
}

/// With the setting, the window gives the memory of old syntax trees back. The user's tools must not get it from the backend. It also needs
/// more addresses, so a user who limits those or the areas of memory keeps what they chose.
#[cfg(target_os = "linux")]
#[test]
fn the_window_has_a_setting_for_its_memory_unless_the_user_limits_that() {
    use rustix::process::{Resource, getrlimit};
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join("memory");
    fs::create_dir_all(&home).unwrap();
    let typed = home.join("typed");
    let _ = fs::remove_file(&typed);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_superedit"), &typed).unwrap();
    let inherited = getrlimit(Resource::As).current;
    let kilobytes = (inherited.unwrap_or(u64::MAX) / 1024).min(100_000_000);
    let limited = format!("ulimit -Sv {kilobytes} &&");
    let setting = inherited.is_none().then_some("glibc.malloc.arena_max=256");
    for (limit, expected) in [("", setting), (limited.as_str(), None), ("export MALLOC_ARENA_MAX=2;", None)] {
        let mut command = Command::new("sh");
        command.args(["-c", &format!("{limit} exec \"$0\" \"$1\"")]).args([&typed, &home]);
        command.env_remove("GLIBC_TUNABLES").env_remove("MALLOC_ARENA_MAX");
        command.env("HOME", &home).env("XDG_STATE_HOME", &home);
        let mut window = command.stdin(Stdio::null()).spawn().unwrap();
        let parent = window.id().to_string();
        let backend = backend_of(&parent);
        let variables = |id: &str| proc_file(id.trim(), "environ");
        let (of_window, of_backend) = (variables(&parent), variables(&backend));
        let name = proc_file(&parent, "cmdline");
        window.kill().unwrap();
        window.wait().unwrap();
        assert!(name.unwrap().starts_with(typed.to_str().unwrap()), "{limit}");
        assert_eq!(tunables(&of_window.unwrap()), expected, "{limit}");
        assert_eq!(tunables(&of_backend.unwrap()), None, "{limit}");
    }
}

#[cfg(target_os = "linux")]
fn tunables(environment: &str) -> Option<&str> {
    environment.split('\0').find_map(|entry| entry.strip_prefix("GLIBC_TUNABLES="))
}

/// What the system tells about a program. The user's variables need not be UTF-8.
#[cfg(target_os = "linux")]
fn proc_file(id: &str, name: &str) -> std::io::Result<String> {
    fs::read(format!("/proc/{id}/{name}")).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// An update can delete the file of a program that is just starting. The window must also survive writing to a backend that has died.
#[cfg(target_os = "linux")]
#[test]
fn a_restart_that_fails_changes_nothing() {
    use rustix::process::{Resource, getrlimit};
    if getrlimit(Resource::As).maximum.is_some() {
        writeln!(std::io::stderr(), "skipping failed restart test: the hard address space limit prevents a restart")
            .unwrap();
        return;
    }
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join("no-restart");
    fs::create_dir_all(&home).unwrap();
    let program = home.join("deleted-program");
    let _ = fs::remove_file(&program);
    fs::hard_link(env!("CARGO_BIN_EXE_superedit"), &program).unwrap();
    let mut command = Command::new("sh");
    let script = "ulimit -Sv unlimited && exec 3<\"$0\" && rm \"$0\" && exec /proc/self/fd/3 \"$1\"";
    command.args(["-c", script]).args([&program, &home]);
    command.env_remove("GLIBC_TUNABLES").env_remove("MALLOC_ARENA_MAX").env("HOME", &home).env("XDG_STATE_HOME", &home);
    let mut window = command.stdin(Stdio::null()).spawn().unwrap();
    let id = window.id().to_string();
    let backend = backend_of(&id);
    let (variables, status) = (proc_file(&id, "environ"), proc_file(&id, "status"));
    window.kill().unwrap();
    window.wait().unwrap();
    assert!(!backend.is_empty() && tunables(&variables.unwrap()).is_none());
    let status = status.unwrap();
    let ignored = status.lines().find_map(|line| line.strip_prefix("SigIgn:")).unwrap();
    const BROKEN_PIPE: u32 = 13;
    assert!(u64::from_str_radix(ignored.trim(), 16).unwrap() & 1 << (BROKEN_PIPE - 1) != 0, "{ignored}");
}

#[test]
fn an_unknown_argument_shows_how_to_use_the_program() {
    let output = run(superedit().arg("--smok"));
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr).unwrap().contains("usage: superedit"));
}

/// The reason must come before the window does, so it does not matter that there is no screen here.
#[test]
fn a_folder_that_cannot_be_opened_is_explained_in_the_terminal() {
    let output = run(superedit().env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY").arg("missing-parent/file.rs"));
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("missing-parent/file.rs cannot be opened"));
}

/// Without this check the program would wait forever, with nothing on screen or in the terminal.
#[cfg(target_os = "linux")]
#[test]
fn without_a_display_the_program_says_so_and_ends() {
    let output = run(superedit().env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY"));
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("there is no display"));
}

#[cfg(target_os = "linux")]
#[test]
fn without_graphics_drivers_the_program_gives_the_reason_and_ends() {
    // The second one is the older name of the first.
    let names = ["VK_DRIVER_FILES", "VK_ICD_FILENAMES", "__EGL_VENDOR_LIBRARY_FILENAMES"];
    let output = run(superedit().envs(names.map(|name| (name, "/no/such/folder"))).arg("--smoke"));
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("surface"));
}

/// Explorer has no console either, so what it starts would get one of its own, and a terminal would open for that.
#[cfg(windows)]
#[test]
fn no_terminal_opens_when_the_program_that_starts_superedit_has_none() {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x8;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CHILD: &str = "SUPEREDIT_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let mut detached = Command::new(std::env::current_exe().unwrap());
        detached.args(["--exact", "no_terminal_opens_when_the_program_that_starts_superedit_has_none", "--nocapture"]);
        // It has its own limits, and only it can stop the superedit that it starts.
        assert!(detached.env(CHILD, "").creation_flags(DETACHED_PROCESS).status().unwrap().success());
        return;
    }
    let mut child = show_code();
    // Each console belongs to a program with this name, which is a child of the first one that uses the console.
    let query = format!(
        "@(Get-CimInstance Win32_Process -ErrorAction Stop -Filter \"Name='conhost.exe' and ParentProcessId={}\").Count",
        child.id()
    );
    let consoles =
        run(Command::new("powershell").args(["-NoProfile", "-Command", &query]).creation_flags(CREATE_NO_WINDOW));
    drop(child.stdin.take()); // This closes the window.
    assert!(finish(child).status.success());
    assert!(consoles.status.success(), "{consoles:?}");
    assert_eq!(String::from_utf8(consoles.stdout).unwrap().trim(), "0");
}

#[test]
fn the_terminal_starter_refuses_a_missing_request_without_opening_a_window() {
    let role = if cfg!(windows) { "--terminal-host" } else { "--terminal-child" };
    let output = run(superedit().arg(role).stdin(Stdio::null()));
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

/// A second invocation can run without any display. Only the first process can have moved the caret.
#[test]
fn a_real_window_opens_a_file_at_a_place_and_takes_the_next_one() {
    let directory = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = directory.path();
    let project = home.join("project");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(project.join(".git"), "not a real repository").unwrap();
    let project = ui::real_folder(&project);
    let first = project.join("src").join("first.txt");
    let second = project.join("-second.txt");
    fs::write(&first, "one\ntwo\nthree").unwrap();
    fs::write(&second, "abc\nend").unwrap();
    let below = if cfg!(target_os = "macos") { "Library/Application Support" } else { "" };
    let state = home.join(below).join("superedit");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("trusted-folders.json"), serde_json::json!({project.to_str().unwrap():false}).to_string())
        .unwrap();
    let command = || {
        let mut command = superedit();
        for name in ["HOME", "USERPROFILE", "XDG_STATE_HOME", "LOCALAPPDATA"] {
            command.env(name, home);
        }
        command.current_dir(&project);
        command
    };
    let mut window = command().arg("src/first.txt:2:3").spawn().unwrap();
    let wait = |child: &mut Child, file: &Path, line: u32, column: u32| {
        let start = Instant::now();
        loop {
            let saved = fs::read(state.join("folders.json")).unwrap_or_default();
            if let Ok(folders) = serde_json::from_slice::<serde_json::Value>(&saved)
                && folders[0]["front"] == file.to_str().unwrap()
                && folders[0]["tabs"].as_array().unwrap().iter().any(|tab| {
                    tab["path"] == file.to_str().unwrap()
                        && tab["caret"] == serde_json::json!({"line":line,"utf16":column})
                })
            {
                break;
            }
            assert!(child.try_wait().unwrap().is_none() && start.elapsed() < LIMIT, "did not show {}", file.display());
            thread::sleep(Duration::from_millis(20));
        }
    };
    let check = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        wait(&mut window, &first, 1, 2);
        for argument in [".", "-second.txt:99", "src/first.txt:3"] {
            let result = run(command().arg("--").arg(argument).env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY"));
            assert!(result.status.success(), "{result:?}");
            assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), "opened in the running window");
            if argument == "-second.txt:99" {
                wait(&mut window, &second, 1, 3);
            }
        }
        wait(&mut window, &first, 2, 0);
    }));
    let _ = window.kill();
    window.wait().unwrap();
    if let Err(error) = check {
        std::panic::resume_unwind(error);
    }
}
