//! Remembers which folders the user trusts, so that each is asked about only once.
//!
//! The answers are in one small file, such as `{"/home/ann/project": true}`. If it is lost or damaged, the user is asked again.

use std::{collections::BTreeMap, fs, io, path::Path};

const FILE: &str = "trusted-folders.json";

/// What the user said about a folder, or `None` if they were not asked yet.
pub(crate) fn remembered(state_dir: &Path, folder: &str) -> Option<bool> {
    read(state_dir).remove(folder)
}

pub(crate) fn remember(state_dir: &Path, folder: &str, trusted: bool) -> io::Result<()> {
    let mut answers = read(state_dir);
    answers.insert(folder.into(), trusted);
    fs::create_dir_all(state_dir)?;
    fs::write(state_dir.join(FILE), serde_json::to_vec(&answers)?)
}

fn read(state_dir: &Path) -> BTreeMap<String, bool> {
    let bytes = fs::read(state_dir.join(FILE)).unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_default()
}
