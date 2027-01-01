//! Terminals of a real backend in a process of its own, seen from the other end of the pipe.

#[cfg(unix)]
use crate::support::names_in;
use crate::support::{Interface, PATIENCE, empty_folder, saved, text_of};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{run, wait_if_asked};

#[cfg(unix)]
use crate::unix::is_gone;
use backend::terminal::{self, Flow, Launch, MOST_IN_PIECE, Terminals, WindowSize};
use proptest::prelude::*;
use protocol::{
    Event, Failure, MOST_TERMINAL_INPUT, Request, Response, TerminalAction, TerminalSize, ToBackend, ToolCommand,
};
#[cfg(unix)]
use rustix::process::getuid;
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::fs::Permissions;
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, thread};

const SIZE: TerminalSize = TerminalSize { columns: 80, rows: 24, cell_width: 8, cell_height: 16 };

/// Plays the user's shell. It leaves a file behind, then does what its first line says.
#[cfg(unix)]
const SHELL: &str = "#!/bin/sh\n: > ran\nstty -echo\nprintf R\nread -r line\neval \"$line\"\n";

#[cfg(unix)]
pub fn run() {
    let tests: [(&str, fn()); 23] = [
        ("flow", flow),
        ("cancelled_after_registration", cancelled_after_registration),
        ("numbers", numbers),
        ("running_programs", running_programs),
        ("answer_before_the_first_key", answer_before_the_first_key),
        ("resized_while_it_starts", resized_while_it_starts),
        ("slow_window", slow_window),
        ("late_window", late_window),
        ("full_in_both_directions", full_in_both_directions),
        ("stop_while_full", stop_while_full),
        ("job_after_the_shell", job_after_the_shell),
        ("never_registered", never_registered),
        ("one_floods", one_floods),
        ("cancelled_starts", cancelled_starts),
        ("lost_trust_and_another_folder", lost_trust_and_another_folder),
        ("environment", environment),
        ("link_in_place_of_the_folder", link_in_place_of_the_folder),
        ("too_early", too_early),
        ("too_late", too_late),
        ("all_bytes", all_bytes),
        ("killed_shell", killed_shell),
        ("bad_data", bad_data),
        ("the_end_of_the_backend", the_end_of_the_backend),
    ];
    thread::scope(|scope| {
        for (name, test) in tests {
            thread::Builder::new().name(name.into()).spawn_scoped(scope, test).unwrap();
        }
        #[cfg(target_os = "linux")]
        thread::Builder::new().name("held_open".into()).spawn_scoped(scope, held_open).unwrap();
    });
    // Real shells come last and one after the other. A Mac lists all programs at each start, and with more work beside it that
    // takes longer than a start may wait.
    own_settings();
    login_shells();
    no_environment();
}

/// Writes a program.
#[cfg(unix)]
fn install(file: &Path, text: &str) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
    fs::set_permissions(file, Permissions::from_mode(0o700)).unwrap();
}

/// What the window knows of one terminal.
#[derive(Default)]
struct Shell {
    output: Vec<u8>,
    /// All bytes since the start.
    received: usize,
    /// The pieces since the last receipt, and the bytes in them.
    pieces: usize,
    bytes: usize,
    end: Option<(Option<i32>, String)>,
    /// Why the terminal cannot use a project tool.
    #[cfg(unix)]
    left_out: Option<String>,
}

struct Window {
    folder: PathBuf,
    backend: Child,
    interface: Interface,
    shells: HashMap<u64, Shell>,
}

/// This program in another role. It gets nothing of the developer, so no shell of a test reads their settings or writes their history.
/// Only the place for the coverage of that process goes along.
#[cfg(unix)]
fn this_program(role: &str, home: &Path, name: &str) -> Command {
    let mut program = Command::new(env::current_exe().unwrap());
    let coverage = env::var_os("LLVM_PROFILE_FILE").map(|file| ("LLVM_PROFILE_FILE", file));
    program
        .arg(role)
        .env_clear()
        .envs(coverage)
        // The zsh of Ubuntu can ask something at its start, for example on GitHub's computers. The answer would be the first typed key.
        .env("skip_global_compinit", "1")
        .env("HOME", home)
        .env("XDG_RUNTIME_DIR", empty_folder(&format!("{name}.run")));
    program
}

impl Window {
    #[cfg(windows)]
    fn open(name: &str) -> Self {
        let home = empty_folder(&format!("{name}.home"));
        let mut command = Command::new(env::current_exe().unwrap());
        windows::configure(&mut command, &home);
        command.arg("--backend").env_remove("VIRTUAL_ENV").env_remove("RUSTUP_TOOLCHAIN");
        Self::with(empty_folder(name), &mut command)
    }

    #[cfg(unix)]
    fn open(name: &str) -> Self {
        let shell = empty_folder(name).canonicalize().unwrap().with_extension("shell");
        install(&shell, SHELL);
        Self::with_shell(name, &shell, None)
    }

    /// The user has only the programs of the system and those in `bin`. Our own files go to `run`.
    #[cfg(unix)]
    fn with_shell(name: &str, shell: &Path, zdotdir: Option<&str>) -> Self {
        let folder = empty_folder(name).canonicalize().unwrap();
        let home = empty_folder(&format!("{name}.home")).canonicalize().unwrap();
        let mut command = this_program("--backend", &home, name);
        command
            .env("SHELL", shell)
            .env("PATH", format!("{}:/usr/bin:/bin", home.join("bin").display()))
            .envs(zdotdir.map(|folder| ("ZDOTDIR", home.join(folder))));
        Self::with(folder, &mut command)
    }

    fn with(folder: PathBuf, backend: &mut Command) -> Self {
        let mut backend = backend.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut interface = Interface::new(backend.stdin.take().unwrap(), backend.stdout.take().unwrap());
        interface.open(&folder, true);
        Self { folder, backend, interface, shells: HashMap::new() }
    }

    /// A file of the user, outside the project.
    fn home(&self, file: &str) -> PathBuf {
        self.folder.with_extension("home").join(file)
    }

    fn tell(&mut self, id: u64, action: TerminalAction) {
        self.interface.send(&ToBackend::Terminal { id, action });
    }

    /// Asks for a terminal, and waits until its starter does. Returns its number and that of the session.
    #[cfg(unix)]
    fn begin(&mut self) -> (u64, u32) {
        let id = self.interface.request(Request::StartTerminal { size: SIZE });
        self.shells.insert(id, Shell::default());
        loop {
            match self.interface.next_news() {
                Event::TerminalSession { id: of, leader } => {
                    assert_eq!(of, id);
                    return (id, leader);
                }
                event => self.note(event),
            }
        }
    }

