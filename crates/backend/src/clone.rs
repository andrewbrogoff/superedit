//! Clones a repository into a new folder, for the box "Clone a repository" of the window.
//!
//! Git works in a private folder beside the place for the new one, and that gets its real name in one step at the end. So nobody sees a half
//! of it there, and what others put at that place meanwhile stays. A Git that is stopped or fails would otherwise take it for its own.
//!
//! What is not whole is removed. Once Git has succeeded, nothing is: if the folder cannot get its name, it stays where it is, and the user
//! can try another name without the download. A backend that is killed, or that has to end before all of a large part is removed, leaves
//! the private folder behind. Its name says what it is.

use crate::{names, new_project};
use protocol::{Event, Failure, Response, clone_address};
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Carries out [`protocol::Request::Clone`]. `stop` ends Git. `tell` hears which programs run, and how far they are.
pub fn clone(
    address: &str,
    path: &str,
    parent: bool,
    finished: Option<String>,
    stop: &AtomicBool,
    tell: &dyn Fn(Event),
) -> Result<Response, Failure> {
    let (address, _) = clone_address(address).map_err(|why| Failure::Failed(why.into()))?;
    let (folder, _) = new_project::place(path, parent)?;
    let (private, remarks) = match finished {
        Some(finished) if Path::new(&finished).is_dir() => (PathBuf::from(finished), String::new()),
        Some(finished) => return Err(Failure::Failed(format!("{finished} is not there any more."))),
        None => download(address, folder, stop, tell)?,
    };
    let (folder, elsewhere) = match names::rename_folder(&private, folder) {
        Ok(()) => (folder, None),
        Err(why) => (&*private, Some(why)),
    };
    Ok(Response::Cloned { folder: folder.to_string_lossy().into_owned(), elsewhere, remarks })
}

/// Clones into a new folder beside `target`. Returns it, and what the user should know about the repository.
fn download(
    address: &str,
    target: &Path,
    stop: &AtomicBool,
    tell: &dyn Fn(Event),
) -> Result<(PathBuf, String), Failure> {
    // The standard library gives each `RandomState` its own random keys, which makes this a random number.
    let private = target.with_file_name(format!(".superedit-clone-{:016x}", RandomState::new().hash_one(())));
    new_project::make_folder(&private)?;
    let told = |error| crate::files::failed(&private.to_string_lossy(), error);
    let identity = names::identity(&private).map_err(told)?;
    let cloned = ::git::clone(address, &private, stop, tell);
    let is_ours = names::identity(&private).is_ok_and(|now| now == identity);
    let left = if is_ours && cloned.is_err() { fs::remove_dir_all(&private).err() } else { None };
    match cloned {
        Ok(_) if !is_ours => Err(told(std::io::Error::other("another program has moved it meanwhile"))),
        Ok(mut remarks) => {
            if private.join(".gitmodules").is_file() {
                remarks +=
                    " Its submodules are not here yet. To get them, run “git submodule update --init” in the terminal.";
            }
            Ok((private, remarks.trim_start().into()))
        }
        Err(Failure::Failed(why)) if let Some(error) = left => {
            Err(Failure::Failed(format!("{why}\n\nA part of it is left in {}: {error}.", private.display())))
        }
        Err(why) => Err(why),
    }
}
