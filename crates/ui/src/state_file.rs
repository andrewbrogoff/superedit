//! Small files in the state folder, which keep what the user answered or chose. What is missing or damaged counts as never written.

use serde::{Serialize, de::DeserializeOwned};
use std::fs::{self, File};
use std::io::{self, BufReader, Seek, Write};
use std::path::Path;

pub(crate) fn read<T: DeserializeOwned + Default>(state_dir: &Path, name: &str) -> T {
    let open = || {
        let file = File::open(state_dir.join(name)).ok()?;
        file.lock_shared().ok()?;
        Some(file)
    };
    open().map(|file| parse(&file)).unwrap_or_default()
}

pub(crate) fn change<T: DeserializeOwned + Default + Serialize>(
    state_dir: &Path,
    name: &str,
    change: impl FnOnce(&mut T),
) -> io::Result<()> {
    fs::create_dir_all(state_dir)?;
    let mut file = File::options().read(true).write(true).create(true).truncate(false).open(state_dir.join(name))?;
    // Another window may be changing it at the same moment.
    file.lock()?;
    let mut content = parse(&file);
    change(&mut content);
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(&serde_json::to_vec(&content)?)
}

fn parse<T: DeserializeOwned + Default>(file: &File) -> T {
    serde_json::from_reader(BufReader::new(file)).unwrap_or_default()
}
