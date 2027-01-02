//! Makes the Python environment of a new project, in `.venv`, and puts pytest into it if the user wants that.
//!
//! The user has pressed a button for this, but has not said yet that they trust the folder. So nothing in it or in the folders around it may
//! run or have a say. Python starts with `-I`, because otherwise it takes a `venv.py` in the current folder for its own. And it starts at
//! the root of the disk, because a `python3` of pyenv looks for `.python-version` in the current folder and all around it. What the user has
//! set for themselves counts: their PATH, and for pip an index, a proxy or a certificate.
//!
//! An environment is whole or not there. One that failed or was stopped is removed, and until it is done a file in it says so, see
//! [`UNFINISHED`]. If only pytest fails, the environment stays without it.

use crate::environment::{PYTHON, UNFINISHED, libraries};
use crate::tools::find_on_path;
use ::git::{End, run};
use protocol::{Event, Failure};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Fails if there is no environment afterwards. Otherwise it returns why there is no pytest in it, if it should be.
pub fn make(
    folder: &Path,
    with_pytest: bool,
    stop: &AtomicBool,
    tell: &dyn Fn(Event),
) -> Result<Option<Failure>, Failure> {
    let steps = Steps { root: folder.ancestors().last().unwrap_or(folder), stop, tell };
    let python =
        find_on_path(PYTHON).map_err(|_| Failure::Unsupported(format!("{PYTHON} was not found. {GET_PYTHON}")))?;
    let place = folder.join(".venv");
    tell(Event::MakingEnvironment);
    // Nobody else's may be removed below.
    fs::create_dir(&place).map_err(|error| failed(format!("{}: {error}", place.display())))?;
    let without_pytest = fill(&steps, &python, &place, with_pytest);
    without_pytest.map_err(|reason| {
        // Without this file nobody takes the rest for an environment, if that cannot be removed.
        let _ = fs::remove_file(place.join("pyvenv.cfg"));
        let left = fs::remove_dir_all(&place).err();
        let left = left.map(|error| format!(" A part of it is left in {}: {error}.", place.display()));
        let again = format!("To try again, run “{PYTHON} -m venv .venv” in the terminal.");
        failed(format!("{reason}{} {again}", left.unwrap_or_default()))
    })
}

const GET_PYTHON: &str = "Get it from https://www.python.org/downloads, or from your system.";

/// pip is added in a step of its own. `venv` can do both, but says only that pip failed, and not why.
fn fill(steps: &Steps<'_>, python: &str, place: &Path, with_pytest: bool) -> Result<Option<Failure>, String> {
    let io = |error: std::io::Error| sentence(&error.to_string());
    let unfinished = place.join(UNFINISHED);
    File::create_new(&unfinished).map_err(io)?;
    let path = place.to_string_lossy();
    steps.python(python, &["venv", "--without-pip", &path])?;
    let python = place.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
    let python = python.to_string_lossy();
    steps.python(&python, &["ensurepip", "--upgrade", "--default-pip"])?;
    let without_pytest = if with_pytest { add_pytest(steps, &python, place).err() } else { None };
    fs::remove_file(unfinished).map_err(io)?;
    Ok(without_pytest)
}

fn add_pytest(steps: &Steps<'_>, python: &str, place: &Path) -> Result<(), Failure> {
    (steps.tell)(Event::AddingPytest);
    let (before, prefix) = (parts(place), place.to_string_lossy());
    // Without `--prefix`, the user's own settings could send it into another environment, and replace what is there. They also hold a
    // proxy, so they are not left out. Packages that are not built yet would run code of their own here. Nobody could answer a question.
    let install = ["pip", "install", "--prefix", &prefix, "--only-binary", ":all:", "--no-input"];
    let install = [&install[..], &["--disable-pip-version-check", "pytest"]].concat();
    // With the setting `dry-run`, pip only says what it would do.
    let is_here = || {
        let why = |why| if steps.stop.load(Relaxed) { why } else { OWN_SETTINGS.into() };
        steps.python(python, &["pip", "show", "--quiet", "pytest"]).map_err(why)
    };
    steps.python(python, &install).and_then(|()| is_here()).map_err(|reason| {
        // pip takes a package for installed even if only a part of it is there.
        for part in parts(place).difference(&before) {
            let _ = if part.is_dir() { fs::remove_dir_all(part) } else { fs::remove_file(part) };
        }
        failed(format!("{reason} To try again, run “python -m pip install pytest” in the terminal."))
    })
}

const OWN_SETTINGS: &str = "pip did not put it into the environment, because of your own settings for pip.";

/// The packages and the programs in an environment.
fn parts(place: &Path) -> BTreeSet<PathBuf> {
    let mut folders = libraries(place);
    folders.insert(place.join(if cfg!(windows) { "Scripts" } else { "bin" }));
    folders.iter().filter_map(|folder| fs::read_dir(folder).ok()).flatten().flatten().map(|part| part.path()).collect()
}

struct Steps<'a> {
    root: &'a Path,
    stop: &'a AtomicBool,
    tell: &'a dyn Fn(Event),
}

impl Steps<'_> {
    /// Runs a module of a Python, or says in a sentence why that did not work. After a stop it is ended at once.
    fn python(&self, python: &str, module: &[&str]) -> Result<(), String> {
        let mut command = Command::new(python);
        command.args(["-I", "-m"]).args(module).current_dir(self.root);
        let end = run(command, "", self.stop, self.tell);
        let End { status, was_stopped, said } = end.map_err(|error| format!("{python} cannot be started: {error}."))?;
        match (status.success(), was_stopped) {
            (true, _) => Ok(()),
            (false, true) => Err("It was stopped.".into()),
            (false, false) => {
                Err(what_helps(python, status.code(), &said).unwrap_or_else(|| sentence(last_error(&said))))
            }
        }
    }
}

/// The failures that many people meet, in words that say what to do.
fn what_helps(python: &str, code: Option<i32>, said: &str) -> Option<String> {
    /// How Windows says that a program is not there. Its own `python` says it too, which is only a link to the shop.
    const NOT_THERE: i32 = 9009;
    let text = if code == Some(NOT_THERE) {
        format!("{python} is only a link to the Microsoft Store. {GET_PYTHON}")
    } else if said.contains("Unknown option: -I") {
        format!("{python} is too old. {GET_PYTHON}")
    } else if said.contains("No module named venv") || said.contains("No module named ensurepip") {
        "A part of Python is missing. On Debian and Ubuntu it is in the package python3-venv.".into()
    } else if said.contains("--prefix") {
        OWN_SETTINGS.into()
    } else if said.contains("connection broken by") && said.contains("No matching distribution") {
        "pip could not reach the server that has the packages. Look at the connection to the internet, and at your settings for a \
         proxy or a certificate."
            .into()
    } else {
        return None;
    };
    Some(text)
}

/// The line that says most about a failure. Python and pip explain more above it, and pip also warns below it.
fn last_error(said: &str) -> &str {
    let mut lines = said.lines().rev().map(str::trim).filter(|line| !line.is_empty());
    lines
        .clone()
        .find_map(|line| line.strip_prefix("ERROR: "))
        .or_else(|| lines.next())
        .unwrap_or("Python gave no reason")
}

fn sentence(text: &str) -> String {
    format!("{}.", text.trim_end_matches('.'))
}

fn failed(reason: String) -> Failure {
    Failure::Failed(reason)
}