    /// Starts a terminal in which a program runs.
    #[cfg(unix)]
    fn start(&mut self, program: &str) -> u64 {
        let id = self.begin().0;
        self.started(id);
        self.read_until(id, "R");
        self.shells.get_mut(&id).unwrap().output.clear();
        self.tell(id, TerminalAction::Input(format!("{program}\n").into()));
        id
    }

    #[cfg(unix)]
    fn started(&mut self, id: u64) {
        self.tell(id, TerminalAction::Registered);
        match self.interface.answer(id) {
            Ok(Response::TerminalStarted { left_out, .. }) => {
                self.shells.get_mut(&id).unwrap().left_out = left_out;
            }
            other => panic!("{other:?}"),
        }
    }

    /// Types one line into a real shell, and returns how the shell ended. It waits until the shell reads keys, because a key that comes
    /// while a shell prepares the terminal for that can be lost. Shells then turn on `?2004`, which marks pasted text, and only the old
    /// bash of macOS does not. fish asks the terminal what it can do before it reads a line, and waits ten seconds if nobody answers.
    #[cfg(unix)]
    fn type_line(&mut self, line: &str) -> (Option<i32>, String) {
        let id = self.begin().0;
        self.started(id);
        let mut line = Some(format!("{line}\n"));
        while self.shells[&id].end.is_none() {
            self.receive();
            self.confirm(id);
            let output = &self.shells[&id].output;
            if (output.windows(8).any(|part| part == b"\x1b[?2004h") || output.ends_with(b"$ "))
                && let Some(line) = line.take()
            {
                self.tell(id, TerminalAction::Input(line.into()));
            }
            let output = &mut self.shells.get_mut(&id).unwrap().output;
            if output.windows(4).any(|part| part == b"\x1b[0c") {
                output.clear();
                self.tell(id, TerminalAction::Input(b"\x1b[?62c".to_vec()));
            }
        }
        self.shells[&id].end.clone().unwrap()
    }

    fn receive(&mut self) {
        let event = self.interface.next_news();
        self.note(event);
    }

    fn note(&mut self, event: Event) {
        match event {
            #[cfg(windows)]
            Event::TerminalSession { .. } => panic!("a Windows job needs no registration"),
            Event::TerminalOutput { id, bytes } => {
                assert!(bytes.len() <= MOST_IN_PIECE);
                let shell = self.shells.get_mut(&id).unwrap();
                assert!(shell.end.is_none(), "output after the end");
                shell.pieces += 1;
                shell.bytes += bytes.len();
                shell.received += bytes.len();
                // Fail before a broken shutdown loop fills memory with output from yes.
                assert!(shell.output.len() + bytes.len() <= 32 << 20, "terminal output did not stop");
                shell.output.extend(bytes);
            }
            Event::TerminalEnded { id, code, reason } => {
                assert!(self.shells.get_mut(&id).unwrap().end.replace((code, reason)).is_none(), "two ends");
            }
            _ => {}
        }
    }

    fn confirm(&mut self, id: u64) {
        let shell = self.shells.get_mut(&id).unwrap();
        (shell.pieces, shell.bytes) = (0, 0);
        let through = shell.received as u64;
        self.tell(id, TerminalAction::Parsed { through });
    }

    /// Confirms all output of one terminal until it says this.
    fn read_until(&mut self, id: u64, text: &str) {
        while !String::from_utf8_lossy(&self.shells[&id].output).contains(text) {
            assert_eq!(self.shells[&id].end, None);
            self.receive();
            self.confirm(id);
        }
    }

    /// Confirms all output until the end, and returns the exit code and the reason.
    fn finish(&mut self, id: u64) -> (Option<i32>, String) {
        while self.shells[&id].end.is_none() {
            self.receive();
            self.confirm(id);
        }
        self.shells[&id].end.clone().unwrap()
    }

    /// Takes output without confirming any until the backend has to pause, and checks that it does.
    fn fill(&mut self, id: u64) {
        let is_full = |shell: &Shell| shell.pieces == 16 || shell.bytes == 256 << 10;
        while !is_full(&self.shells[&id]) && self.shells[&id].end.is_none() {
            self.receive();
        }
        // The worker answers this between two reads. By the second answer it has met the limit.
        for _ in 0..2 {
            let answer = self.interface.ask(Request::Running { terminals: vec![id] });
            assert!(matches!(answer, Ok(Response::Running { .. })));
        }
        while self.interface.has_news() {
            self.receive();
        }
        let Shell { pieces, bytes, .. } = self.shells[&id];
        assert!(pieces <= 16 && bytes <= 256 << 10, "{pieces} pieces with {bytes} bytes");
    }

    /// Whatever the threads of the backend wait for is interrupted, as by the news that some program has ended. That is no reason to give up.
    /// Only Linux lets us choose the thread.
    #[cfg(unix)]
    fn interrupt(&self) {
        #[cfg(target_os = "linux")]
        for thread in fs::read_dir(format!("/proc/{}/task", self.backend.id())).unwrap() {
            // It can be gone by now.
            let _ = Command::new("kill").args(["-s", "CHLD"]).arg(thread.unwrap().file_name()).status();
        }
    }

    /// Whether the shell of the last start got to its first line.
    #[cfg(unix)]
    fn has_run(&self) -> bool {
        self.folder.join("ran").exists()
    }

    fn close(mut self) {
        self.interface.close();
        assert!(self.backend.wait().unwrap().success());
    }
}

fn ended(code: impl Into<Option<i32>>) -> (Option<i32>, String) {
    (code.into(), String::new())
}

/// Compares the count with a plain list of the pieces on their way.
fn flow() {
    let step = prop_oneof![(1..=MOST_IN_PIECE).prop_map(Ok), any::<prop::sample::Index>().prop_map(Err)];
    proptest!(|(steps in prop::collection::vec(step, 1..200))| {
        let (mut flow, mut sent, mut confirmed) = (Flow::default(), 0, 0);
        let mut ends = Vec::new();
        for step in steps {
            match step {
                Ok(bytes) => {
                    let bytes = bytes.min(flow.room());
                    if bytes > 0 {
                        flow.sent(bytes);
                        sent += bytes;
                        ends.push(sent);
                    }
                }
                Err(index) => {
                    let through = confirmed + index.index(sent - confirmed + 1);
                    prop_assert!(flow.confirm(through as u64));
                    confirmed = through;
                }
            }
            ends.retain(|end| *end > confirmed);
            let room = if ends.len() == 16 { 0 } else { (256 * 1024 - (sent - confirmed)).min(32 * 1024) };
            prop_assert_eq!(flow.room(), room);
            prop_assert!(!flow.confirm(sent as u64 + 1));
            prop_assert!(confirmed == 0 || !flow.confirm(confirmed as u64 - 1));
        }
    });
}

