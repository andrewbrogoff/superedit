//! Real shells on a controlling terminal. Hold back reads and registration at known points in the child.

use crate::support::{PATIENCE, empty_folder, text_of};
use alacritty_terminal::tty;
use backend::terminal::{Activity, Launch, Terminal, WindowSize, start};
use protocol::ToolCommand;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::process::{Pid, WaitId, WaitIdOptions, getsid, waitid};
use std::collections::HashMap;
use std::io::{self, Error, Write};
use std::os::unix::fs::{MetadataExt, symlink};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

const SIZE: WindowSize = WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };

pub fn run() {
    // A broken poll must fail the test even when the worker never wakes up.
    let (done, end) = mpsc::channel();
    thread::spawn(move || {
        let root = empty_folder("terminal").canonicalize().unwrap();
        let before = open_files();
        wrong_identity(&root);
        only_our_leaders(&root);
        job_without_a_leader(&root);
        stubborn_program(&root);
        replaced_shell(&root);
        startup_exec(&root);
        #[cfg(target_os = "linux")]
        updated_shell(&root);
        direct_program(&root);
        many_jobs(&root);
        #[cfg(target_os = "linux")]
        renamed_thread(&root);
        shell_choice();
        cancelled_or_replaced(&root);
        command_and_environment(&root);
        wrong_folder(&root);
        after_an_update(&root);
        slow_reader(&root);
        full_in_both_directions(&root);
        sleeps_when_the_program_has_gone(&root);
        dropping_does_not_wait(&root);
        unread_output(&root);
        suspended_job(&root);
        for _ in 0..50 {
            let mut session = Session::open(&root, "printf done");
            session.finish(&[], 0);
            assert_eq!(session.output, b"done");
        }
        let limit = Instant::now() + PATIENCE;
        while open_files() != before {
            assert!(Instant::now() < limit, "started with {before} open files, now {}", open_files());
            thread::yield_now();
        }
        #[cfg(target_os = "linux")]
        no_list_at_the_first_key(&root);
        #[cfg(target_os = "linux")]
        no_descriptors(&root);
        interrupted_wait(&root);
        done.send(()).unwrap();
    });
    end.recv_timeout(PATIENCE).expect("terminal tests did not finish");
}

fn sleep(_: &mut Terminal, time: Duration) {
    thread::sleep(time);
}

fn open_files() -> usize {
    fs::read_dir("/dev/fd").unwrap().count()
}

fn shell_choice() {
    let mut program = Command::new(env::current_exe().unwrap());
    program.arg("--shell");
    let chosen = |command: &mut Command| {
        let result = command.output().unwrap();
        assert!(result.status.success());
        String::from_utf8(result.stdout).unwrap()
    };
    let args = if cfg!(target_os = "macos") { vec!["-l".into()] } else { vec![] };
    for (value, expected) in [(None, "/bin/sh"), (Some("/a shell"), "/a shell")] {
        let command = ToolCommand { program: expected.into(), args: args.clone() };
        let output = chosen(match value {
            None => program.env_remove("SHELL"),
            Some(value) => program.env("SHELL", value),
        });
        assert_eq!(output.trim(), format!("Ok({command:?})"));
    }
    assert!(chosen(program.env("SHELL", "sh")).contains("full path"));
}

fn script(text: &str) -> ToolCommand {
    ToolCommand { program: "/bin/sh".into(), args: vec!["-c".into(), text.into()] }
}

