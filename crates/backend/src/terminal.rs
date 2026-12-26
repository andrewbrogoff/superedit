//! Start a program on a Unix terminal. The starter is this same executable, so it can check its own working
//! directory and wait for registration before any code from the project runs. The worker reads through `unix`.

mod control;
mod flow;
mod order;
mod process;
mod session;
mod unix;

pub use alacritty_terminal::event::WindowSize;
pub use control::{Control, Terminals};
pub use flow::{Flow, MOST_IN_PIECE};
pub use order::keep_first;
pub use session::{SWEEP, Session, end_sessions};
pub use unix::{Activity, Terminal};

use alacritty_terminal::tty;
use protocol::ToolCommand;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Mode, OFlags, open};
use rustix::io::retry_on_intr;
use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Error, ErrorKind, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};
use std::{env, fs};

const CHANGES: &str = "SUPEREDIT_TERMINAL_ENV";

/// What the backend and the starter tell each other. A control byte, because the system may print text first, for example about a missing
/// library. A terminal that echoes its input shows it as `^F`, so an echo is no answer.
const READY: u8 = 6;

/// The user's shell. Never look for it in the project, even when PATH includes the current folder.
pub fn shell() -> io::Result<ToolCommand> {
    let program = match env::var("SHELL") {
        Ok(path) if Path::new(&path).is_absolute() => path,
        Err(env::VarError::NotPresent) => "/bin/sh".into(),
        _ => return Err(Error::other("SHELL must give the full path to a shell")),
    };
    let args = if cfg!(target_os = "macos") { vec!["-l".into()] } else { vec![] };
    Ok(ToolCommand { program, args })
}

/// Only a shell can have idle prompt helpers.
pub enum Launch {
    /// A prompt waiting for commands.
    Shell(ToolCommand),
    /// A program that counts as work even before the first key.
    Program(ToolCommand),
}