/// The trust can go right after the window has registered the terminal, and more can lie before that news.
fn cancelled_after_registration() {
    let root = empty_folder("cancelled-at-last").canonicalize().unwrap();
    let mut terminals = Terminals::default();
    let control = terminals.add(1, mpsc::sync_channel(1).0).unwrap();
    #[cfg(unix)]
    let mut control = control;
    let cancelled = control.cancelled();
    terminals.tell(1, TerminalAction::Registered);
    for _ in 0..3 {
        terminals.tell(1, TerminalAction::Resize(SIZE));
    }
    drop(terminals);
    #[cfg(windows)]
    let shell = ToolCommand {
        program: terminal::shell().unwrap().program,
        args: vec!["-Command".into(), "New-Item ran".into()],
    };
    #[cfg(unix)]
    let shell = ToolCommand { program: "/bin/sh".into(), args: vec!["-c".into(), ": > ran; read line".into()] };
    let size = WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };
    #[cfg(unix)]
    let register = |leader| control.register(leader);
    #[cfg(windows)]
    let register = |_| Ok(());
    let started = terminal::start(&root, &root, Launch::Shell(shell), HashMap::new(), size, register, &cancelled);
    assert_eq!(started.err().unwrap().to_string(), "the terminal start was cancelled");
    assert!(!root.join("ran").exists());
}

/// A number is free again once its terminal is over, also without Stop.
fn numbers() {
    let mut terminals = Terminals::default();
    let mut add = || terminals.add(1, mpsc::sync_channel(1).0);
    let first = add().unwrap();
    assert!(add().is_err());
    drop(first);
    assert!(add().is_ok());
}

#[cfg(unix)]
fn running_programs() {
    let mut window = Window::open("running-programs");
    let idle = window.start("printf A; read -r line");
    let busy = window.start("printf A; read -r line; /bin/sleep 100");
    window.read_until(idle, "A");
    window.read_until(busy, "A");
    let ask = |window: &mut Window| window.interface.ask(Request::Running { terminals: vec![idle, busy, 999] });
    assert_eq!(ask(&mut window), Ok(Response::Running { programs: vec![] }));
    window.tell(busy, TerminalAction::Input(b"\n".to_vec()));
    let programs = vec![(busy, "sleep".to_string())];
    let start = Instant::now();
    while ask(&mut window) != Ok(Response::Running { programs: programs.clone() }) {
        assert!(start.elapsed() < PATIENCE);
    }
    window.tell(busy, TerminalAction::Stop);
    assert_eq!(window.finish(busy), ended(None));
    assert_eq!(ask(&mut window), Ok(Response::Running { programs: vec![] }));
    window.close();
}

/// Many prompts ask where the cursor is, and only then start their helpers. The answer is not a key of the user.
#[cfg(unix)]
fn answer_before_the_first_key() {
    let mut window = Window::open("answer-first");
    let (id, _) = window.begin();
    window.tell(id, TerminalAction::Registered);
    window.read_until(id, "R");
    window.tell(id, TerminalAction::Answer(vec![b'x'; MOST_TERMINAL_INPUT + 1]));
    window.tell(
        id,
        TerminalAction::Answer(b"/bin/sleep 100 & printf H; read -r line; printf \"$line\"; read -r line\n".to_vec()),
    );
    window.read_until(id, "H");
    window.tell(id, TerminalAction::Input(b"key".to_vec()));
    window.tell(id, TerminalAction::Answer(b"-answer\n".to_vec()));
    window.read_until(id, "Hkey-answer");
    assert_eq!(
        window.interface.ask(Request::Running { terminals: vec![id] }),
        Ok(Response::Running { programs: vec![] })
    );
    assert!(!window.interface.news.contains(&Event::InputRefused { id }));
    window.tell(id, TerminalAction::Stop);
    assert_eq!(window.finish(id), ended(None));
    window.close();
}

/// The user can drag the edge of the panel before the shell is there.
#[cfg(unix)]
fn resized_while_it_starts() {
    let mut window = Window::open("resized-start");
    let (id, _) = window.begin();
    for columns in [70, 60] {
        window.tell(id, TerminalAction::Resize(TerminalSize { columns, rows: 18, ..SIZE }));
    }
    window.tell(id, TerminalAction::Registered);
    window.read_until(id, "R");
    window.tell(id, TerminalAction::Input(b"stty size; exit 0\n".to_vec()));
    assert_eq!(window.finish(id), ended(0));
    assert!(window.shells[&id].output.ends_with(b"R18 60\r\n"));
    window.close();
}

#[cfg(unix)]
fn slow_window() {
    let mut window = Window::open("slow-window");
    let id = window.start("dd if=/dev/zero bs=1024 count=1024 2>/dev/null; printf LAST; exit 7");
    while window.shells[&id].end.is_none() {
        window.fill(id);
        window.confirm(id);
    }
    let shell = &window.shells[&id];
    assert_eq!(shell.end, Some(ended(7)));
    assert_eq!(shell.output.len(), (1 << 20) + 4);
    assert!(shell.output.ends_with(b"\0LAST"));
    window.close();
}

/// The last words are still there when the window comes back long after the end of the shell. That time does not count as silence.
#[cfg(unix)]
fn late_window() {
    resume_after_exit(128);
    #[cfg(target_os = "linux")]
    {
        resume_after_exit(1536);
        // Keep the device open silently after the last byte. Reaching the limit does not prove any output was lost.
        for (bytes, reason) in
            [(0, ""), ((1 << 20) - 1, ""), (1 << 20, "Terminal output reached the 1 MiB shutdown limit")]
        {
            let mut window = Window::open("quiet-while-full");
            let job = format!(
                "exec 3<&0; setsid sh -c ': > ready; head -c {bytes} /dev/zero; exec cat' <&3 & while ! test -e ready; do :; done"
            );
            let id = exit_before_receipts(&mut window, &job);
            let before = window.shells[&id].received;
            assert_eq!(window.finish(id), (Some(7), reason.into()));
            assert_eq!(window.shells[&id].received - before, bytes);
            window.close();
        }

        // Fill the shutdown buffer before leaving the session. The detached writer gets no second allowance.
        let mut window = Window::open("flood-while-full");
        let id = exit_before_receipts(
            &mut window,
            "(trap '' HUP; trap 'head -c 1048576 /dev/zero; exec setsid yes' CONT; : > ready; while :; do :; done) & while ! test -e ready; do :; done",
        );
        let before = window.shells[&id].received;
        let (code, reason) = window.finish(id);
        assert_eq!(code, Some(7));
        assert!(reason.contains("1 MiB"), "{reason}");
        assert_eq!(window.shells[&id].received - before, 1 << 20);
        window.close();
    }
}

