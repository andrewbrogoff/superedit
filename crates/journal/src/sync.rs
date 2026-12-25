//! The thread that makes journals safe from a power cut, and deletes the files that are then no longer needed.
//!
//! What was written is only with the operating system at first. A sync waits until it is on the disk, which can take seconds. So this
//! is not the thread that writes: what is typed meanwhile must not wait behind a sync, or a crash of superedit could lose it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// How long an edit may wait before it is made safe from a power cut. Waiting lets one sync serve many edits.
const SYNC_INTERVAL: Duration = Duration::from_secs(1);

/// The open lock file of a journal, or `None` once it was let go. Whoever needs the journal to stay locked holds the mutex.
pub type Lock = Mutex<Option<File>>;

/// The file that the writer writes to and this thread syncs.
pub struct OpenFile {
    pub file: File,
    /// The lock of its journal.
    lock: Arc<Lock>,
    pub sync_failed: Arc<AtomicBool>,
    /// Whether this thread knows that there is something new in it.
    pub is_to_be_synced: AtomicBool,
}

impl OpenFile {
    pub fn new(file: File, lock: Arc<Lock>) -> Self {
        Self { file, lock, sync_failed: Arc::default(), is_to_be_synced: AtomicBool::new(false) }
    }
}

/// Tells the sync thread that a file has something new.
pub struct Written {
    pub folder: PathBuf,
    pub number: u64,
    pub file: Arc<OpenFile>,
}

/// Syncs the files that were written to, all of them about once a second. Ends when nobody can write any more.
pub fn sync_all(written: &mpsc::Receiver<Written>) {
    while let Ok(first) = written.recv() {
        let start = Instant::now();
        let mut newest = BTreeMap::from([(first.folder, (first.number, first.file))]);
        while let Ok(next) = written.recv_timeout(SYNC_INTERVAL.saturating_sub(start.elapsed())) {
            newest.insert(next.folder, (next.number, next.file));
        }
        for (folder, (number, file)) in newest {
            // Before the sync, because what is written during it may need another one. A `store` could still be on its way when the sync
            // begins, and then the writer would not send what comes in between.
            file.is_to_be_synced.swap(false, Ordering::AcqRel);
            if sync(&folder, &file.file).is_err() {
                file.sync_failed.store(true, Ordering::Relaxed);
            }
            // Linux reports a failed sync only once, so after one failure a later success proves nothing.
            if !file.sync_failed.load(Ordering::Relaxed) {
                delete_older(&folder, number, &file.lock);
            }
        }
    }
}

/// Puts a file on the disk, and then the names that lead to it: those in its folder and in the two folders above.
///
/// Without that, a power cut could take away the lock file or the whole folder, and then recovery would not find the file.
pub fn sync(folder: &Path, file: &File) -> io::Result<()> {
    file.sync_data()?;
    // Windows does not let us open a folder.
    if cfg!(unix) {
        for folder in folder.ancestors().take(3) {
            File::open(folder)?.sync_all()?;
        }
    }
    Ok(())
}

/// Deletes the files that the one called `number` replaces.
fn delete_older(folder: &Path, number: u64, lock: &Lock) {
    let numbers = file_numbers(folder).unwrap_or_default();
    // Held until all are deleted: as soon as the journal is dropped, another window may be using these files.
    let lock = lock.lock().unwrap();
    if lock.is_none() {
        return;
    }
    for older in numbers.range(..number) {
        // If the journal was deleted meanwhile, nothing is left to do. A file that cannot be deleted does no harm.
        if fs::remove_file(folder.join(older.to_string())).is_err() && !folder.exists() {
            return;
        }
    }
}

/// The names of the files in a document's folder, apart from the lock.
pub fn file_numbers(folder: &Path) -> io::Result<BTreeSet<u64>> {
    let mut numbers = BTreeSet::new();
    for entry in fs::read_dir(folder)? {
        numbers.extend(entry?.file_name().to_str().and_then(|name| name.parse::<u64>().ok()));
    }
    Ok(numbers)
}