fn cancelled_or_replaced(parent: &Path) {
    let root = &parent.join("project");
    fs::create_dir(root).unwrap();
    let folder = root.join("work");
    let marker = parent.join("ran");
    let mut command = script("touch \"$0\"");
    command.args.push(text_of(&marker));
    let attempt = |register: &mut dyn FnMut(u32) -> io::Result<()>| {
        start(root, &folder, Launch::Shell(command.clone()), HashMap::new(), SIZE, register, &|| false)
    };
    symlink(root.parent().unwrap(), &folder).unwrap();
    assert!(attempt(&mut |_| panic!("outside the project")).is_err());
    fs::remove_file(&folder).unwrap();

    for action in ["cancel", "remove", "replace", "redirect", "replace project"] {
        fs::create_dir(&folder).unwrap();
        let mut leader = None;
        let result = attempt(&mut |id| {
            let pid = Pid::from_raw(id as i32).unwrap();
            assert_eq!(getsid(Some(pid)).unwrap(), pid);
            leader = Some(pid);
            match action {
                "cancel" => return Err(Error::other("cancelled")),
                "remove" => fs::remove_dir(&folder)?,
                "replace" => {
                    fs::rename(&folder, root.join("old"))?;
                    fs::create_dir(&folder)?;
                }
                "replace project" => {
                    let old = parent.join("previous");
                    fs::rename(root, &old)?;
                    fs::create_dir(root)?;
                    fs::rename(old.join("work"), &folder)?;
                }
                _ => {
                    fs::rename(&folder, root.join("elsewhere"))?;
                    symlink(root.join("elsewhere"), &folder)?;
                }
            }
            Ok(())
        });
        assert!(result.is_err(), "{action}");
        let pid = leader.unwrap();
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        while waitid(WaitId::Pid(pid), options).is_ok() {
            thread::yield_now();
        }
        assert!(!marker.exists(), "{action}");
        if folder.is_symlink() {
            fs::remove_file(&folder).unwrap();
        } else if folder.exists() {
            fs::remove_dir(&folder).unwrap();
        }
    }
}

struct Session {
    terminal: Terminal,
    control: UnixStream,
    sender: UnixStream,
    output: Vec<u8>,
    code: Option<i32>,
    end: bool,
}

impl Session {
    fn open(root: &Path, text: &str) -> Self {
        Self::new(start(root, root, Launch::Shell(script(text)), HashMap::new(), SIZE, |_| Ok(()), &|| false).unwrap())
    }

    fn new(terminal: Terminal) -> Self {
        let (control, sender) = UnixStream::pair().unwrap();
        Self { terminal, control, sender, output: vec![], code: None, end: false }
    }

    fn advance(&mut self, capacity: usize, input: &mut &[u8]) -> Activity {
        let mut bytes = [0; 8192];
        if !input.is_empty() {
            self.terminal.before_a_key();
        }
        let activity = self.terminal.wait(Some(&self.control), &mut bytes[..capacity], input, None).unwrap();
        *input = &input[activity.written..];
        if let Some(count) = activity.read {
            assert!(!self.end);
            self.end = count == 0;
            self.output.extend_from_slice(&bytes[..count]);
        }
        if let Some(exit) = &activity.exit {
            assert!(self.code.is_none());
            self.code = Some(exit.exit_status().expect("the program died from a signal"));
        }
        activity
    }

    fn finish(&mut self, mut input: &[u8], code: i32) {
        while !self.end || self.code.is_none() {
            assert_eq!(self.terminal.is_drained(), self.end);
            assert!(!self.advance(8192, &mut input).control);
        }
        assert!(input.is_empty() && self.terminal.is_drained());
        assert_eq!(self.code, Some(code));
    }
}

