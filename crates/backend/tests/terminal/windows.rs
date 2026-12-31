//! Real ConPTY launches. The test executable also plays the host, a busy program, and a backend that dies.

use crate::support::{PATIENCE, empty_folder, text_of};
use backend::terminal::{self, Flow, Launch, Terminal, Terminals, WindowSize, start};
use protocol::{Event, TerminalAction, TerminalSize, ToUi, ToolCommand};
use std::collections::HashMap;
use std::io::{self, Error, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, fs, thread};
use win32job::{ExtendedLimitInfo, Job};
use winsafe::{HPROCESS, co};

const SIZE: WindowSize = WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };
const ARGUMENTS: [&str; 5] = ["", "two words", "a\tb", "a \"quote\"", "a path\\"];

pub fn run() -> ExitCode {
    match env::args().nth(1).as_deref() {
        Some("--terminal-host") if env::var_os("SUPEREDIT_TEST_WAITING_HOST").is_some() => {
            // Simulate a host stuck in CreateProcessW after receiving its launch request.
            protocol::frame::read_frame::<serde_json::Value>(&mut io::stdin()).unwrap().unwrap();
            fs::File::create_new(env::var_os("SUPEREDIT_TEST_WAITING_HOST").unwrap()).unwrap();
            thread::park();
        }
        Some("--slow") => {
            let root = env::current_dir().unwrap();
            let cancel = || root.join("waiting").exists();
            let now = Instant::now();
            let mut host = 0;
            let result = start(
                &root,
                &root,
                Launch::Program(program("--tree")),
                HashMap::new(),
                SIZE,
                |id| {
                    host = id;
                    Ok(())
                },
                &cancel,
            );
            assert_eq!(result.err().unwrap().to_string(), "the terminal start was cancelled");
            assert!(now.elapsed() < Duration::from_secs(5));
            gone(&[host]);
        }
        Some("--mark") => fs::write("ran", "").unwrap(),
        Some("--flood") => {
            io::copy(&mut io::repeat(b'x'), &mut io::stdout()).unwrap();
        }
        Some("--terminal-host") => {
            crate::pipe::wait_if_asked();
            return terminal::host();
        }
        Some("--burst") => {
            assert_eq!(env::args().skip(2).collect::<Vec<_>>(), ARGUMENTS);
            assert_eq!(env::var("TERM").unwrap(), "xterm-256color");
            assert_eq!(env::var("COLORTERM").unwrap(), "truecolor");
            assert!(env::vars().any(|(name, value)| name == "Path" && value == "chosen"));
            assert!(env::var_os("TEMP").is_none());
            assert!(Path::new("here").exists());
            println!("READY");
            assert_eq!(io::stdin().lines().next().unwrap().unwrap(), "go");
            let block = format!("{:063}\n", 0).repeat(1024);
            for _ in 0..64 {
                io::stdout().write_all(block.as_bytes()).unwrap();
            }
            println!("TAIL3141");
            return ExitCode::from(7);
        }
        Some("--listen") => {
            fs::write("listening", "").unwrap();
            if io::stdin().lines().next().is_some_and(|line| line.is_ok_and(|line| line == "late")) {
                fs::write("stolen", "").unwrap();
            }
        }
        Some("--wait") => thread::park(),
        Some("--tail") => {
            Command::new(env::current_exe().unwrap()).arg("--late").spawn().unwrap();
            std::process::exit(0);
        }
        Some("--late") => {
            while !Path::new("print").exists() {
                thread::sleep(Duration::from_millis(5));
            }
            println!("after exit");
        }
        Some("--build") => {
            for _ in 0..100 {
                assert!(Command::new("cmd").args(["/d", "/c", "exit"]).status().unwrap().success());
            }
        }
        Some("--tree") => {
            let mut child = Command::new(env::current_exe().unwrap()).arg("--wait").spawn().unwrap();
            fs::write("ids.tmp", format!("{} {}", std::process::id(), child.id())).unwrap();
            fs::rename("ids.tmp", "ids").unwrap();
            child.wait().unwrap();
        }
        Some("--tree-backend") => {
            io::stdin().read_exact(&mut [0]).unwrap();
            let folder = env::current_dir().unwrap();
            let _terminal = open(&folder, "--tree");
            thread::park();
        }
        _ => {
            let (done, end) = mpsc::channel();
            thread::spawn(move || {
                let root = empty_folder("terminal ü");
                failed_start(&root);
                changed_folder(&root);
                saving_on_stop(&root);
                busy(&root);
                resize_while_starting(&root);
                paused(&root);
                drain(&root);
                shell_and_sibling(&root);
                for backend_dies in [true, false] {
                    crash(&root, backend_dies);
                }
                done.send(()).unwrap();
            });
            end.recv_timeout(PATIENCE * 2).expect("Windows terminal tests did not finish");
            crate::pipe::run();
        }
    }
    ExitCode::SUCCESS
}

