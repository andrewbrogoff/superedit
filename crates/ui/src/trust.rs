//! Remembers which folders the user trusts, so that each is asked about only once.
//!
//! The answers are in one small file, such as `{"/home/ann/project": true}`. If it is lost or damaged, the user is asked again.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufReader, Seek, Write};
use std::path::Path;

const FILE: &str = "trusted-folders.json";

/// What the user said about a folder, or `None` if they were not asked yet.
pub(crate) fn remembered(state_dir: &Path, folder: &str) -> Option<bool> {
    let file = File::open(state_dir.join(FILE)).ok()?;
    file.lock_shared().ok()?;
    read(&file).remove(folder)
}

pub(crate) fn remember(state_dir: &Path, folder: &str, trusted: bool) -> io::Result<()> {
    fs::create_dir_all(state_dir)?;
    let mut file = File::options().read(true).write(true).create(true).truncate(false).open(state_dir.join(FILE))?;
    // Another window may be adding its answer at the same moment.
    file.lock()?;
    let mut answers = read(&file);
    answers.insert(folder.into(), trusted);
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(&serde_json::to_vec(&answers)?)
}

fn read(file: &File) -> BTreeMap<String, bool> {
    serde_json::from_reader(BufReader::new(file)).unwrap_or_default()
}