fn command_and_environment(root: &Path) {
    let folder = root.join("a folder");
    fs::create_dir(&folder).unwrap();
    let mut command = script(
        r#"
        test -t 0 && test -t 1 && test -t 2 || exit 81
        printf '%s\n' "$$" "$PWD" "$TERM" "$COLORTERM" "$NAME" "${HOME-unset}" "$0" "$#" "$1" "$2" >/dev/tty
        printf '%s\n' "${WINDOWID-missing}" "${ALACRITTY_WINDOW_ID-missing}" "${SUPEREDIT_TERMINAL_ENV-missing}"
        stty size
        read line
        printf '<%s>' "$line"
    "#,
    );
    command.args.extend(["name", "$(touch bad) ' ☀", ""].map(String::from));
    let changes = HashMap::from([("NAME".into(), Some("a value".into())), ("HOME".into(), None)]);
    let mut session =
        Session::new(start(root, &folder, Launch::Shell(command), changes, SIZE, |_| Ok(()), &|| false).unwrap());
    let leader = session.terminal.leader();
    while !session.output.ends_with(b"24 80\r\n") {
        assert!(!session.end);
        session.advance(8192, &mut &[][..]);
    }
    session.finish("ü界\n".as_bytes(), 0);
    let value = |key| env::var(key).unwrap_or_else(|_| "missing".into());
    let text = String::from_utf8(session.output).unwrap().replace("\r\n", "\n");
    let expected = format!(
        "{leader}\n{}\nxterm-256color\ntruecolor\na value\nunset\nname\n2\n$(touch bad) ' ☀\n\n{}\n{}\nmissing\n24 80\nü界\n<ü界>",
        folder.canonicalize().unwrap().display(),
        value("WINDOWID"),
        value("ALACRITTY_WINDOW_ID")
    );
    assert_eq!(text, expected);

    let mut command = script("");
    command.program = "sh".into();
    assert!(start(root, root, Launch::Shell(command.clone()), HashMap::new(), SIZE, |_| Ok(()), &|| false).is_err());
    command.program = text_of(&root.join("missing"));
    let mut session = Session::new(
        start(root, root, Launch::Shell(command.clone()), HashMap::new(), SIZE, |_| Ok(()), &|| false).unwrap(),
    );
    session.finish(&[], 1);
    assert!(String::from_utf8(session.output).unwrap().contains(&format!("Cannot start {}:", command.program)));
}

/// The folder can be replaced by another one of the same name just before the starter enters it.
fn wrong_folder(root: &Path) {
    let metadata = fs::metadata(root).unwrap();
    let right = format!("{}:{}", metadata.dev(), metadata.ino());
    for (number, starts) in [(right, true), ("0:0".into(), false)] {
        let args = ["--terminal-child".into(), text_of(&root.canonicalize().unwrap()), number, "/bin/sh".into()];
        let options = tty::Options {
            shell: Some(tty::Shell::new(text_of(&env::current_exe().unwrap()), args.into())),
            env: HashMap::from([("SUPEREDIT_TERMINAL_ENV".into(), "{}".into())]),
            ..Default::default()
        };
        let device = tty::new(&options, SIZE, 0).unwrap();
        poll(&mut [PollFd::new(device.file(), PollFlags::IN)], None).unwrap();
        assert_eq!(matches!(rustix::io::read(device.file(), &mut [0]), Ok(1)), starts);
    }
}