#[cfg(unix)]
fn exit_before_receipts(window: &mut Window, job: &str) -> u64 {
    let (id, leader) = window.begin();
    window.tell(id, TerminalAction::Registered);
    window.read_until(id, "R");
    let program =
        format!("i=0; while test $i -lt 16; do read -r line; printf x; i=$((i+1)); done; read -r line; {job}; exit 7");
    window.tell(id, TerminalAction::Input(format!("{program}\n").into()));
    for pieces in 1..=16 {
        window.tell(id, TerminalAction::Input(b"\n".to_vec()));
        while window.shells[&id].pieces < pieces {
            window.receive();
        }
    }
    window.tell(id, TerminalAction::Input(b"\n".to_vec()));
    // macOS keeps a program until its last output is read.
    let start = Instant::now();
    while cfg!(target_os = "linux") && !is_gone(&leader.to_string()) {
        assert!(start.elapsed() < PATIENCE, "shell did not exit");
        thread::yield_now();
    }
    // Hold receipts until after the job's one second to save.
    thread::sleep(Duration::from_millis(1500));
    while window.interface.has_news() {
        window.receive();
    }
    assert_eq!(window.shells[&id].pieces, 16);
    assert_eq!(window.shells[&id].end, None, "the window has not resumed reading yet");
    window.confirm(id);
    id
}

/// A job that outlives the shell must be able to finish saving even with all 16 pieces outstanding.
#[cfg(unix)]
fn resume_after_exit(kibibytes: usize) {
    let mut window = Window::open("late-window");
    let job = if cfg!(target_os = "linux") {
        format!(
            r#"(trap 'trap "" HUP; dd if=/dev/zero bs=1024 count={kibibytes} 2>/dev/null; : > saved; exit' HUP; : > ready; while :; do :; done) & while ! test -e ready; do :; done; printf LAST"#
        )
    } else {
        "printf LAST".into()
    };
    let id = exit_before_receipts(&mut window, &job);
    let end = window.finish(id);
    if cfg!(target_os = "linux") {
        assert!(window.folder.join("saved").exists());
    }
    let mut expected = b"xLAST".to_vec();
    if kibibytes >= 1024 {
        // The final x was already sent. LAST counts towards the 1 MiB kept during shutdown.
        expected.resize(1 + (1 << 20), 0);
        assert_eq!(end.0, Some(7));
        assert!(end.1.contains("left out"), "{end:?}");
    } else {
        assert_eq!(end, ended(7));
        if cfg!(target_os = "linux") {
            expected.resize(expected.len() + (kibibytes << 10), 0);
        }
    }
    assert!(window.shells[&id].output.ends_with(&expected));
    window.close();
}

#[cfg(unix)]
fn full_in_both_directions() {
    let mut window = Window::open("both-full");
    let id = window.start(
        "stty raw; printf R; dd if=/dev/zero bs=1024 count=1024 2>/dev/null; head -c 1048580; stty size; exit 0",
    );
    window.read_until(id, "R");
    window.fill(id);
    let paste: Vec<u8> =
        (0..).flat_map(|number| format!("{number}\n").into_bytes()).take(MOST_TERMINAL_INPUT).collect();
    // One byte too many is refused although nothing waits yet. The system takes a part of the next one, but nobody reads that.
    window.tell(id, TerminalAction::Input(vec![b'x'; MOST_TERMINAL_INPUT + 1]));
    window.tell(id, TerminalAction::Input(paste.clone()));
    window.tell(id, TerminalAction::Input(vec![b'y'; MOST_TERMINAL_INPUT]));
    window.tell(id, TerminalAction::Resize(TerminalSize { columns: 120, rows: 40, ..SIZE }));
    for _ in 0..2 {
        window.interface.wait_for(|event| *event == Event::InputRefused { id });
    }
    let file = window.folder.join("file");
    assert_eq!(window.interface.save(&file, "text", None), saved("text"));
    window.shells.get_mut(&id).unwrap().output.clear();
    window.confirm(id);
    // Until then the system may have taken less than these four bytes need.
    window.read_until(id, "0\n1\n2\n");
    window.tell(id, TerminalAction::Input(b"last".to_vec()));
    assert_eq!(window.finish(id), ended(0));
    let output = &window.shells[&id].output;
    let start = output.iter().position(|byte| *byte != 0).unwrap();
    let end = [&paste[..], b"last40 120\n"].concat();
    assert!(output[start..] == end, "{}", String::from_utf8_lossy(&output[output.len() - 100..]));
    window.close();
}

/// The job can only save its work if somebody reads what it prints, though the window does not.
#[cfg(unix)]
fn stop_while_full() {
    let mut window = Window::open("stop-while-full");
    // Stop deliberately discards output, even beyond the shutdown buffer. It must not report truncation.
    let id = window.start(
        "stty raw; trap 'dd if=/dev/zero bs=1024 count=1536 2>/dev/null; : > saved; exit' HUP; while :; do echo flood; done",
    );
    window.fill(id);
    window.tell(id, TerminalAction::Input(vec![b'x'; MOST_TERMINAL_INPUT]));
    window.tell(id, TerminalAction::Stop);
    while window.shells[&id].end.is_none() {
        window.receive();
    }
    assert_eq!(window.shells[&id].end, Some(ended(None)));
    assert!(window.folder.join("saved").exists());
    window.close();
}

/// A job that the shell leaves behind gets the same time to save its work, and what it prints then still arrives.
#[cfg(unix)]
fn job_after_the_shell() {
    let mut window = Window::open("job-after-shell");
    // The job prints one byte beyond the shutdown buffer. A responsive window must still get it all.
    let bytes = (1 << 20) + 1;
    // HUP can arrive before the worker sees the shell exit. Wait for CONT from end_sessions.
    let id = window.start(&format!(
        "(trap '' HUP; trap 'head -c {bytes} /dev/zero 2>/dev/null; : > saved; exit' CONT; : > ready; while :; do :; done) & while ! test -e ready; do :; done; exit 5",
    ));
    assert_eq!(window.finish(id), ended(5));
    assert!(window.folder.join("saved").exists());
    // macOS takes the terminal away from it when the shell ends.
    assert_eq!(window.shells[&id].output.len(), if cfg!(target_os = "macos") { 0 } else { bytes });
    window.close();
}

#[cfg(unix)]
fn never_registered() {
    let mut window = Window::open("never-registered");
    let (id, _) = window.begin();
    // Only Registered lets the shell start.
    window.tell(id, TerminalAction::Resize(SIZE));
    let start = Instant::now();
    // The ten seconds must not begin again each time, or they would never end.
    while !window.interface.is_answered(id) {
        assert!(start.elapsed() < PATIENCE);
        window.interrupt();
        thread::sleep(Duration::from_millis(100));
    }
    let reason = "the window did not register the terminal in ten seconds".to_string();
    assert_eq!(window.interface.answer(id), Err(Failure::Failed(reason.clone())));
    assert_eq!(window.finish(id), (None, reason));
    assert!(!window.has_run());
    window.close();
}

