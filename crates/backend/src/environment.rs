//! Knows the tools of a project: which Python runs its files, which Rust builds them and whether Zig and ZLS agree.
//!
//! Language servers, the debugger and the terminal all ask here, each time just before they start something, so they agree with each other, and a
//! new environment counts from the next start on.
//! Nobody may ask before the user trusts the folder. See `Dispatcher` in `lib.rs`.

mod rust;
mod zig;

pub use rust::toolchain;
pub use zig::minimum_zig_version;

use crate::files::read_start;
use process_wrap::std::CommandWrap;
use protocol::{Event, Failure, ToolCommand, Variables};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fs};

/// What the programs of a project are started with. Nothing is set if they get what superedit itself was started with.
#[derive(Default, PartialEq)]
pub struct Environment {
    /// The program that runs the project's files.
    pub interpreter: Option<String>,
    pub variables: Variables,
    /// Settings sent to a language server in its first message.
    pub options: Option<serde_json::Value>,
    /// What the environment says about itself. If it is made again in the same place, for another version, only this is different.
    settings: Vec<u8>,
    /// The real folders of its libraries, without links. ty looks for them only when it starts, and a link can lead elsewhere later.
    libraries: BTreeSet<PathBuf>,
}

/// Only a start asks outside programs. The watcher can report thousands of unrelated changes during one build.
pub fn for_server(
    name: &str,
    folder: &Path,
    command: &ToolCommand,
    cancelled: &dyn Fn() -> bool,
    tell: &dyn Fn(Event),
) -> Result<(Environment, Option<String>), Failure> {
    let check = Check { folder, cancelled, tell };
    match name {
        "ty" => Ok((python(folder)?, None)),
        "rust-analyzer" => rust::rust(command, &check),
        "zls" => zig::zig(command, &check),
        _ => Ok((Environment::default(), None)),
    }
}

/// What the user's shell gets in this folder: the variables, the folders that they put first on PATH, and why a broken Python environment
/// is not among them. Nothing here can refuse a terminal, because the user may need this very one to repair what is broken. The Rust of
/// the project is left to rustup, which looks at its pin each time. A choice made here would count more, also after a change of the pin
/// and in the next project the user goes to.
#[cfg_attr(windows, allow(dead_code, reason = "there is no terminal on Windows yet"))]
pub fn for_terminal(folder: &Path) -> (Variables, Option<OsString>, Option<String>) {
    let python = python(folder);
    let left_out = if let Err(Failure::Failed(reason)) = &python { Some(reason.clone()) } else { None };
    let mut variables = python.unwrap_or_default().variables;
    let inherited = env::var_os("PATH");
    let path = variables.iter().position(|(name, _)| *name == "PATH").map(|at| variables.remove(at).1);
    let mut folders: Vec<_> = path.as_ref().or(inherited.as_ref()).into_iter().flat_map(env::split_paths).collect();
    let mut chosen = folders.len() - inherited.iter().flat_map(env::split_paths).count();
    // Behind the project's Python, which can be in the folder of this Zig too, and before the rest. One with a `:` cannot be on PATH,
    // and one that is chosen already is not named twice.
    if let Some(zig) =
        zig::for_terminal().filter(|zig| env::join_paths([zig]).is_ok() && !folders[..chosen].contains(zig))
    {
        folders.insert(chosen, zig);
        chosen += 1;
    }
    let first = env::join_paths(&folders[..chosen]).ok().filter(|first| !first.is_empty());
    if first.is_some() {
        variables.extend(env::join_paths(folders).ok().map(|path| ("PATH", path)));
    }
    (variables, first, left_out)
}

impl Environment {
    /// Whether a server needs to start again with different settings.
    pub fn changed(&self, name: &str, folder: &Path, files: &BTreeSet<PathBuf>) -> bool {
        let changed = |file: &str| files.contains(&folder.join(file));
        match name {
            "ty" => python(folder).as_ref() != Ok(self),
            "rust-analyzer" => changed("rust-toolchain") || changed("rust-toolchain.toml"),
            "zls" => changed("build.zig.zon"),
            _ => false,
        }
    }
}

struct Check<'a> {
    folder: &'a Path,
    cancelled: &'a dyn Fn() -> bool,
    tell: &'a dyn Fn(Event),
}

impl Check<'_> {
    /// A wrapper may hang, flood either pipe or leave one open in another process.
    fn run(&self, tool: &ToolCommand, args: &[&str]) -> Result<String, Failure> {
        let failed = |error: io::Error| Failure::Failed(format!("Cannot check {}: {error}", tool.program));
        let mut command = Command::new(&tool.program);
        command
            .args(&tool.args)
            .args(args)
            .current_dir(self.folder)
            .env("RUSTUP_AUTO_INSTALL", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut command = CommandWrap::from(command);
        #[cfg(unix)]
        command.wrap(process_wrap::std::ProcessGroup::leader());
        #[cfg(windows)]
        command.wrap(process_wrap::std::JobObject);
        if (self.cancelled)() {
            return Err(Failure::Stale);
        }
        let mut child = command.spawn().map_err(failed)?;
        let group = child.id();
        (self.tell)(Event::GroupStarted { group });
        let too_long = Arc::new(AtomicBool::new(false));
        let output = read_pipe(child.stdout().take().expect("stdout was piped"), too_long.clone());
        let errors = read_pipe(child.stderr().take().expect("stderr was piped"), too_long.clone());
        let start = Instant::now();
        let result = loop {
            let finished = output.is_finished() && errors.is_finished();
            if too_long.load(Relaxed) || (self.cancelled)() || start.elapsed() >= Duration::from_secs(3) {
                let _ = child.start_kill();
                let _ = child.inner_mut().wait();
                let reason = if too_long.load(Relaxed) { "the answer is too long" } else { "did not answer in time" };
                break Err(io::Error::other(reason));
            }
            if finished && let Ok(Some(status)) = child.inner_mut().try_wait() {
                let reader = if status.success() { output } else { errors };
                break reader.join().expect("reading a pipe cannot panic").map(|text| (status, text));
            }
            thread::sleep(Duration::from_millis(5));
        };
        (self.tell)(Event::GroupEnded { group });
        let (status, text) = result.map_err(failed)?;
        let text = text.trim_end();
        if text.is_empty() {
            return Err(Failure::Failed(format!("{} gave no answer.", tool.program)));
        }
        if !status.success() {
            return Err(Failure::Failed(format!("{}: {text}", tool.program)));
        }
        Ok(text.into())
    }
}