/// An update can replace the file of a running program. On a Mac, there is no other way to the old one.
fn after_an_update(root: &Path) {
    if cfg!(target_os = "linux") {
        let program = root.join("old");
        fs::hard_link(env::current_exe().unwrap(), &program).unwrap();
        // The system complains about the library on the terminal before the starter can say a word.
        let output =
            Command::new(&program).arg("--deleted").arg(root).env("LD_PRELOAD", "/missing.so").output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}

#[cfg(target_os = "linux")]
fn updated_shell(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join("long-shell-name-for-update");
    fs::copy("/bin/sh", &path).unwrap();
    let job = root.join("job");
    fs::write(&job, "#!/bin/sh\nprintf J; read line").unwrap();
    fs::set_permissions(&job, fs::Permissions::from_mode(0o700)).unwrap();
    let mut shell = script("stty -echo; printf R; read line; printf B; read line; exec ./job");
    shell.program = text_of(&path);
    let launch = Launch::Shell(shell.clone());
    let mut session = Session::new(start(root, root, launch, HashMap::new(), SIZE, |_| Ok(()), &|| false).unwrap());
    let mut program =
        Session::new(start(root, root, Launch::Program(shell), HashMap::new(), SIZE, |_| Ok(()), &|| false).unwrap());
    for running in [&mut session, &mut program] {
        running.advance(1, &mut &[][..]);
        let mut key = &b"\n"[..];
        while !running.output.ends_with(b"B") {
            running.advance(1, &mut key);
        }
    }
    fs::remove_file(path).unwrap();
    assert!(session.terminal.programs().unwrap().is_empty());
    assert_eq!(program.terminal.programs().unwrap(), ["long-shell-name-for-update"]);
    let mut key = &b"\n"[..];
    while !session.output.ends_with(b"J") {
        session.advance(1, &mut key);
    }
    assert_eq!(session.terminal.programs().unwrap(), ["job"]);
}

pub fn deleted(root: &Path) {
    fs::remove_file(root.join("old")).unwrap();
    let mut session = Session::open(root, "printf done");
    session.finish(&[], 0);
    assert!(session.output.ends_with(b"done"));
}

fn slow_reader(root: &Path) {
    let mut session =
        Session::open(root, "stty -echo; dd if=/dev/zero bs=1024 count=1024 2>/dev/null; read x; printf LAST; exit 7");
    while session.output.len() < 1 << 20 {
        assert!(!session.end);
        session.advance(1024, &mut &[][..]);
    }
    assert!(session.output.iter().all(|&byte| byte == 0));
    let mut input = &b"\n"[..];
    // The end of the program comes before its last output is read. But macOS keeps a program until then.
    while !input.is_empty() || session.code.is_none() && cfg!(not(target_os = "macos")) {
        assert!(session.advance(0, &mut input).read.is_none());
    }
    assert!(input.is_empty());
    session.finish(&[], 7);
    assert_eq!(&session.output[1 << 20..], b"LAST");
}

fn full_in_both_directions(root: &Path) {
    let mut session = Session::open(
        root,
        r#"
        stty raw -echo
        printf READY
        dd if=/dev/zero bs=1024 count=128 2>/dev/null
        dd bs=1 count=131072 2>/dev/null
        stty size
    "#,
    );
    while session.output.len() < 5 {
        assert!(!session.end);
        session.advance(5 - session.output.len(), &mut &[][..]);
    }
    assert_eq!(session.output, b"READY");
    let bytes = "ü界abc".repeat(16384);
    let mut input = bytes.as_bytes();
    let first = session.advance(0, &mut input);
    assert!(first.written > 0 && !input.is_empty());
    assert!(first.read.is_none());
    // Nothing is written then, because the command can be Stop.
    session.sender.write_all(b"!").unwrap();
    let interrupted = session.terminal.wait(Some(&session.control), &mut [0; 8], b"x", None).unwrap();
    assert!(interrupted.control && interrupted.written == 0 && interrupted.read.is_none());
    let mut byte = [0];
    std::io::Read::read_exact(&mut session.control, &mut byte).unwrap();
    let size = WindowSize { num_cols: 120, num_lines: 40, ..SIZE };
    for bad in [WindowSize { num_cols: 0, ..size }, WindowSize { cell_height: u16::MAX, ..size }] {
        assert!(session.terminal.resize(bad).is_err());
    }
    session.terminal.resize(size).unwrap();
    session.finish(input, 0);
    let output = &session.output[5..];
    assert!(output[..131072].iter().all(|&byte| byte == 0));
    assert_eq!(&output[131072..262144], bytes.as_bytes());
    assert_eq!(&output[262144..], b"40 120\n");
}

/// With input that nobody takes any more, and no room for output, only a command may wake the worker.
fn sleeps_when_the_program_has_gone(root: &Path) {
    let mut session = Session::open(root, "exit 0");
    while session.code.is_none() {
        session.advance(0, &mut &[][..]);
    }
    let mut input = &b"late"[..];
    let mut sender = session.sender.try_clone().unwrap();
    // If the wait is right, it is still waiting then, however slow the computer is.
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        sender.write_all(b"!").unwrap();
    });
    assert!(session.advance(0, &mut input).control, "it woke up with nothing to report");
}

