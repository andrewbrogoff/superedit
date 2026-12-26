//! Real ConPTY launches. The test executable also plays the host, a busy program, and a backend that dies.

use crate::support::{PATIENCE, empty_folder, text_of};
use backend::terminal::{self, Launch, Terminal, WindowSize, start};
use protocol::ToolCommand;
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
        Some("--terminal-host") => return terminal::host(),
        Some("--burst") => {
            assert_eq!(env::args().skip(2).collect::<Vec<_>>(), ARGUMENTS);
            assert_eq!(env::var("TERM").unwrap(), "xterm-256color");
            assert_eq!(env::var("COLORTERM").unwrap(), "truecolor");
            assert_eq!(env::var("PATH").unwrap(), "chosen");
            assert!(env::var_os("TEMP").is_none());
            assert!(Path::new("here").exists());
            println!("READY");
            assert_eq!(io::stdin().lines().next().unwrap().unwrap(), "go");
            for line in 0..16384 {
                println!("{line:064}");
            }
            println!("TAIL3141");
            return ExitCode::from(7);
        }
        Some("--wait") => thread::park(),
        Some("--tail") => println!("after exit"),
        Some("--replace") => {
            io::stdin().lines().next().unwrap().unwrap();
            let shell = Command::new(env::current_dir().unwrap().join("bash.exe")).arg("--wait").spawn().unwrap();
            fs::write("replacement", shell.id().to_string()).unwrap();
            std::process::exit(0);
        }
        Some("--tree") => {
            let mut child = Command::new(env::current_exe().unwrap()).arg("--wait").spawn().unwrap();
            fs::write("ids.tmp", format!("{} {}", std::process::id(), child.id())).unwrap();
            fs::rename("ids.tmp", "ids").unwrap();
            child.wait().unwrap();
        }
        Some("--backend") => {
            io::stdin().read_exact(&mut [0]).unwrap();
            let folder = env::current_dir().unwrap();
            let _terminal = open(&folder, "--tree");
            thread::park();
        }
        _ => {
            let (done, end) = mpsc::channel();
            thread::spawn(move || {
                let root = empty_folder("terminal ü");
                eprintln!("Startup and cancellation");
                failed_start(&root);
                eprintln!("Output after exit");
                paused(&root);
                drain(&root);
                replacement(&root);
                eprintln!("PowerShell and a sibling");
                shell_and_sibling(&root);
                eprintln!("Process cleanup");
                for backend_dies in [true, false] {
                    crash(&root, backend_dies);
                }
                done.send(()).unwrap();
            });
            end.recv_timeout(PATIENCE * 2).expect("Windows terminal tests did not finish");
        }
    }
    ExitCode::SUCCESS
}

fn program(role: &str) -> ToolCommand {
    ToolCommand { program: text_of(&env::current_exe().unwrap()), args: vec![role.into()] }
}

fn open(root: &Path, role: &str) -> Terminal {
    start(root, root, Launch::Program(program(role)), HashMap::new(), SIZE, |_| Ok(())).unwrap()
}