#[cfg(unix)]
fn one_floods() {
    let mut window = Window::open("one-floods");
    let flood = window.start("exec yes");
    let quiet = window.start("read -r line; echo \"<$line>\"; exit 3");
    window.tell(quiet, TerminalAction::Input(b"hello\n".to_vec()));
    while window.shells[&quiet].end.is_none() {
        window.receive();
        window.confirm(flood);
        window.confirm(quiet);
    }
    assert_eq!(window.shells[&quiet].output, b"<hello>\r\n");
    assert_eq!(window.shells[&quiet].end, Some(ended(3)));
    assert_eq!(window.shells[&flood].end, None);
    window.tell(flood, TerminalAction::Stop);
    assert_eq!(window.finish(flood), ended(None));
    window.close();
}

#[cfg(unix)]
fn cancelled_starts() {
    let mut window = Window::open("cancelled-starts");
    let folder = window.folder.clone();
    for loses_trust in [false, true] {
        let (id, _) = window.begin();
        if loses_trust {
            window.interface.open(&folder, false);
        } else {
            window.tell(id, TerminalAction::Stop);
        }
        window.tell(id, TerminalAction::Registered);
        let reason = "the terminal start was cancelled".to_string();
        assert_eq!(window.interface.answer(id), Err(Failure::Failed(reason.clone())));
        assert_eq!(window.finish(id), (None, reason));
    }
    assert_eq!(window.interface.ask(Request::StartTerminal { size: SIZE }), Err(Failure::Untrusted));
    assert!(!window.has_run());
    window.close();
}

#[cfg(unix)]
fn lost_trust_and_another_folder() {
    let mut window = Window::open("lost-trust");
    let folder = window.folder.clone();
    let other = empty_folder("another-folder").canonicalize().unwrap();
    for (next, trusted) in [(&folder, false), (&folder, true), (&other, true)] {
        let id = window.start("pwd; /bin/sleep 100 & wait");
        window.read_until(id, &format!("{}\r\n", folder.display()));
        window.interface.open(next, trusted);
        assert_eq!(window.finish(id), ended(None));
        if !trusted {
            window.interface.open(&folder, true);
        }
    }
    let id = window.start("pwd; exit 0");
    assert_eq!(window.finish(id), ended(0));
    assert_eq!(window.shells[&id].output, format!("{}\r\n", other.display()).as_bytes());
    window.close();
}