fn dropping_does_not_wait(root: &Path) {
    use rustix::fs::{CWD, Mode, mkfifoat};
    let pipe = root.join("release");
    mkfifoat(CWD, &pipe, Mode::RUSR | Mode::WUSR).unwrap();
    let mut session = Session::open(root, "trap '' HUP; exec 3<release; printf R; read line <&3");
    let release = fs::OpenOptions::new().write(true).open(pipe).unwrap();
    while session.output.is_empty() {
        assert!(!session.end);
        session.advance(1, &mut &[][..]);
    }
    assert_eq!(session.output, b"R");
    // The shell cannot finish until we close the pipe, even after the hangup.
    drop(session);
    drop(release);
}

/// No reader comes back after Stop. The open-file check also catches a stuck destructor thread.
fn unread_output(root: &Path) {
    let mut session = Session::open(root, "trap '' HUP; printf READY%02000d 1; exec /bin/sleep 8");
    while session.output.is_empty() {
        session.advance(1, &mut &[][..]);
    }
    let pid = Pid::from_raw(session.terminal.leader() as i32).unwrap();
    drop(session);
    let start = Instant::now();
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
    while waitid(WaitId::Pid(pid), options).is_ok() {
        thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

fn suspended_job(root: &Path) {
    let mut session = Session::open(
        root,
        r#"
        trap 'trap "" HUP; /bin/sleep 8 & echo $! > saved; wait' HUP
        kill -STOP $$
    "#,
    );
    let pid = Pid::from_raw(session.terminal.leader() as i32).unwrap();
    waitid(WaitId::Pid(pid), WaitIdOptions::STOPPED).unwrap();
    assert!(session.terminal.stop(sleep).unwrap().is_empty());
    // The HUP handler must have run and its new child must have gone too.
    let late = fs::read_to_string(root.join("saved")).unwrap();
    assert!(is_gone(late.trim()));
}

fn replaced_shell(root: &Path) {
    let mut session = Session::open(root, "stty -echo; /bin/sleep 8 & printf R; read line; exec /bin/cat");
    while session.output.is_empty() {
        session.advance(1, &mut &[][..]);
    }
    assert!(session.terminal.programs().unwrap().is_empty());
    let mut keys = &b"\nhello\n"[..];
    while !session.output.ends_with(b"hello\r\n") {
        session.advance(128, &mut keys);
    }
    assert_eq!(session.terminal.programs().unwrap(), ["cat"]);
}

fn startup_exec(root: &Path) {
    for (program, expected) in
        [("/bin/bash -c 'printf R; read line; read line'", &[][..]), ("/bin/cat /dev/fd/3 -", &["cat"])]
    {
        // Whatever takes the place of the shell prints the letter, so by then it is there.
        let mut session = Session::open(root, &format!("exec 3<<EOF\nR\nEOF\nexec {program}"));
        while session.output.is_empty() {
            session.advance(1, &mut &[][..]);
        }
        assert_eq!(session.terminal.programs().unwrap(), expected, "{program}");
        session.advance(0, &mut &b"\n"[..]);
        assert_eq!(session.terminal.programs().unwrap(), expected, "{program}");
    }
}

fn direct_program(root: &Path) {
    let program = ToolCommand { program: "/bin/cat".into(), args: vec![] };
    let mut terminal =
        start(root, root, Launch::Program(program), HashMap::new(), SIZE, |_| Ok(()), &|| false).unwrap();
    let until = Instant::now() + PATIENCE;
    while terminal.programs().unwrap() != ["cat"] {
        assert!(Instant::now() < until, "direct program missing before the first key");
        thread::yield_now();
    }
    let start = Instant::now();
    assert!(terminal.stop(sleep).unwrap().is_empty());
    assert!(start.elapsed() < Duration::from_secs(5), "the program did not end in time");
}

#[cfg(target_os = "linux")]
fn renamed_thread(root: &Path) {
    let mut session = Session::open(
        root,
        r#"read line; node -e 'process.title="MainThread"; console.log("ready"); setInterval(()=>{},1000)' & wait"#,
    );
    let mut keys = &b"\n"[..];
    while !session.output.ends_with(b"ready\r\n") {
        assert!(!session.end);
        session.advance(128, &mut keys);
    }
    assert_eq!(session.terminal.programs().unwrap(), ["node"]);
}

#[cfg(target_os = "linux")]
fn no_list_at_the_first_key(root: &Path) {
    use rustix::process::{Resource, setrlimit};
    let mut session = Session::open(root, "/bin/sleep 8 & printf R; read line; read line; read line");
    while session.output.is_empty() {
        session.advance(1, &mut &[][..]);
    }
    let (files, limit) = use_up_descriptors();
    session.terminal.before_a_key();
    let key = session.terminal.wait(Some(&session.control), &mut [], b"\n", None);
    drop(files);
    setrlimit(Resource::Nofile, limit).unwrap();
    assert_eq!(key.unwrap().written, 1);
    session.advance(0, &mut &b"\n"[..]);
    // Until it has started, it can still have the name of the shell.
    assert_eq!(session.terminal.programs().unwrap().len(), 1);
    assert!(session.terminal.stop(sleep).unwrap().is_empty());
}

/// Leaves enough for the folder `/proc`, but not for a file in it. Whoever drops the files sets the limit back too.
#[cfg(target_os = "linux")]
fn use_up_descriptors() -> (Vec<fs::File>, rustix::process::Rlimit) {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let limit = getrlimit(Resource::Nofile);
    setrlimit(Resource::Nofile, Rlimit { current: Some(64), ..limit }).unwrap();
    let mut files = std::iter::from_fn(|| fs::File::open("/dev/null").ok()).collect::<Vec<_>>();
    files.pop();
    (files, limit)
}

#[cfg(target_os = "linux")]
fn no_descriptors(root: &Path) {
    use rustix::process::{Resource, setrlimit};
    let mut session = Session::open(root, "trap '' HUP; printf R; exec /bin/sleep 8");
    while session.output.is_empty() {
        session.advance(1, &mut &[][..]);
    }
    let (files, limit) = use_up_descriptors();
    let result = session.terminal.stop(sleep);
    // Keep the next sweep from sending HUP for its first 400 ms.
    let start = Instant::now();
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(400));
        drop(files);
    });
    let retry = session.terminal.stop(sleep);
    let elapsed = start.elapsed();
    release.join().unwrap();
    setrlimit(Resource::Nofile, limit).unwrap();
    assert_eq!(result.unwrap_err().raw_os_error(), Some(nix::libc::EMFILE));
    assert!(retry.unwrap().is_empty());
    assert!(elapsed >= Duration::from_millis(1400), "only {elapsed:?} including the failed scans");
}

