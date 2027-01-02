//! Remembers which folders the user trusts, so that each is asked about only once.
//!
//! The answers are in one small file, such as `{"/home/ann/project": true}`. If it is lost or damaged, the user is asked again.

use crate::state_file;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

const FILE: &str = "trusted-folders.json";

/// The name by which tools know a folder. They follow links, and we must mean the same files.
pub fn real_folder(folder: &Path) -> PathBuf {
    // Windows writes real places in a form that tools do not understand. Links are rare there.
    let real = if cfg!(windows) { None } else { folder.canonicalize().ok() };
    // Taking the path apart removes a slash at its end.
    let path = real.unwrap_or_else(|| folder.components().collect());
    // A host and a window can spell the same drive differently.
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next()
        && let std::path::Prefix::Disk(drive) = prefix.kind()
    {
        let mut normalized = PathBuf::from(format!("{}:", char::from(drive.to_ascii_uppercase())));
        normalized.extend(path.components().skip(1));
        return normalized;
    }
    path
}

/// Whether the user trusts this folder, given as [`real_folder`] names it. Whoever is not a window asks here.
pub fn is_trusted(state_dir: &Path, folder: &Path) -> bool {
    // It may be gone since, or a link may have taken its place, and the user was not asked about where that leads. This comes last,
    // because reading the answers can take a while.
    folder.to_str().is_some_and(|folder| remembered(state_dir, folder) == Some(true))
        && folder.is_dir()
        && real_folder(folder) == folder
}

/// What the user said about a folder, or `None` if they were not asked yet.
pub(crate) fn remembered(state_dir: &Path, folder: &str) -> Option<bool> {
    state_file::read::<BTreeMap<String, bool>>(state_dir, FILE).unwrap_or_default().remove(folder)
}

pub(crate) fn remember(state_dir: &Path, folder: &str, trusted: bool) -> io::Result<()> {
    state_file::change(state_dir, FILE, |answers: &mut BTreeMap<String, bool>| {
        answers.insert(folder.into(), trusted);
    })
}

/// Forgets the answers about a folder and all folders in it, because a new one takes their place.
pub(crate) fn forget(state_dir: &Path, folder: &str) -> io::Result<()> {
    state_file::forget_folder::<bool>(state_dir, FILE, folder)
}