fn program(role: &str) -> ToolCommand {
    ToolCommand { program: text_of(&env::current_exe().unwrap()), args: vec![role.into()] }
}

fn open(root: &Path, role: &str) -> Terminal {
    start(root, root, Launch::Program(program(role)), HashMap::new(), SIZE, |_| Ok(()), &|| false).unwrap()
}

fn failed_start(root: &Path) {
    let attempt = |command, folder: &Path, size, register: fn(u32) -> io::Result<()>| {
        start(root, folder, Launch::Program(command), HashMap::new(), size, register, &|| false)
    };
    let never = |_| panic!("should have failed before registration");
    assert!(attempt(program("--tree"), root.parent().unwrap(), SIZE, never).is_err());
    for num_cols in [0, 32768] {
        assert!(attempt(program("--tree"), root, WindowSize { num_cols, ..SIZE }, never).is_err());
    }
    for path in ["local.exe", "C:\\bad\"path", "C:\\bad\0path"] {
        assert!(attempt(ToolCommand { program: path.into(), args: vec![] }, root, SIZE, never).is_err());
    }
    assert!(attempt(program("a\0b"), root, SIZE, never).is_err());
    let bad = ToolCommand { program: text_of(&root.join("missing.exe")), args: vec![] };
    assert!(attempt(bad, root, SIZE, |_| Ok(())).is_err());
    let cancelled = start(
        root,
        root,
        Launch::Program(program("--tree")),
        HashMap::new(),
        SIZE,
        |id| {
            assert!(alive(id));
            assert!(fs::rename(root, root.with_file_name("renamed")).is_err());
            Err(Error::other("cancelled"))
        },
        &|| false,
    );
    assert_eq!(cancelled.err().unwrap().to_string(), "cancelled");
    assert!(!root.join("ids").exists());
    let result = start(root, root, Launch::Program(program("--tree")), HashMap::new(), SIZE, |_| Ok(()), &|| true);
    assert_eq!(result.err().unwrap().to_string(), "the terminal start was cancelled");
    let slow = Command::new(env::current_exe().unwrap())
        .arg("--slow")
        .current_dir(root)
        .env("SUPEREDIT_TEST_WAITING_HOST", root.join("waiting"))
        .status()
        .unwrap();
    assert!(slow.success());
    let changes = HashMap::from([("Path".into(), None), ("PATH".into(), Some("other".into()))]);
    assert!(start(root, root, Launch::Program(program("--tree")), changes, SIZE, never, &|| false).is_err());
    let closed =
        Command::new(env::current_exe().unwrap()).arg("--terminal-host").stdin(Stdio::null()).status().unwrap();
    assert!(!closed.success());
}