fn many_jobs(root: &Path) {
    let mut session = Session::open(
        root,
        r#"
        trap '' HUP
        i=0
        while test $i -lt 60; do /bin/sleep 12 & printf '%s ' $!; i=$((i+1)); done
        printf R
        wait
    "#,
    );
    while !session.output.ends_with(b"R") {
        session.advance(8192, &mut &[][..]);
    }
    let jobs = String::from_utf8(session.output.clone()).unwrap();
    let jobs = Vec::from_iter(jobs.trim_end_matches('R').split_whitespace());
    assert_eq!(jobs.len(), 60);
    assert!(session.terminal.stop(sleep).unwrap().is_empty());
    assert!(jobs.into_iter().all(is_gone));
}

/// The library has a handler for the news that a program has ended. Linux tells the thread that started it, so each of these interrupts
/// the wait below. The time that is left must not begin again.
fn interrupted_wait(root: &Path) {
    let mut session = Session::open(root, "read line");
    let programs = Vec::from_iter(
        (1..=40).map(|n| Command::new("/bin/sleep").arg(format!("{}", n as f32 / 20.0)).spawn().unwrap()),
    );
    let start = Instant::now();
    session.terminal.wait(None, &mut [], &[], Some(Duration::from_millis(300))).unwrap();
    let waited = start.elapsed();
    for mut program in programs {
        program.wait().unwrap();
    }
    assert!((300..1500).contains(&waited.as_millis()), "{waited:?}");
}

