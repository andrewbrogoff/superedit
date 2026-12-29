//! A listening window with a real lock but no event loop, so a test can decide when to accept a request.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

pub fn listening(name: &str) -> (PathBuf, PathBuf, File) {
    let state = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&state);
    let inbox = state.join("windows/1234567890abcdef");
    fs::create_dir_all(&inbox).unwrap();
    let lock = File::create_new(inbox.join("lock")).unwrap();
    lock.lock().unwrap();
    fs::write(inbox.join("folder"), state.to_str().unwrap()).unwrap();
    (state, inbox, lock)
}

pub fn requests(inbox: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(inbox)
        .unwrap()
        .flatten()
        .map(|item| item.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "request"))
}