fn paused(root: &Path) {
    let mut host = 0;
    let mut terminal = start(
        root,
        root,
        Launch::Program(program("--tail")),
        HashMap::new(),
        SIZE,
        |id| {
            host = id;
            Ok(())
        },
        &|| false,
    )
    .unwrap();
    assert!(terminal.wait(None, &mut [], &[], None).unwrap().exit.unwrap().success());
    assert!(!terminal.is_drained());
    let process = HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION, false, host).unwrap();
    let cpu = || {
        let (_, _, kernel, user) = process.GetProcessTimes().unwrap();
        u64::from(kernel) + u64::from(user)
    };
    let before = cpu();
    // Measure an idle second, longer than the drain timeout.
    let idle = Instant::now();
    assert_eq!(terminal.wait(None, &mut [], &[], Some(Duration::from_secs(1))).unwrap().read, None);
    assert!(idle.elapsed() >= Duration::from_millis(990));
    assert!(cpu() - before < 500_000, "over 50 ms of CPU at rest");
    // Start the quiet clock. A child that outlives the leader must restart it with the last line.
    let mut data = Vec::new();
    loop {
        let mut bytes = [0; 256];
        let Some(count) = terminal.wait(None, &mut bytes, &[], Some(Duration::from_millis(100))).unwrap().read else {
            break;
        };
        assert_ne!(count, 0);
    }
    let resumed = Instant::now();
    fs::write(root.join("print"), "").unwrap();
    loop {
        let mut bytes = [0; 11];
        let count = terminal.wait(None, &mut bytes, &[], None).unwrap().read.unwrap();
        if count == 0 {
            break;
        }
        data.extend_from_slice(&bytes[..count]);
    }
    assert!(resumed.elapsed() >= Duration::from_millis(250));
    assert!(String::from_utf8_lossy(&data).contains("after exit"));
}

fn drain(root: &Path) {
    let directory = root.join("working folder");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("here"), "").unwrap();
    let copy = root.join("a program ü.exe");
    fs::copy(env::current_exe().unwrap(), &copy).unwrap();
    let mut command = program("--burst");
    command.program = text_of(&copy);
    command.args.extend(ARGUMENTS.map(String::from));
    let changes = HashMap::from([
        ("Path".into(), Some("chosen".into())),
        ("TEMP".into(), None),
        ("term".into(), Some("wrong".into())),
    ]);
    let mut terminal = start(root, &directory, Launch::Program(command), changes, SIZE, |_| Ok(()), &|| false).unwrap();
    assert_eq!(terminal.programs().unwrap(), ["a program ü.exe"]);
    // Commands take priority. The child must see "go" as its first line.
    let (wake, control) = flume::bounded(1);
    wake.send(()).unwrap();
    let interrupted = terminal.wait(Some(&control), &mut [], b"stale\r", None).unwrap();
    assert!(interrupted.control);
    assert_eq!(interrupted.written, 0);
    let mut data = Vec::new();
    let mut buffer = [0; 32768];
    let mut input = &b"go\r"[..];
    let mut exit = None;
    while !terminal.is_drained() {
        let ready = !input.is_empty() && data.windows(5).any(|word| word == b"READY");
        let activity = terminal
            .wait(None, if ready { &mut [] } else { &mut buffer }, if ready { input } else { &[] }, None)
            .unwrap();
        input = &input[activity.written..];
        if let Some(count) = activity.read {
            assert!(!ready);
            data.extend_from_slice(&buffer[..count]);
        }
        if let Some(status) = activity.exit {
            assert!(exit.replace(status.code()).is_none());
        }
    }
    assert_eq!(exit, Some(Some(7)));
    assert!(data.len() >= 4 * 1024 * 1024);
    assert!(data.windows(8).any(|word| word == b"TAIL3141"));
}

fn alive(id: u32) -> bool {
    HPROCESS::OpenProcess(co::PROCESS::SYNCHRONIZE, false, id)
        .is_ok_and(|process| process.WaitForSingleObject(Some(0)).unwrap() == co::WAIT::TIMEOUT)
}

pub(crate) fn tree(root: &Path) -> Vec<u32> {
    let limit = Instant::now() + PATIENCE;
    while !root.join("ids").exists() {
        assert!(Instant::now() < limit, "no child");
        thread::sleep(Duration::from_millis(10));
    }
    let ids = fs::read_to_string(root.join("ids")).unwrap();
    fs::remove_file(root.join("ids")).unwrap();
    let ids: Vec<_> = ids.split_whitespace().map(|value| value.parse().unwrap()).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().copied().all(alive));
    ids
}