/// The project's Python comes first, then the user's own Zig, though that has a Python beside it. rustup finds the Rust of a project by
/// itself. If we chose one, that would also count in the next project the user goes to.
#[cfg(unix)]
fn environment() {
    let mut window = Window::open("environment");
    let place = window.folder.join(".venv");
    let (python, zig) = (place.join("bin/python"), window.home("zig/zig"));
    for program in [&python, &zig, &zig.with_file_name("python"), &window.home("bin/zig")] {
        install(program, "");
    }
    install(&window.home("bin/rustup"), "#!/bin/sh\necho mine\n");
    fs::create_dir(window.home(".config")).unwrap();
    fs::create_dir(window.home(".config/superedit")).unwrap();
    let tools = window.home(".config/superedit/tools.json");
    fs::write(&tools, serde_json::json!({ "zig": [zig] }).to_string()).unwrap();
    let rest = format!("{}:/usr/bin:/bin", window.home("bin").display());
    let show = |window: &mut Window| {
        let id = window.start(
            "echo \"<${RUSTUP_TOOLCHAIN-none}><$VIRTUAL_ENV><$SUPEREDIT_FIRST_PATH>\"; command -v python; command -v zig; \
             echo \"$PATH\"; exit 0",
        );
        assert_eq!(window.finish(id), ended(0));
        let shell = &window.shells[&id];
        (String::from_utf8(shell.output.clone()).unwrap().replace("\r\n", "\n"), shell.left_out.clone())
    };
    // It is broken without its settings, and the user needs a terminal to repair it.
    let (venv, bin, own) = (text_of(&place), text_of(&place.join("bin")), text_of(zig.parent().unwrap()));
    let (shown, left_out) = show(&mut window);
    assert_eq!(shown, format!("<none><><>\n{own}/python\n{own}/zig\n{own}:{rest}\n"));
    let broken = format!("The terminal does not use the project's Python. The Python environment {venv} is broken");
    assert!(left_out.unwrap().starts_with(&broken));
    fs::write(place.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    // This shell is none that we know. It gets the folders as before and nothing more.
    assert_eq!(show(&mut window), (format!("<none><{venv}><>\n{bin}/python\n{own}/zig\n{bin}:{own}:{rest}\n"), None));
    // The user's Zig can lie in the folder of the project's Python. That folder stands first once.
    install(&place.join("bin/zig"), "");
    fs::write(&tools, serde_json::json!({ "zig": [place.join("bin/zig")] }).to_string()).unwrap();
    assert_eq!(show(&mut window), (format!("<none><{venv}><>\n{bin}/python\n{bin}/zig\n{bin}:{rest}\n"), None));

    // What the user chose for the folder comes before both.
    let (other, own) = (text_of(&window.folder.join("other")), text_of(&window.home("chosen")));
    install(&window.folder.join("other/bin/python"), "");
    install(&window.home("chosen/zig"), "");
    fs::write(window.folder.join("other/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    for (language, choice) in [("Python", "other"), ("Zig", &format!("{own}/zig"))] {
        let choice = Request::ChooseEnvironment { language: language.into(), choice: Some(choice.into()) };
        assert_eq!(window.interface.ask(choice), Ok(Response::Done));
    }
    let bin = format!("{other}/bin");
    assert_eq!(show(&mut window), (format!("<none><{other}><>\n{bin}/python\n{own}/zig\n{bin}:{own}:{rest}\n"), None));
    install(&window.folder.join("other/bin/zig"), "");
    assert!(show(&mut window).1.unwrap().contains("hidden by the zig in the project's Python environment"));

    // A versioned executable works for ZLS, but the shell cannot find it under the name zig.
    let versioned = window.home("chosen/zig-0.16");
    install(&versioned, "");
    let choice = Request::ChooseEnvironment { language: "Zig".into(), choice: Some(text_of(&versioned)) };
    assert_eq!(window.interface.ask(choice), Ok(Response::Done));
    fs::remove_file(window.folder.join("other/pyvenv.cfg")).unwrap();
    let warning = show(&mut window).1.unwrap();
    assert!(warning.contains("project's Python") && warning.contains("selected Zig"));
    assert!(warning.contains(&format!("{} must be named zig", versioned.display())));
    assert_eq!(names_in(&window.folder.with_extension("run")), [""; 0]);
    window.close();
}

/// A real shell of this computer, if it is installed.
#[cfg(unix)]
fn installed(shell: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?).map(|folder| folder.join(shell)).find(|file| file.is_file())
}

/// What a test types: whether our function is left, where Python is found, an alias and three variables of the user, the folders, and how
/// many variables are left of ours and of cargo, which runs the tests and stands for all that the developer has.
#[cfg(unix)]
const LINE: &str = "type __superedit_path > /dev/null 2>&1 && echo left >> out; command -v python >> out; hi >> out; \
                    echo \"<$MINE><$ZDOTDIR><$VIRTUAL_ENV>\" >> out; printenv PATH >> out; \
                    env | grep -c -e ^SUPEREDIT -e ^CARGO >> out; exit 7";

/// The user's own settings put another Python first and name its environment, as an activation does. The terminal finds the project's
/// all the same, and the settings are read once, from the place where the shell always looked.
#[cfg(unix)]
fn own_settings() {
    let profile = if cfg!(target_os = "macos") { ".bash_profile" } else { ".bashrc" };
    let fish = ".config/fish/config.fish";
    for (shell, zdotdir, file, add, broken) in [
        ("bash", None, profile, "PATH=~/wrong:$PATH; export VIRTUAL_ENV=~/wrong", "fi"),
        ("zsh", None, ".zshrc", "PATH=~/wrong:$PATH; export VIRTUAL_ENV=~/wrong", "fi"),
        (
            "zsh",
            Some("dots"),
            "dots/.zshrc",
            "PATH=~/wrong:$PATH; export VIRTUAL_ENV=~/wrong; precmd_functions=(); setopt ksh_arrays no_unset",
            "fi",
        ),
        ("fish", None, fish, "set -gx PATH ~/wrong $PATH; set -gx VIRTUAL_ENV ~/wrong", "no-such-program"),
    ] {
        let Some(program) = installed(shell) else {
            assert_ne!(shell, "bash");
            continue;
        };
        let mut window = Window::with_shell(&format!("settings-{shell}-{}", zdotdir.is_some()), &program, zdotdir);
        let place = window.folder.join(".venv");
        let (python, wrong, settings) = (place.join("bin/python"), window.home("wrong/python"), window.home(file));
        // A project with a Zig alone. Our lines leave no failure behind, which many prompts would show.
        let (zig, tools) = (window.home("zig/zig"), window.home(".config/superedit/tools.json"));
        install(&zig, "");
        install(&tools, &serde_json::json!({ "zig": [zig] }).to_string());
        let status = if shell == "fish" { "$status" } else { "$?" };
        assert_eq!(window.type_line(&format!("echo {status} > out; command -v zig >> out; exit 7")), ended(7));
        assert_eq!(
            fs::read_to_string(window.folder.join("out")).unwrap(),
            format!("0\n{}\n", zig.display()),
            "{shell}"
        );
        fs::remove_file(tools).unwrap();

        install(&python, "");
        install(&wrong, "");
        fs::write(place.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        let usual = format!("{add}\nalias hi='echo hello'\nexport MINE=mine\necho read >> ~/count\n");
        // zsh reads this file of the user first. Our file stands in its place and has to read it.
        let first_file = if shell == "zsh" { "first\n" } else { "" };
        if shell == "zsh" {
            install(&settings.with_file_name(".zshenv"), "echo first >> ~/count\n");
        }
        let found = |window: &mut Window, text: Option<&str>| {
            let _ = fs::remove_file(window.folder.join("out"));
            let _ = fs::remove_file(&settings);
            if let Some(text) = text {
                install(&settings, text);
            }
            let end = window.type_line(LINE);
            (end, fs::read_to_string(window.folder.join("out")).unwrap_or_default())
        };
        let users = zdotdir.map_or(String::new(), |folder| window.home(folder).display().to_string());
        let folders = format!("{}:{}:", python.parent().unwrap().display(), wrong.parent().unwrap().display());
        let (others, others_python) = (text_of(wrong.parent().unwrap()), wrong.display());
        let start = format!("{}\nhello\n<mine><{users}><{}>\n{folders}", python.display(), place.display());
        // The second file fails in its last line, with all the rest read.
        for text in [usual.clone(), format!("{usual}{broken}\n")] {
            let (end, out) = found(&mut window, Some(&text));
            assert_eq!(end, ended(7), "{shell}");
            assert!(out.starts_with(&start) && out.ends_with("\n0\n"), "{shell}: {out}");
            // Once for the program and once among the folders.
            assert_eq!(out.matches(&text_of(python.parent().unwrap())).count(), 2, "{shell}: {out}");
        }
        let count = fs::read_to_string(window.home("count")).unwrap();
        assert_eq!(count, format!("{first_file}read\n{first_file}read\n"), "{shell}");
        // Settings that end the shell end it here too. Some versions of fish go on after that line.
        if shell != "fish" {
            assert_eq!(found(&mut window, Some("exit 3\n")), (ended(3), String::new()), "{shell}");
            // If the settings forbid to change one of them, both still name the same Python, and nothing of ours stays behind.
            for name in ["PATH", "VIRTUAL_ENV"] {
                let (end, out) = found(&mut window, Some(&format!("{usual}readonly {name}\n")));
                assert_eq!(end, ended(7), "{shell}");
                let start = format!("{others_python}\nhello\n<mine><{users}><{others}>\n");
                assert!(out.starts_with(&start) && out.ends_with("\n0\n"), "{shell}, {name}: {out}");
            }
            install(&settings, "readonly VIRTUAL_ENV\nset -eu\n"); // Any failure ends the shell now.
            assert_eq!(window.type_line("exit 7"), ended(7), "{shell}");
        }
        assert!(found(&mut window, None).1.starts_with(&format!("{}\n", python.display())), "{shell}");

        // An environment of conda has another variable, and a `VIRTUAL_ENV` of the settings would count more than that.
        fs::rename(place.join("pyvenv.cfg"), place.join("not-now")).unwrap();
        fs::create_dir(place.join("conda-meta")).unwrap();
        // fish can also keep a variable for all its later shells, beside that of this one.
        let kept = if shell == "fish" { "set -Ux VIRTUAL_ENV ~/wrong" } else { "" };
        install(&settings, &format!("{add}\n{}\n{kept}\n", add.replace("VIRTUAL_ENV", "CONDA_PREFIX")));
        let end =
            window.type_line("command -v python > out; env | grep -e ^VIRTUAL_ENV=. -e ^CONDA_PREFIX= >> out; exit 7");
        assert_eq!(end, ended(7), "{shell}");
        let out = fs::read_to_string(window.folder.join("out")).unwrap();
        assert_eq!(out, format!("{}\nCONDA_PREFIX={}\n", python.display(), place.display()), "{shell}");
        fs::remove_dir(place.join("conda-meta")).unwrap();
        fs::rename(place.join("not-now"), place.join("pyvenv.cfg")).unwrap();

        if shell == "bash" {
            // Our folder must be one that nobody else can change. With anything else in its place, the shell starts as it always did.
            let run = window.folder.with_extension("run").join(format!("superedit-{}", getuid().as_raw()));
            assert_eq!(names_in(&run), [&profile[1..]]);
            fs::remove_dir_all(&run).unwrap();
            for mode in [0o600, 0o770] {
                if mode == 0o600 {
                    fs::write(&run, "").unwrap();
                } else {
                    fs::remove_file(&run).unwrap();
                    fs::create_dir(&run).unwrap();
                }
                fs::set_permissions(&run, Permissions::from_mode(mode)).unwrap();
                let (end, out) = found(&mut window, Some(&usual));
                assert_eq!(end, ended(7));
                assert!(out.starts_with(&format!("{others_python}\nhello\n<mine><><{others}>\n")), "{mode:o}: {out}");
            }
            // A link is not our folder, even one to a folder that is ours alone: another user could have made the link.
            let own = window.home("own");
            fs::remove_dir(&run).unwrap();
            fs::create_dir(&own).unwrap();
            fs::set_permissions(&own, Permissions::from_mode(0o700)).unwrap();
            symlink(&own, &run).unwrap();
            assert!(found(&mut window, Some(&usual)).1.starts_with(&format!("{others_python}\n")));
            assert_eq!(names_in(&own), [""; 0]);
        }
        window.close();
    }
}

/// On a Mac every shell in a terminal is a login shell. bash and zsh play one here, in a process that keeps our files in a folder of its own.
#[cfg(unix)]
fn login_shells() {
    let root = empty_folder("login").canonicalize().unwrap();
    let home = empty_folder("login.home").canonicalize().unwrap();
    for program in [root.join("first/python"), home.join("wrong/python")] {
        install(&program, "");
    }
    fs::write(root.join("comments"), "# ZDOTDIR is not set here\n \t# ZDOTDIR=~/unused\nexport MINE=mine\n").unwrap();
    fs::write(root.join("names-it"), "# ZDOTDIR\n: '#' ${ZDOTDIR:=~/dots}\n").unwrap();
    // bash reads the first of its three files that is there, and not what a shell without a login reads.
    for (file, text) in [
        (".bash_profile", "PATH=~/wrong:$PATH; MINE=profile\n"),
        (".bash_login", "exit 8\n"),
        (".bashrc", "exit 9\n"),
        (".zprofile", "MINE=profile\n"),
        (".zlogin", "PATH=~/wrong:$PATH\n"),
    ] {
        fs::write(home.join(file), text).unwrap();
    }
    for (shell, has_only_last) in [("bash", false), ("zsh", false), ("bash", true)] {
        if has_only_last {
            fs::remove_file(home.join(".bash_login")).unwrap();
            fs::rename(home.join(".bash_profile"), home.join(".profile")).unwrap();
        }
        let Some(program) = installed(shell) else { continue };
        let mut child = this_program("--login", &home, "login");
        assert!(child.arg(program).arg(&root).status().unwrap().success(), "{shell}");
        let [real, ours] = ["real", "ours"].map(|out| fs::read_to_string(root.join(out)).unwrap());
        let (reals_python, real) = real.split_once('\n').unwrap();
        assert_eq!(reals_python, text_of(&home.join("wrong/python")), "{shell}");
        // The shell without our part saw the same variables and folders. So ours has read all that a login reads, the system's files too.
        assert_eq!(ours, format!("{}\n{real}", root.join("first/python").display()), "{shell}");
        assert!(real.starts_with("profile\n") && !real.contains("\nCARGO"), "{shell}: {real}");
    }
}

/// The part of `login_shells` that runs in the other process.
#[cfg(unix)]
pub fn login(program: &str, root: &Path) {
    let first = text_of(&root.join("first"));
    let comments = text_of(&root.join("comments"));
    // The shell as it is, and then with our part. Both show Python, a variable of the user, and all variables and folders in one order.
    // A variable that names the terminal is left out, because each shell has a terminal of its own.
    for out in ["real", "ours"] {
        let mut shell = ToolCommand { program: program.into(), args: vec!["-l".into()] };
        let mut changes = HashMap::from([("PATH".into(), Some(format!("{first}:/usr/bin:/bin")))]);
        if out == "ours" {
            terminal::keep_first(&mut shell, &mut changes, first.clone(), &[&comments]).unwrap();
        }
        let size = WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };
        let mut terminal =
            terminal::start(root, root, Launch::Shell(shell), changes, size, |_| Ok(()), &|| false).unwrap();
        let line = format!(
            "command -v python > {out}; echo $MINE >> {out}; \
             {{ env; echo \"$PATH\" | tr : '\\n'; }} | grep -v -e ^_= -e ^PATH= -e =/dev/ | sort -u >> {out}; exit 7\n"
        );
        let mut input = line.as_bytes();
        loop {
            let activity = terminal.wait(None, &mut [0; MOST_IN_PIECE], input, None).unwrap();
            input = &input[activity.written..];
            if let Some(exit) = activity.exit {
                assert_eq!(exit.exit_status(), Some(7));
                break;
            }
        }
    }
    // The system's file for zsh can choose the folder of the user's settings. Ours must not stand there then, so nothing changes.
    let (mut shell, mut changes) = (ToolCommand { program: "/bin/zsh".into(), args: Vec::new() }, HashMap::new());
    let files = ["/no/such/file", &comments, &text_of(&root.join("names-it"))];
    terminal::keep_first(&mut shell, &mut changes, first.clone(), &files).unwrap();
    assert!(shell.args.is_empty() && changes.is_empty());
    // Check the other case even on machines without zsh.
    terminal::keep_first(&mut shell, &mut changes, first.clone(), &[&comments]).unwrap();
    assert_eq!(changes["SUPEREDIT_FIRST_PATH"], Some(first));
    assert!(changes["ZDOTDIR"].is_some());
}

/// Without tools of its own, a project changes nothing in how the shell starts.
#[cfg(unix)]
fn no_environment() {
    let mut window = Window::with_shell("no-environment", &installed("bash").unwrap(), None);
    let zig = window.home("bin/zig");
    install(&zig, "");
    assert_eq!(window.type_line("ps -o args= -p $$ > out; exit 7"), ended(7));
    assert!(!fs::read_to_string(window.folder.join("out")).unwrap().contains("rcfile"));
    assert_eq!(names_in(&window.folder.with_extension("run")), [""; 0]);

    // Now the user chooses the very Zig that is first on the backend's PATH. The shell's settings put another one first.
    let profile = if cfg!(target_os = "macos") { ".bash_profile" } else { ".bashrc" };
    install(&window.home(profile), "PATH=~/wrong:$PATH\n");
    install(&window.home("wrong/zig"), "");
    let choice = Request::ChooseEnvironment { language: "Zig".into(), choice: Some(text_of(&zig)) };
    assert_eq!(window.interface.ask(choice), Ok(Response::Done));
    assert_eq!(window.type_line("command -v zig > out; exit 7"), ended(7));
    assert_eq!(fs::read_to_string(window.folder.join("out")).unwrap(), format!("{}\n", zig.display()));
    window.close();
}

/// Another program renames the trusted folder and puts a link to a strange one there. Nothing runs in that.
#[cfg(unix)]
fn link_in_place_of_the_folder() {
    let mut window = Window::open("replaced-by-link");
    let strange = empty_folder("strange").canonicalize().unwrap();
    let moved = window.folder.with_extension("moved");
    let _ = fs::remove_dir_all(&moved);
    fs::rename(&window.folder, &moved).unwrap();
    symlink(&strange, &window.folder).unwrap();
    let answer = window.interface.ask(Request::StartTerminal { size: SIZE });
    fs::remove_file(&window.folder).unwrap();
    assert_eq!(answer, Err(Failure::Failed("the open folder was moved or replaced. Open it again".into())));
    assert!(!strange.join("ran").exists() && !moved.join("ran").exists());
    window.close();
}

/// Input that comes before the shell takes any is left out, or it would pile up while a start is slow.
/// macOS also takes a stopped program for one that has ended, unless it is asked again.
#[cfg(unix)]
fn too_early() {
    let mut window = Window::open("too-early");
    let (id, leader) = window.begin();
    let signal = |name, to: &str| assert!(Command::new("kill").args(["-s", name, to]).status().unwrap().success());
    window.interrupt();
    signal("STOP", &leader.to_string());
    window.tell(id, TerminalAction::Registered);
    window.tell(id, TerminalAction::Input(b"exit 9\n".to_vec()));
    // The answer shows that the input was dealt with.
    let path = text_of(&window.folder);
    assert!(window.interface.ask(Request::ReadDir { path }).is_ok());
    signal("CONT", &leader.to_string());
    window.read_until(id, "R");
    window.tell(id, TerminalAction::Input(b"exit 3\n".to_vec()));
    assert_eq!(window.finish(id), ended(3));
    window.close();
}

/// What the shell has not read when it ends was not meant for the jobs it leaves behind. One of them reads all it can get.
#[cfg(unix)]
fn too_late() {
    let mut window = Window::open("too-late");
    // HUP can arrive while the worker still takes input. As in job_after_the_shell, wait for CONT from end_sessions.
    let bytes = 100_000;
    let id = window.start(&format!(
        "stty raw; exec 3<&0; (trap '' HUP; trap 'exec head -c {bytes} <&3 > received' CONT; : > ready; while :; do :; done) & while ! test -e ready; do :; done; printf R; while ! test -e go; do :; done; exit 5",
    ));
    window.read_until(id, "R");
    window.tell(id, TerminalAction::Input(vec![b'x'; MOST_TERMINAL_INPUT]));
    // The answer shows that the worker has the input. The system takes only a small part of it.
    assert!(window.interface.ask(Request::Running { terminals: vec![id] }).is_ok());
    fs::write(window.folder.join("go"), "").unwrap();
    assert_eq!(window.finish(id), ended(5));
    let received = fs::metadata(window.folder.join("received")).unwrap().len();
    assert!(received < bytes, "the background job read {received} bytes");
    window.close();
}

#[cfg(unix)]
fn all_bytes() {
    let mut window = Window::open("all-bytes");
    let id = window.start("stty raw; printf R; head -c 256; exit 0");
    window.read_until(id, "R");
    let bytes: Vec<u8> = (0..=255).collect();
    window.tell(id, TerminalAction::Input(bytes.clone()));
    assert_eq!(window.finish(id), ended(0));
    assert_eq!(window.shells[&id].output, [b"R", &bytes[..]].concat());
    window.close();
}

#[cfg(unix)]
fn killed_shell() {
    let mut window = Window::open("killed-shell");
    let id = window.start("kill -s KILL $$");
    assert_eq!(window.finish(id), (None, "Ended by signal 9".into()));
    window.close();
}

fn bad_data() {
    let mut window = Window::open("bad-data");
    let none = TerminalSize { columns: 0, ..SIZE };
    let failed = window.interface.request(Request::StartTerminal { size: none });
    window.shells.insert(failed, Shell::default());
    let reason = "the terminal size is out of range";
    assert_eq!(window.interface.answer(failed), Err(Failure::Failed(reason.into())));
    assert_eq!(window.finish(failed), (None, reason.into()));

    #[cfg(unix)]
    let wait = "read -r line";
    #[cfg(windows)]
    let wait = "$null = [Console]::ReadLine()";
    let healthy = window.start(&format!("{wait}; exit 5"));
    let position = "the window confirmed output that it did not get";
    for (action, reason) in
        [(TerminalAction::Resize(none), reason), (TerminalAction::Parsed { through: 1 << 40 }, position)]
    {
        let id = window.start(wait);
        window.tell(id, action);
        while window.shells[&id].end.is_none() {
            window.receive();
        }
        assert_eq!(window.shells[&id].end, Some((None, reason.into())));
    }
    // Nobody has these numbers.
    window.tell(failed, TerminalAction::Input(b"x".to_vec()));
    window.tell(999, TerminalAction::Stop);
    window.tell(healthy, TerminalAction::Input(vec![if cfg!(windows) { b'\r' } else { b'\n' }]));
    assert_eq!(window.finish(healthy), ended(5));
    window.close();
}

#[cfg(unix)]
fn the_end_of_the_backend() {
    let mut window = Window::open("backend-ends");
    let (id, leader) = window.begin();
    window.tell(id, TerminalAction::Registered);
    window.read_until(id, "R");
    window.tell(id, TerminalAction::Input(b"trap '' HUP; while :; do echo flood; done\n".to_vec()));
    window.fill(id);
    window.close();
    assert!(is_gone(&leader.to_string()));
}

/// A program in a session of its own is not ours to end. It keeps the terminal open, silently or not.
#[cfg(target_os = "linux")]
fn held_open() {
    let mut window = Window::open("held-open");
    for program in ["cat", "yes"] {
        let id = window.start(&format!(
            "exec 3<&0; setsid sh -c ': > {program}; exec {program}' <&3 & while ! test -e {program}; do :; done; echo LAST; exit 4"
        ));
        let (code, reason) = window.finish(id);
        assert_eq!((code, reason.contains("1 MiB")), (Some(4), program == "yes"), "{reason}");
        assert!(program == "cat" || window.shells[&id].received >= 1 << 20);
        assert!(String::from_utf8_lossy(&window.shells[&id].output).contains("LAST"));
    }
    window.close();
}