fn failed_start(root: &Path) {
    let attempt = |command, folder: &Path, size, register: fn(u32) -> io::Result<()>| {
        start(root, folder, Launch::Program(command), HashMap::new(), size, register)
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
    let cancelled = start(root, root, Launch::Program(program("--tree")), HashMap::new(), SIZE, |id| {
        assert!(alive(id));
        assert!(fs::rename(root, root.with_file_name("renamed")).is_err());
        Err(Error::other("cancelled"))
    });
    assert_eq!(cancelled.err().unwrap().to_string(), "cancelled");
    assert!(!root.join("ids").exists());
    let closed =
        Command::new(env::current_exe().unwrap()).arg("--terminal-host").stdin(Stdio::null()).status().unwrap();
    assert!(!closed.success());
}

fn paused(root: &Path) {
    let mut host = 0;
    let mut terminal = start(root, root, Launch::Program(program("--tail")), HashMap::new(), SIZE, |id| {
        host = id;
        Ok(())
    })
    .unwrap();
    let (wake, control) = flume::bounded(1);
    assert!(terminal.wait(&control, &mut [], &[]).unwrap().exit.unwrap().success());
    let process = HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION, false, host).unwrap();
    let cpu = || {
        let (_, _, kernel, user) = process.GetProcessTimes().unwrap();
        u64::from(kernel) + u64::from(user)
    };
    let before = cpu();
    thread::spawn(move || {
        // Measure an idle second, longer than the drain timeout.
        thread::sleep(Duration::from_secs(1));
        wake.send(()).unwrap();
    });
    assert!(terminal.wait(&control, &mut [], &[]).unwrap().control);
    assert!(cpu() - before < 500_000, "over 50 ms of CPU at rest");
    let (_wake, control) = flume::bounded(1);
    let resumed = Instant::now();
    let mut data = Vec::new();
    loop {
        let mut bytes = [0; 11];
        let count = terminal.wait(&control, &mut bytes, &[]).unwrap().read.unwrap();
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
    let mut terminal = start(root, &directory, Launch::Program(command), changes, SIZE, |_| Ok(())).unwrap();
    let (_wake, control) = flume::bounded(1);
    let mut data = Vec::new();
    let mut buffer = [0; 32768];
    let mut input = &b"go\r"[..];
    let mut exit = None;
    let mut end = false;
    while !end {
        let ready = !input.is_empty() && data.windows(5).any(|word| word == b"READY");
        let activity = terminal
            .wait(&control, if ready { &mut [] } else { &mut buffer }, if ready { input } else { &[] })
            .unwrap();
        input = &input[activity.written..];
        if let Some(count) = activity.read {
            assert!(!ready);
            data.extend_from_slice(&buffer[..count]);
            end = count == 0;
        }
        if let Some(status) = activity.exit {
            assert!(exit.replace(Instant::now()).is_none());
            assert_eq!(status.code(), Some(7));
        }
    }
    assert!(exit.unwrap().elapsed() >= Duration::from_millis(240));
    assert!(data.len() >= 1024 * 1024);
    assert!(data.windows(8).any(|word| word == b"TAIL3141"));
}

fn replacement(root: &Path) {
    fs::copy(env::current_exe().unwrap(), root.join("bash.exe")).unwrap();
    let mut terminal =
        start(root, root, Launch::Shell(program("--replace")), HashMap::new(), SIZE, |_| Ok(())).unwrap();
    let (_wake, control) = flume::bounded(1);
    assert_eq!(terminal.wait(&control, &mut [], b"\r").unwrap().written, 1);
    assert!(terminal.wait(&control, &mut [], &[]).unwrap().exit.unwrap().success());
    let shell = fs::read_to_string(root.join("replacement")).unwrap().parse().unwrap();
    assert!(alive(shell));
    assert!(terminal.programs().unwrap().is_empty());
    drop(terminal);
    gone(&[shell]);
}

fn alive(id: u32) -> bool {
    HPROCESS::OpenProcess(co::PROCESS::SYNCHRONIZE, false, id)
        .is_ok_and(|process| process.WaitForSingleObject(Some(0)).unwrap() == co::WAIT::TIMEOUT)
}

fn tree(root: &Path) -> Vec<u32> {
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

fn gone(ids: &[u32]) {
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
    let mut terminal = start(root, root, Launch::Shell(shell), changes, SIZE, |id| {
        host = id;
        Ok(())
    })
    .unwrap();
    let (wake, control) = flume::bounded(1);
    let mut sibling = open(root, "--wait");
    let name = Path::new(&tool).file_name().unwrap().to_str().unwrap();
    assert_eq!(sibling.programs().unwrap(), [name]);
    let mut data = Vec::new();
    for marker in ["READY", "WIDTH120"] {
        eprintln!("Waiting for {marker}");
        while !String::from_utf8_lossy(&data).contains(marker) {
            let mut bytes = [0; 4096];
            let activity = terminal.wait(&control, &mut bytes, &[]).unwrap();
            assert!(activity.exit.is_none(), "{}", String::from_utf8_lossy(&data));
            data.extend_from_slice(&bytes[..activity.read.unwrap()]);
        }
        assert!(terminal.programs().unwrap().is_empty());
        for num_cols in 81..=120 {
            terminal.resize(WindowSize { num_cols, ..SIZE }).unwrap();
        }
        assert_eq!(terminal.wait(&control, &mut [], b"\r").unwrap().written, 1);
    }
    let mut ids = tree(root);
    assert_eq!(terminal.programs().unwrap(), [name]);
    ids.extend([host, terminal.leader()]);
    wake.send(()).unwrap();
    assert!(terminal.wait(&control, &mut [], &[]).unwrap().control);
    assert!(terminal.stop().unwrap().is_empty());
    gone(&ids);
    assert!(alive(sibling.leader()));
    sibling.stop().unwrap();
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
        .arg("--backend")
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
