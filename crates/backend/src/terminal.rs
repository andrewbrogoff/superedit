//! Start a program on a Unix terminal. The starter is this same executable, so it can check its own working
//! directory and wait for registration before any code from the project runs. The worker reads through `unix`.

mod unix;

pub use alacritty_terminal::event::WindowSize;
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
use std::{env, fs};

const CHANGES: &str = "SUPEREDIT_TERMINAL_ENV";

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

/// Starts on a worker. `register` gets the session leader and must return success only after the interface
/// records it and the caller rechecks trust and cancellation. An error or a lost connection cancels the start.
pub fn start(
    root: &Path,
    folder: &Path,
    command: ToolCommand,
    mut changes: HashMap<String, Option<String>>,
    size: WindowSize,
    register: impl FnOnce(u32) -> io::Result<()>,
) -> io::Result<Terminal> {
    if !Path::new(&command.program).is_absolute() {
        return Err(Error::other("the terminal needs the full path to the program"));
    }
    let project = root.canonicalize()?;
    let directory = folder.canonicalize()?;
    if !directory.starts_with(&project) {
        return Err(Error::other("the terminal folder is outside the project"));
    }
    // Hold the inode until the starter has entered it, so removal cannot free its number for a replacement.
    let hold = |path: &Path| open(path, OFlags::DIRECTORY.union(OFlags::CLOEXEC), Mode::empty()).map(File::from);
    let project_handle = hold(&project)?;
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
    let terminal = Terminal::open(&options, size)?;
    terminal.ready()?;
    register(terminal.leader())?;
    if root.canonicalize()? != project
        || identity(&project_handle.metadata()?) != identity(&project.metadata()?)
        || folder.canonicalize()? != directory
    {
        return Err(Error::other("the terminal folder changed while starting"));
    }
    terminal.go()?;
    Ok(terminal)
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
    let result = io::stderr().write_all(b"R").and_then(|_| expect(&input, b'G'));
    tcsetattr(&input, OptionalActions::Now, &original)?;
    result?;
    check()?;
    io::stderr().write_all(b"G")
}

/// A single byte each way. Never read ahead into the program's input or output.
fn expect(file: &impl AsFd, expected: u8) -> io::Result<()> {
    let mut descriptors = [PollFd::new(file, PollFlags::IN)];
    let limit = Timespec { tv_sec: 10, tv_nsec: 0 };
    if retry_on_intr(|| poll(&mut descriptors, Some(&limit)))? == 0 {
        return Err(Error::new(ErrorKind::TimedOut, "the terminal took too long to start"));
    }
    let mut byte = [0];
    match retry_on_intr(|| rustix::io::read(file, &mut byte)) {
        Ok(1) if byte == [expected] => Ok(()),
        _ => Err(Error::other("the terminal could not start in the chosen folder")),
    }
}
