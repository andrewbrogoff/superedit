//! Terminals of a real backend in a process of its own, seen from the other end of the pipe.

use crate::support::{Interface, empty_folder, saved, text_of};
use backend::terminal::{Flow, MOST_IN_PIECE, Terminals};
use proptest::prelude::*;
use protocol::{Event, Failure, MOST_TERMINAL_INPUT, Request, Response, TerminalAction, TerminalSize, ToBackend};
use std::collections::HashMap;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use std::{env, thread};

const SIZE: TerminalSize = TerminalSize { columns: 80, rows: 24, cell_width: 8, cell_height: 16 };

/// Plays the user's shell. It leaves a file behind, then does what its first line says.
const SHELL: &str = "#!/bin/sh\n: > ran\nstty -echo\nprintf R\nread -r line\neval \"$line\"\n";

pub fn run() {
    let tests: [(&str, fn()); 12] = [
        ("flow", flow),
        ("cancelled_after_registration", cancelled_after_registration),
        ("slow_window", slow_window),
        ("late_window", late_window),
        ("full_in_both_directions", full_in_both_directions),
        ("stop_while_full", stop_while_full),
        ("one_floods", one_floods),
        ("cancelled_starts", cancelled_starts),
        ("lost_trust_and_another_folder", lost_trust_and_another_folder),
        ("python_environment", python_environment),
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
}

struct Window {
    folder: PathBuf,
    backend: Child,
    interface: Interface,
    shells: HashMap<u64, Shell>,
}

impl Window {
    fn open(name: &str) -> Self {
        let folder = empty_folder(name).canonicalize().unwrap();
        let shell = folder.with_extension("shell");
        fs::write(&shell, SHELL).unwrap();
        fs::set_permissions(&shell, Permissions::from_mode(0o700)).unwrap();
        let mut backend = Command::new(env::current_exe().unwrap())
            .arg("--backend")
            .env("SHELL", shell)
            .env_remove("VIRTUAL_ENV")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut interface = Interface::new(backend.stdin.take().unwrap(), backend.stdout.take().unwrap());
        interface.open(&folder, true);
        Self { folder, backend, interface, shells: HashMap::new() }
    }

    fn tell(&mut self, id: u64, action: TerminalAction) {
        self.interface.send(&ToBackend::Terminal { id, action });
    }

    /// Asks for a terminal, and waits until its starter does. Returns its number and that of the session.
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
    fn start(&mut self, program: &str) -> u64 {
        let id = self.begin().0;
        self.tell(id, TerminalAction::Registered);
        let shell = text_of(&self.folder.with_extension("shell"));
        assert_eq!(self.interface.answer(id), Ok(Response::TerminalStarted { shell }));
        self.read_until(id, "R");
        self.shells.get_mut(&id).unwrap().output.clear();
        self.tell(id, TerminalAction::Input(format!("{program}\n").into()));
        id
    }

    fn receive(&mut self) {
        let event = self.interface.next_news();
        self.note(event);
    }

    fn note(&mut self, event: Event) {
        match event {
            Event::TerminalOutput { id, bytes } => {
                let shell = self.shells.get_mut(&id).unwrap();
                assert!(shell.end.is_none(), "output after the end");
                shell.pieces += 1;
                shell.bytes += bytes.len();
                shell.received += bytes.len();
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

    /// Whether the shell of the last start got to its first line.
    fn has_run(&self) -> bool {
        self.folder.join("ran").exists()
    }

    fn close(mut self) {
        self.interface.close();
        assert!(self.backend.wait().unwrap().success());
    }
}

fn is_gone(process: u32) -> bool {
    let status = Command::new("/bin/ps").args(["-p", &process.to_string(), "-o", "state="]).output().unwrap();
    let state = String::from_utf8(status.stdout).unwrap();
    state.is_empty() || state.trim().starts_with('Z')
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

/// The trust can go right after the window has registered the terminal, before the worker looks. That counts at once, also while
/// other threads start programs, which have copies of all our open files for a moment.
fn cancelled_after_registration() {
    thread::scope(|scope| {
        let starting = scope.spawn(|| {
            for _ in 0..100 {
                Command::new("/bin/sh").args(["-c", ""]).status().unwrap();
            }
        });
        while !starting.is_finished() {
            let mut terminals = Terminals::default();
            let mut control = terminals.add(1, mpsc::sync_channel(1).0).unwrap();
            terminals.tell(1, TerminalAction::Registered);
            drop(terminals);
            assert!(control.register(1).is_err());
        }
    });
}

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
fn late_window() {
    let mut window = Window::open("late-window");
    let (id, leader) = window.begin();
    window.tell(id, TerminalAction::Registered);
    window.read_until(id, "R");
    let program =
        "i=0; while test $i -lt 16; do read -r line; printf x; i=$((i+1)); done; read -r line; printf LAST; exit 7";
    window.tell(id, TerminalAction::Input(format!("{program}\n").into()));
    for pieces in 1..=16 {
        window.tell(id, TerminalAction::Input(b"\n".to_vec()));
        while window.shells[&id].pieces < pieces {
            window.receive();
        }
    }
    window.tell(id, TerminalAction::Input(b"\n".to_vec()));
    // macOS keeps a program until its last output is read.
    while cfg!(target_os = "linux") && !is_gone(leader) {
        thread::yield_now();
    }
    // If the backend is right, it waits however long this is.
    thread::sleep(Duration::from_millis(600));
    while window.interface.has_news() {
        window.receive();
    }
    assert!(window.shells[&id].pieces == 16 && window.shells[&id].end.is_none());
    window.confirm(id);
    assert_eq!(window.finish(id), ended(7));
    assert!(window.shells[&id].output.ends_with(b"xLAST"));
    window.close();
}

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
fn stop_while_full() {
    let mut window = Window::open("stop-while-full");
    let id = window.start(
        "stty raw; trap 'dd if=/dev/zero bs=1024 count=128 2>/dev/null; : > saved; exit' HUP; while :; do echo flood; done",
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

fn python_environment() {
    let mut window = Window::open("python-in-terminal");
    let place = window.folder.join(".venv");
    fs::create_dir_all(place.join("bin")).unwrap();
    let python = place.join("bin/python");
    let show = "echo \"<$VIRTUAL_ENV>\"; command -v python; exit 0";
    // It is broken without its settings, and the user needs a terminal to repair it.
    fs::write(&python, "").unwrap();
    fs::set_permissions(&python, Permissions::from_mode(0o700)).unwrap();
    let id = window.start(show);
    window.finish(id);
    assert!(window.shells[&id].output.starts_with(b"<>\r\n"));

    fs::write(place.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    let id = window.start(show);
    window.finish(id);
    let expected = format!("<{}>\r\n{}\r\n", place.display(), python.display());
    assert_eq!(String::from_utf8_lossy(&window.shells[&id].output), expected);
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

    let healthy = window.start("read -r line; exit 5");
    let position = "the window confirmed output that it did not get";
    for (action, reason) in
        [(TerminalAction::Resize(none), reason), (TerminalAction::Parsed { through: 1 << 40 }, position)]
    {
        let id = window.start("read -r line");
        window.tell(id, action);
        while window.shells[&id].end.is_none() {
            window.receive();
        }
        assert_eq!(window.shells[&id].end, Some((None, reason.into())));
    }
    // Nobody has these numbers.
    window.tell(failed, TerminalAction::Input(b"x".to_vec()));
    window.tell(999, TerminalAction::Stop);
    window.tell(healthy, TerminalAction::Input(b"\n".to_vec()));
    assert_eq!(window.finish(healthy), ended(5));
    window.close();
}

fn the_end_of_the_backend() {
    let mut window = Window::open("backend-ends");
    let (id, leader) = window.begin();
    window.tell(id, TerminalAction::Registered);
    window.read_until(id, "R");
    window.tell(id, TerminalAction::Input(b"trap '' HUP; while :; do echo flood; done\n".to_vec()));
    window.fill(id);
    window.close();
    assert!(is_gone(leader));
}

/// A program in a session of its own is not ours to end. It keeps the terminal open, silently or not.
#[cfg(target_os = "linux")]
fn held_open() {
    let mut window = Window::open("held-open");
    for program in ["cat", "yes"] {
        let id = window.start(&format!(
            "exec 3<&0; setsid sh -c ': > {program}; exec {program}' <&3 & while ! test -e {program}; do :; done; echo LAST; exit 4"
        ));
        assert_eq!(window.finish(id), ended(4));
        assert!(String::from_utf8_lossy(&window.shells[&id].output).contains("LAST"));
    }
    window.close();
}