/// Starts on a worker. `register` gets the session leader and must return success only after the interface
/// records it. An error or a lost connection cancels the start. So does `cancelled`, which is asked last, right before the program runs.
pub fn start(
    root: &Path,
    folder: &Path,
    launch: Launch,
    mut changes: HashMap<String, Option<String>>,
    size: WindowSize,
    register: impl FnOnce(u32) -> io::Result<()>,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Terminal> {
    let (command, shell) = match launch {
        Launch::Shell(command) => (command, true),
        Launch::Program(command) => (command, false),
    };
    if !Path::new(&command.program).is_absolute() {
        return Err(Error::other("the terminal needs the full path to the program"));
    }
    let shell = shell.then(|| {
        let name = command.program.rsplit('/').next().unwrap();
        // Linux stat records just the first 15 bytes, even if this cuts a character in two.
        #[cfg(target_os = "linux")]
        let name = String::from_utf8_lossy(&name.as_bytes()[..name.len().min(15)]);
        name.to_string()
    });
    check_place(root)?;
    let directory = folder.canonicalize()?;
    if !directory.starts_with(root) {
        return Err(Error::other("the terminal folder is outside the project"));
    }
    // Hold the inode until the starter has entered it, so removal cannot free its number for a replacement.
    let hold = |path: &Path| open(path, OFlags::DIRECTORY.union(OFlags::CLOEXEC), Mode::empty()).map(File::from);
    let project_handle = hold(root)?;
    let held = hold(&directory)?;
    let mut args = vec!["--terminal-child".into(), text(&directory)?, identity(&held.metadata()?), command.program];
    args.extend(command.args);

    // Alacritty supplies both window ids, even when it is not drawing the window. Keep the original values.
    // Carry project settings as data, out of the argument list and away from the starter's dynamic loader.
    for name in ["WINDOWID", "ALACRITTY_WINDOW_ID", CHANGES] {
        changes.entry(name.into()).or_insert_with(|| env::var(name).ok());
    }
    // On Linux an update can delete or replace the file of a running program. This still leads to the old one.
    let starter = if cfg!(target_os = "linux") { "/proc/self/exe".into() } else { text(&env::current_exe()?)? };
    let options = tty::Options {
        shell: Some(tty::Shell::new(starter, args)),
        env: HashMap::from([(CHANGES.into(), serde_json::to_string(&changes)?)]),
        ..Default::default()
    };
    let mut terminal = Terminal::open(&options, size, shell)?;
    terminal.ready()?;
    register(terminal.leader())?;
    check_place(root)?;
    if identity(&project_handle.metadata()?) != identity(&root.metadata()?) || folder.canonicalize()? != directory {
        return Err(Error::other("the terminal folder changed while starting"));
    }
    if cancelled() {
        return Err(Error::other("the terminal start was cancelled"));
    }
    terminal.go()?;
    Ok(terminal)
}

/// The user trusts the real folder with this path. By now a link to another one can have taken its place.
fn check_place(root: &Path) -> io::Result<()> {
    if root.canonicalize().is_ok_and(|real| real == root) {
        return Ok(());
    }
    Err(Error::other("the open folder was moved or replaced. Open it again"))
}

fn text(path: &Path) -> io::Result<String> {
    path.to_str().map(String::from).ok_or_else(|| Error::other("the terminal path is not UTF-8"))
}

fn identity(metadata: &fs::Metadata) -> String {
    format!("{}:{}", metadata.dev(), metadata.ino())
}

/// The private `--terminal-child` entry point. Only an exec error belongs on the terminal screen.
pub fn child(arguments: &[OsString]) -> ExitCode {
    let [folder, expected, program, args @ ..] = arguments else { return ExitCode::FAILURE };
    let mut command = Command::new(program);
    command.args(args);
    if prepare(&mut command, Path::new(folder), expected).is_err() {
        return ExitCode::FAILURE;
    }
    let error = command.exec();
    let _ = writeln!(io::stderr(), "Cannot start {}: {error}", Path::new(program).display());
    ExitCode::FAILURE
}

fn prepare(command: &mut Command, folder: &Path, expected: &OsStr) -> io::Result<()> {
    let changes: HashMap<String, Option<String>> = serde_json::from_str(&env::var(CHANGES).map_err(Error::other)?)?;
    #[cfg(target_os = "macos")]
    if ["LANG", "LC_ALL", "LC_CTYPE"].iter().all(|name| env::var_os(name).is_none()) {
        command.env("LANG", "en_US.UTF-8");
    }

    for (name, value) in changes {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    command.env("TERM", "xterm-256color").env("COLORTERM", "truecolor").env("PWD", folder);

    env::set_current_dir(folder)?;
    let check = || {
        if env::current_dir()? != folder || OsStr::new(&identity(&fs::metadata(".")?)) != expected {
            return Err(Error::other("the terminal folder changed"));
        }
        Ok(())
    };
    check()?;
    let input = io::stdin();
    let original = tcgetattr(&input)?;
    let mut quiet = original.clone();
    quiet.make_raw();
    tcsetattr(&input, OptionalActions::Now, &quiet)?;
    io::stderr().write_all(&[READY])?;
    wait_until_ready(&input)?;
    tcsetattr(&input, OptionalActions::Now, &original)?;
    check()?;
    io::stderr().write_all(&[READY])
}

/// Waits until there is something to read, or until `end`. The news that some program of ours has ended interrupts this, but then the
/// time does not begin again. Unlike a time limit of the socket itself, this also works on a Mac after the other side was closed.
fn can_read(file: &impl AsFd, end: Instant) -> io::Result<bool> {
    let rest = || Timespec::try_from(end.saturating_duration_since(Instant::now())).ok();
    Ok(retry_on_intr(|| poll(&mut [PollFd::new(file, PollFlags::IN)], rest().as_ref()))? > 0)
}

/// Reads single bytes, so that nothing of the program's own input or output is taken.
fn wait_until_ready(file: &impl AsFd) -> io::Result<()> {
    let end = Instant::now() + Duration::from_secs(10);
    let mut byte = [0];
    while byte != [READY] {
        if !can_read(file, end)? {
            return Err(Error::new(ErrorKind::TimedOut, "the terminal took too long to start"));
        }
        if !matches!(retry_on_intr(|| rustix::io::read(file, &mut byte)), Ok(1)) {
            return Err(Error::other("the terminal could not start in the chosen folder"));
        }
    }
    Ok(())
}