fn read_pipe(pipe: impl Read + Send + 'static, too_long: Arc<AtomicBool>) -> thread::JoinHandle<io::Result<String>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.take(8192).read_to_end(&mut bytes)?;
        if bytes.len() == 8192 {
            too_long.store(true, Relaxed);
        }
        String::from_utf8(bytes).map_err(io::Error::other)
    })
}

/// Finds the Python that has the libraries of the project: the one of the environment in which superedit was started, or else of
/// `.venv` in the open folder. Without either, it is the user's own.
///
/// Another Python would not do if this one is broken: the program would only fail later, for a reason that is hard to see. It is not
/// started to find out, because a slow one would hold up the user's `Stop`.
pub fn python(folder: &Path) -> Result<Environment, Failure> {
    let active = env::var_os("VIRTUAL_ENV").map(PathBuf::from).filter(|path| path.is_absolute());
    if let Some(gone) = active.as_ref().filter(|path| !path.exists()) {
        return Err(Failure::Failed(format!(
            "superedit was started with VIRTUAL_ENV, which names the Python environment {}. That is gone. \
             Start superedit again without it.",
            gone.display()
        )));
    }
    // A link that leads nowhere is there too. A file is not an environment.
    let is_there = |path: &PathBuf| path.symlink_metadata().is_ok() && !path.is_file();
    let Some(place) = active.or_else(|| Some(folder.join(".venv")).filter(is_there)) else {
        return Ok(Environment::default());
    };
    // conda has no pyvenv.cfg, and ty refuses a VIRTUAL_ENV without one.
    let is_from_conda = place.join("conda-meta").is_dir();
    let variable = if is_from_conda { "CONDA_PREFIX" } else { "VIRTUAL_ENV" };
    // Python is in the first one. With conda on Windows, the libraries need programs from the second.
    let programs: &[&str] = match (cfg!(windows), is_from_conda) {
        (false, _) => &["bin"],
        (true, false) => &["Scripts"],
        (true, true) => &["", "Library\\bin", "Scripts"],
    };
    let programs: Vec<_> = programs.iter().map(|name| place.join(name)).collect();
    // Mostly a link, which must stay one: Python finds the libraries by the place where it was started.
    let python = programs[0].join(if cfg!(windows) { "python.exe" } else { "python" });
    let read = || read_start(&place.join("pyvenv.cfg")).ok().filter(|settings| has_home(settings));
    let settings = if is_from_conda { Some(Vec::new()) } else { read() };
    let settings = settings.filter(|_| python.is_file()).ok_or_else(|| {
        Failure::Failed(format!(
            "The Python environment {} is broken: a part of it is missing, or the Python that it was made from. \
             Delete it, and make it again if you need it.",
            place.display()
        ))
    })?;

    // A folder with a `:` in its name cannot be on PATH. Its Python works all the same.
    let path = path_with(programs);
    let interpreter = Some(python.to_string_lossy().into_owned());
    let libraries = libraries(&place);
    let mut variables: Variables =
        [(variable, place.into())].into_iter().chain(path.map(|path| ("PATH", path))).collect();
    if is_from_conda && env::var_os("VIRTUAL_ENV").is_some() {
        variables.push(("VIRTUAL_ENV", OsString::new())); // An empty one counts as none. ty would look only there otherwise.
    }
    Ok(Environment { interpreter, variables, settings, libraries, options: None })
}

fn path_with(programs: Vec<PathBuf>) -> Option<OsString> {
    let inherited = env::var_os("PATH");
    env::join_paths(programs.into_iter().chain(inherited.iter().flat_map(env::split_paths))).ok()
}

/// The libraries are in `Lib/site-packages` on Windows, and elsewhere in a folder like `lib/python3.14/site-packages`.
fn libraries(place: &Path) -> BTreeSet<PathBuf> {
    let folders = if cfg!(windows) {
        vec![place.join("Lib")]
    } else {
        fs::read_dir(place.join("lib")).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
    };
    folders.iter().filter_map(|folder| folder.join("site-packages").canonicalize().ok()).collect()
}

/// Whether an environment names the Python that it was made from, and that may still be there. On Windows the environment has
/// a small program instead of a link, and that stays when the Python that it starts is gone.
fn has_home(settings: &[u8]) -> bool {
    home_of(&String::from_utf8_lossy(settings)).is_some_and(|home| !matches!(Path::new(home).try_exists(), Ok(false)))
}

/// Reads out of a `pyvenv.cfg` where the Python is that the environment was made from. The line is `home = /usr/bin`.
pub fn home_of(settings: &str) -> Option<&str> {
    let mut lines = settings.lines().filter_map(|line| line.split_once('='));
    lines.find(|(name, _)| name.trim() == "home").map(|(_, home)| home.trim())
}