fn wrong_identity(root: &Path) {
    let mut session = Session::open(root, "printf R; read line; printf saved");
    while session.output.is_empty() {
        session.advance(1, &mut &[][..]);
    }
    let mut old = backend::terminal::Session::record(session.terminal.leader(), std::process::id()).unwrap();
    old.start = "an earlier process".into();
    let mut pauses = 0;
    assert!(backend::terminal::end_sessions(&[old], |_| pauses += 1).unwrap().is_empty());
    assert_eq!(pauses, 1, "two looks that find nothing are enough");
    session.finish(b"\n", 0);
    assert!(session.output.ends_with(b"saved"));
}

/// It hears once that it should end, and what is said about it is only said when it has gone.
fn stubborn_program(root: &Path) {
    let mut session = Session::open(root, "trap 'printf x >> heard' HUP; printf R; while :; do :; done");
    while session.output.is_empty() {
        session.advance(1, &mut &[][..]);
    }
    let leader = session.terminal.leader();
    let record = backend::terminal::Session::record(leader, std::process::id()).unwrap();
    let mut was_gone = false;
    let pause = |time| {
        was_gone |= is_gone(&leader.to_string());
        thread::sleep(time);
    };
    assert!(backend::terminal::end_sessions(&[record], pause).unwrap().is_empty());
    assert!(was_gone);
    assert_eq!(fs::read_to_string(root.join("heard")).unwrap(), "x");
}

/// A session that we did not start must never be ended, so none is recorded.
fn only_our_leaders(root: &Path) {
    use backend::terminal::Session as Record;
    let us = std::process::id();
    let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    assert!(Record::record(child.id(), us).is_err(), "it leads no session");
    child.kill().unwrap();
    child.wait().unwrap();

    let mut session = Session::open(root, "read line");
    let leader = session.terminal.leader();
    assert!(Record::record(leader, us).is_ok());
    assert!(Record::record(leader, us + 1).is_err(), "it is the child of another process");
    session.finish(b"\n", 0);
}

/// The shell can be gone completely while its session goes on. The number stays taken, so what is there is still ours.
fn job_without_a_leader(root: &Path) {
    let mut session = Session::open(root, "stty -echo; trap '' HUP; /bin/sleep 30 & printf \"$!.\"; read line");
    while !session.output.ends_with(b".") {
        session.advance(8192, &mut &[][..]);
    }
    let job = String::from_utf8(session.output.clone()).unwrap().replace('.', "");
    let leader = session.terminal.leader();
    let record = backend::terminal::Session::record(leader, std::process::id()).unwrap();
    session.advance(0, &mut &b"\n"[..]);
    let leader = Pid::from_raw(leader as i32);
    rustix::process::waitpid(leader, rustix::process::WaitOptions::empty()).unwrap();
    assert!(!is_gone(&job));
    assert!(backend::terminal::end_sessions(&[record], thread::sleep).unwrap().is_empty());
    assert!(is_gone(&job));
}

/// Also true for one that has ended but was not collected yet.
pub fn is_gone(process: &str) -> bool {
    let status = Command::new("/bin/ps").args(["-p", process, "-o", "state="]).output().unwrap();
    let state = String::from_utf8(status.stdout).unwrap();
    state.is_empty() || state.trim().starts_with('Z')
}
