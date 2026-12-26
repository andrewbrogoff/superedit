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
    real.unwrap_or_else(|| folder.components().collect())
}

/// Whether the user trusts this folder, given as [`real_folder`] names it. Whoever is not a window asks here.
pub fn is_trusted(state_dir: &Path, folder: &Path) -> bool {
    // A link may have taken its place since. The user was not asked about where that leads.
    let is_there = real_folder(folder) == folder;
    is_there && folder.to_str().is_some_and(|folder| remembered(state_dir, folder) == Some(true))
}

/// What the user said about a folder, or `None` if they were not asked yet.
pub(crate) fn remembered(state_dir: &Path, folder: &str) -> Option<bool> {
    state_file::read::<BTreeMap<String, bool>>(state_dir, FILE).remove(folder)
}

pub(crate) fn remember(state_dir: &Path, folder: &str, trusted: bool) -> io::Result<()> {
    state_file::change(state_dir, FILE, |answers: &mut BTreeMap<String, bool>| {
        answers.insert(folder.into(), trusted);
    })
}