pub(crate) fn gone(ids: &[u32]) {
    let limit = Instant::now() + Duration::from_secs(5);
    while ids.iter().copied().any(alive) {
        assert!(Instant::now() < limit, "still alive in {ids:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn shell_and_sibling(root: &Path) {
    let mut shell = terminal::shell().unwrap();
    assert!(Path::new(&shell.program).is_absolute());
    assert!(shell.program.ends_with(r"\WindowsPowerShell\v1.0\powershell.exe"));
    shell.args = [
        "-NoProfile",
        "-Command",
        r"
        Start-Process -NoNewWindow -FilePath $env:TOOL -ArgumentList '--wait'
        Write-Output 'READY'
        $null = [Console]::ReadLine()
        Write-Output ('WIDTH' + [Console]::WindowWidth)
        $null = [Console]::ReadLine()
        & $env:TOOL --tree
    ",
    ]
    .map(String::from)
    .into();
    let tool = program("--tree").program;
    let changes = HashMap::from([("TOOL".into(), Some(tool.clone()))]);
    let mut host = 0;
    let mut terminal = start(
        root,
        root,
        Launch::Shell(shell),
        changes,
        SIZE,
        |id| {
            host = id;
            Ok(())
        },
        &|| false,
    )
    .unwrap();
    let mut sibling = open(root, "--wait");
    let name = Path::new(&tool).file_name().unwrap().to_str().unwrap();
    assert_eq!(sibling.programs().unwrap(), [name]);
    let mut data = Vec::new();
    for marker in ["READY", "WIDTH120"] {
        while !String::from_utf8_lossy(&data).contains(marker) {
            let mut bytes = [0; 4096];
            let activity = terminal.wait(None, &mut bytes, &[], None).unwrap();
            assert!(activity.exit.is_none(), "{}", String::from_utf8_lossy(&data));
            data.extend_from_slice(&bytes[..activity.read.unwrap()]);
        }
        assert!(terminal.programs().unwrap().is_empty());
        for num_cols in 81..=120 {
            terminal.resize(WindowSize { num_cols, ..SIZE }).unwrap();
        }
        terminal.before_a_key();
        assert_eq!(terminal.wait(None, &mut [], b"\r", None).unwrap().written, 1);
    }
    let mut ids = tree(root);
    assert_eq!(terminal.programs().unwrap(), [name]);
    ids.extend([host, terminal.leader()]);
    terminal.stop();
    assert!(terminal.is_drained());
    gone(&ids);
    assert!(alive(sibling.leader()));
    sibling.stop();
    gone(&[sibling.leader()]);
    let backend = HPROCESS::GetCurrentProcess();
    let before = backend.GetProcessHandleCount().unwrap();
    for _ in 0..10 {
        let terminal = open(root, "--wait");
        assert_eq!(terminal.programs().unwrap(), [name]);
        let id = terminal.leader();
        drop(terminal);
        gone(&[id]);
    }
    assert!(backend.GetProcessHandleCount().unwrap() <= before + 1);
}

fn crash(root: &Path, backend_dies: bool) {
    let job = Job::create_with_limit_info(ExtendedLimitInfo::new().limit_kill_on_job_close()).unwrap();
    let mut backend = Command::new(env::current_exe().unwrap())
        .arg("--tree-backend")
        .current_dir(root)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    job.assign_process(backend.as_raw_handle() as isize).unwrap();
    backend.stdin.take().unwrap().write_all(b"x").unwrap();
    let ids = tree(root);
    if backend_dies {
        backend.kill().unwrap();
    } else {
        drop(job);
    }
    gone(&ids);
    backend.wait().unwrap();
}

fn changed_folder(root: &Path) {
    let first = root.join("first");
    let link = root.join("approved");
    fs::create_dir(&first).unwrap();
    let point_to = |target: &Path| {
        let status = Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(&link).arg(target).status().unwrap();
        assert!(status.success());
    };
    // The approved path now leads elsewhere, even when it is also the requested working folder.
    fs::create_dir(&link).unwrap();
    fs::remove_dir(&link).unwrap();
    point_to(&first);
    let launch = || Launch::Program(program("--tree"));
    let replaced = start(&link, &link, launch(), HashMap::new(), SIZE, |_| panic!("replaced"), &|| false);
    assert!(replaced.err().unwrap().to_string().contains(&text_of(&first)));
    // The last cancellation check used to run after the junction had been checked for the last time.
    let outside = empty_folder("other-project-target");
    let change = || {
        if link.canonicalize().unwrap() == first.canonicalize().unwrap() {
            fs::remove_dir(&link).unwrap();
            point_to(&outside);
        }
        false
    };
    let changed = start(root, &link, Launch::Program(program("--mark")), HashMap::new(), SIZE, |_| Ok(()), &change);
    if let Ok(mut terminal) = changed {
        terminal.wait(None, &mut [], &[], None).unwrap();
        panic!("accepted a junction, ran outside project: {}", outside.join("ran").exists());
    }
    fs::remove_dir(&link).unwrap();
    let base = root.as_os_str().to_string_lossy().encode_utf16().count();
    let fits = root.join("a".repeat(257 - base));
    fs::create_dir(&fits).unwrap();
    drop(open(&fits, "--wait"));
    let long = root.join("a".repeat(258 - base));
    fs::create_dir_all(&long).unwrap();
    let result = start(root, &long, launch(), HashMap::new(), SIZE, |_| Ok(()), &|| false);
    assert!(result.err().unwrap().to_string().contains("too long"));
}

fn saving_on_stop(root: &Path) {
    let script = "process.on('SIGHUP',()=>{require('fs').writeFileSync('saved','yes');process.exit()});\
                  setInterval(()=>{},1000);console.log('READY')";
    let node = backend::find_tool("node", &["-e", script]).unwrap();
    let mut terminal = start(root, root, Launch::Program(node), HashMap::new(), SIZE, |_| Ok(()), &|| false).unwrap();
    let mut data = Vec::new();
    while !String::from_utf8_lossy(&data).contains("READY") {
        let mut bytes = [0; 512];
        let activity = terminal.wait(None, &mut bytes, &[], None).unwrap();
        assert!(activity.exit.is_none());
        data.extend_from_slice(&bytes[..activity.read.unwrap()]);
    }
    terminal.stop();
    assert_eq!(fs::read_to_string(root.join("saved")).unwrap(), "yes");
}

/// Run the worker directly so the dispatcher still sees the terminal as starting.
fn resize_while_starting(root: &Path) {
    let terminal = open(root, "--flood");
    let (send, events) = mpsc::sync_channel(1);
    let mut terminals = Terminals::default();
    let control = terminals.add(1, send).unwrap();
    let worker = thread::spawn(move || control.run(Ok(terminal)));

    // Let the window fill up so no more output can wake the worker.
    let mut flow = Flow::default();
    while flow.room() > 0 {
        let message = events.recv_timeout(PATIENCE).unwrap();
        let ToUi::Event(Event::TerminalOutput { bytes, .. }) = message else { panic!("{message:?}") };
        flow.sent(bytes.len());
    }
    // An invalid size makes delivery observable even with reads paused.
    let size = TerminalSize { columns: 0, rows: 24, cell_width: 8, cell_height: 16 };
    terminals.tell(1, TerminalAction::Resize(size));
    let message = events.recv_timeout(PATIENCE).unwrap();
    let ToUi::Event(Event::TerminalEnded { id: 1, code: None, reason }) = message else { panic!("{message:?}") };
    assert_eq!(reason, "the terminal size is out of range");
    worker.join().unwrap();
}

fn busy(root: &Path) {
    let mut build = open(root, "--build");
    while alive(build.leader()) {
        build.programs().unwrap();
        thread::yield_now();
    }

    assert!(build.wait(None, &mut [], &[], None).unwrap().exit.unwrap().success());
    let mut flood = open(root, "--flood");
    let paste = [b'a'; 32768];
    let mut accepted = 0;
    while accepted < 4 << 20 {
        let written = flood.wait(None, &mut [], &paste, Some(Duration::from_millis(500))).unwrap().written;
        if written == 0 {
            break;
        }
        accepted += written;
    }
    assert!(accepted > 0);
    for i in 0..900 {
        flood.resize(WindowSize { num_cols: 80 + i % 50, ..SIZE }).unwrap();
    }
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        let activity = flood.wait(None, &mut [0; 8192], &paste, Some(Duration::from_millis(500))).unwrap();
        assert!(Instant::now() < limit);
        if matches!(activity.read, Some(1..)) {
            break;
        }
    }
    flood.stop();
    gone(&[flood.leader()]);
}
