//! Knows the tools of a project: for now which Python runs its files, and what other programs must be told to use the same one.
//!
//! Language servers, the debugger and the tests all ask here, each time just before they start something, so they agree with each other,
//! and a new environment counts from the next start on. No answer is kept, because finding it takes only a few looks at the disk.
//! Nobody may ask before the user trusts the folder. See `Dispatcher` in `lib.rs`.

use crate::files::read_start;
use protocol::{Failure, Variables};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{env, fs};

/// What the programs of a project are started with. Nothing is set if they get what superedit itself was started with.
#[derive(Default, PartialEq)]
pub struct Environment {
    /// The program that runs the project's files.
    pub interpreter: Option<String>,
    pub variables: Variables,
    /// What the environment says about itself. If it is made again in the same place, for another version, only this is different.
    settings: Vec<u8>,
    /// The real folders of its libraries, without links. ty looks for them only when it starts, and a link can lead elsewhere later.
    libraries: BTreeSet<PathBuf>,
}

/// The name of the user's own Python. On Windows, `python3` can be a program that only opens the shop. Elsewhere, `python` can be missing or
/// very old.
pub const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// The environment for the language server with this name.
///
/// Ruff gets none. It neither runs Python nor looks for libraries, so a broken environment must not take it away.
pub fn for_server(name: &str, folder: &Path) -> Result<Environment, Failure> {
    match name {
        "ty" => python(folder),
        _ => Ok(Environment::default()),
    }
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

    let inherited = env::var_os("PATH");
    // A folder with a `:` in its name cannot be on PATH. Its Python works all the same.
    let path = env::join_paths(programs.into_iter().chain(inherited.iter().flat_map(env::split_paths))).ok();
    let interpreter = Some(python.to_string_lossy().into_owned());
    let libraries = libraries(&place);
    let mut variables: Variables =
        [(variable, place.into())].into_iter().chain(path.map(|path| ("PATH", path))).collect();
    if is_from_conda && env::var_os("VIRTUAL_ENV").is_some() {
        variables.push(("VIRTUAL_ENV", OsString::new())); // An empty one counts as none. ty would look only there otherwise.
    }
    Ok(Environment { interpreter, variables, settings, libraries })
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
