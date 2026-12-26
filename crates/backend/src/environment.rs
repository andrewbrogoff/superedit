//! Knows the tools of a project: for now which Python runs its files, and what other programs must be told to use the same one.
//!
//! Language servers and the debugger all ask here, each time just before they start something, so they agree with each other, and a
//! new environment counts from the next start on. No answer is kept, because finding it takes only a few looks at the disk.
//! Nobody may ask before the user trusts the folder. See `Dispatcher` in `lib.rs`.

use crate::files::read_start;
use protocol::{Failure, Variables};
use std::env;
use std::path::{Path, PathBuf};

/// What the programs of a project are started with. Nothing is set if they get what superedit itself was started with.
#[derive(Default, PartialEq)]
pub struct Environment {
    /// The program that runs the project's files.
    pub interpreter: Option<String>,
    pub variables: Variables,
    /// What the environment says about itself. If it is made again in the same place, for another version, only this is different.
    settings: Vec<u8>,
}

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
    // A link that leads nowhere is there too. A file is not an environment.
    let is_there = |path: &PathBuf| path.symlink_metadata().is_ok() && !path.is_file();
    let Some(place) = active.or_else(|| Some(folder.join(".venv")).filter(is_there)) else {
        return Ok(Environment::default());
    };
    let programs = place.join(if cfg!(windows) { "Scripts" } else { "bin" });
    // Mostly a link, which must stay one: Python finds the libraries by the place where it was started.
    let python = programs.join(if cfg!(windows) { "python.exe" } else { "python" });
    let settings = read_start(&place.join("pyvenv.cfg")).ok().filter(|settings| python.is_file() && has_home(settings));
    let place_text = place.display();
    let settings = settings.ok_or_else(|| {
        Failure::Failed(format!(
            "The Python environment {place_text} is broken: its Python or its pyvenv.cfg is missing. \
             Delete it, and make it again if you need it."
        ))
    })?;

    let inherited = env::var_os("PATH");
    let path = env::join_paths([programs].into_iter().chain(inherited.iter().flat_map(env::split_paths)))
        .map_err(|error| Failure::Failed(format!("The programs in {place_text} cannot be on PATH: {error}")))?;
    let interpreter = Some(python.to_string_lossy().into_owned());
    Ok(Environment { interpreter, variables: vec![("VIRTUAL_ENV", place.into()), ("PATH", path)], settings })
}

/// Whether an environment names the Python that it was made from, and that may still be there. On Windows the environment has a small program instead
/// of a link, and that stays when the Python that it starts is gone.
fn has_home(settings: &[u8]) -> bool {
    let settings = String::from_utf8_lossy(settings);
    let mut lines = settings.lines().filter_map(|line| line.split_once('='));
    let home = lines.find(|(name, _)| name.trim() == "home");
    home.is_some_and(|(_, home)| !matches!(Path::new(home.trim()).try_exists(), Ok(false)))
}
