//! A listening window with a real lock but no event loop, so a test can decide when to accept a request.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

pub fn listening(name: &str) -> (PathBuf, PathBuf, File) {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let mut state = root.join(name);
    // An interrupted permissions test can leave the inbox inaccessible.
    for number in 1.. {
        match fs::remove_dir_all(&state) {
            Ok(()) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied && state.is_dir() => {
                state = root.join(format!("{name}-{number}"));
            }
            Err(error) => panic!("{}: {error}", state.display()),
        }
    }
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

/// Stand in for the window when it claims a request from a live sender.
pub fn accept(path: &Path) -> std::io::Result<()> {
    let file = File::options().read(true).write(true).open(path)?;
    file.try_lock()?;
    fs::remove_file(path)
}
