//! Small files in the state folder, which keep what the user answered or chose. What is missing counts as never written.
//!
//! While the user works, the window does not wait for the disk: [`StateWriter`] has a thread that writes, one thing after the other. The
//! window only waits for [`read`] when it opens, and for [`StateWriter::finish`] at its end. [`change`] writes a whole new file beside the
//! old one, and then gives it the old one's name. So a crash or a full disk leaves the old answers as they were.
//!
//! Several windows can change the same file. They take turns by locking a file beside it that is never replaced. A lock on the file
//! itself would go away with the old one, and on Windows it would be in the way of the new one.

use futures::channel::oneshot;
use journal::create_private;
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

type Job = Box<dyn FnOnce(&Path) + Send>;

/// Does what has to wait for the state folder, in the order asked.
pub(crate) struct StateWriter(mpsc::Sender<Job>);

impl StateWriter {
    pub fn new(state_dir: PathBuf) -> Self {
        let (send, jobs) = mpsc::channel::<Job>();
        thread::spawn(move || jobs.into_iter().for_each(|job| job(&state_dir)));
        Self(send)
    }

    /// Returns at once. `write` gets the state folder, and what it returns comes later.
    pub fn run<T: Send + 'static>(&self, write: impl FnOnce(&Path) -> T + Send + 'static) -> oneshot::Receiver<T> {
        let (send, written) = oneshot::channel();
        // Sending the result fails if nobody waits for it any more.
        let job = Box::new(move |state_dir: &Path| drop(send.send(write(state_dir))));
        self.0.send(job).expect("the thread runs as long as this value is there");
        written
    }

    /// Waits until everything so far is written, but not longer than `patience`.
    pub fn finish(&self, patience: Duration) {
        let (done, is_done) = mpsc::channel();
        drop(self.run(move |_| done.send(())));
        let _ = is_done.recv_timeout(patience);
    }
}

/// A file that is not there holds nothing. One that cannot be read or is damaged is an error, which says which of the two.
pub(crate) fn read<T: DeserializeOwned + Default>(state_dir: &Path, name: &str) -> io::Result<T> {
    match fs::read(state_dir.join(name)) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(T::default()),
        content => {
            serde_json::from_slice(&content?).map_err(|error| io::Error::other(format!("it is damaged ({error})")))
        }
    }
}

/// Changes what a file holds. This waits for the disk and for other windows.
pub(crate) fn change<T: DeserializeOwned + Default + Serialize>(
    state_dir: &Path,
    name: &str,
    change: impl FnOnce(&mut T),
) -> io::Result<()> {
    fs::create_dir_all(state_dir)?;
    let lock = File::create(state_dir.join(format!("{name}.lock")))?;
    lock.lock()?;
    let path = state_dir.join(name);
    let mut content = match fs::read(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => T::default(),
        old => parse(&old?), // If it is there but cannot be read, the other answers in it must not get lost.
    };
    change(&mut content);
    let new_path = state_dir.join(format!("{name}.new"));
    let mut file = create_private(&new_path)?; // An unfinished commit message is nobody else's business.
    file.write_all(&serde_json::to_vec(&content)?)?;
    file.sync_all()?;
    drop(file);
    replace(&new_path, &path)
}

/// Forgets what a file holds for a folder and for each one below it. On some disks, other capital letters name the same folder.
pub(crate) fn forget_folder<T: DeserializeOwned + Serialize>(
    state_dir: &Path,
    name: &str,
    folder: &str,
) -> io::Result<()> {
    let folder = folder.to_lowercase();
    change(state_dir, name, |kept: &mut BTreeMap<String, T>| {
        kept.retain(|path, _| !Path::new(&path.to_lowercase()).starts_with(&folder));
    })
}

/// On Windows, another program such as a virus scanner can block a file for a moment. So an error counts only after a second.
fn replace(new: &Path, old: &Path) -> io::Result<()> {
    let start = Instant::now();
    loop {
        match fs::rename(new, old) {
            Err(_) if start.elapsed().as_secs() == 0 => thread::sleep(Duration::from_millis(50)),
            result => return result,
        }
    }
}

fn parse<T: DeserializeOwned + Default>(content: &[u8]) -> T {
    serde_json::from_slice(content).unwrap_or_default()
}
