//! Remembers which folders the user trusts, so that each is asked about only once.
//!
//! The answers are in one small file, such as `{"/home/ann/project": true}`. If it is lost or damaged, the user is asked again.

use crate::state_file;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

const FILE: &str = "trusted-folders.json";

/// What the user said about a folder, or `None` if they were not asked yet.
pub(crate) fn remembered(state_dir: &Path, folder: &str) -> Option<bool> {
    state_file::read::<BTreeMap<String, bool>>(state_dir, FILE).remove(folder)
}

pub(crate) fn remember(state_dir: &Path, folder: &str, trusted: bool) -> io::Result<()> {
    state_file::change(state_dir, FILE, |answers: &mut BTreeMap<String, bool>| {
        answers.insert(folder.into(), trusted);
    })
}
