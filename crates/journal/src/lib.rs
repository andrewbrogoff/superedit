//! The recovery journal: a copy on disk of every document with unsaved edits, so that a crash or a power cut does not lose them.
//!
//! The interface keeps one [`Journal`] per changed document. It creates the journal just before the first edit, appends each
//! accepted [`Change`] before drawing it, and deletes the journal when the document is saved. When a folder is opened, the
//! interface calls [`Journals::recover`], which finds what an earlier window left behind.
//!
//! Each document has a folder of its own, named by a random number, so its path does not matter:
//!
//! ```text
//! journals/5d1f09c2ab734e60/lock   locked by the window that has the document open
//! journals/5d1f09c2ab734e60/0      the document as it was, then one line for each change
//! journals/5d1f09c2ab734e60/1      the same document again, starting from a newer text
//! ```
//!
//! The newest file with a complete first line counts. An older one is deleted only once a newer one is safely on disk, so there
//! is a usable file at every moment. A damaged file is kept, as `journals/5d1f09c2ab734e60.<random number>.damaged`. Damage that
//! still reads as a valid change is not noticed. This file writes journals, and `recovery` reads them.

mod recovery;

pub use recovery::Recovery;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use text::Change;

/// How long an edit may wait before it is made safe from a power cut. Waiting lets one sync serve many edits.
const SYNC_INTERVAL: Duration = Duration::from_secs(1);

/// A document at one moment. It is the first line of a journal file, and it is what recovery gives back.
///
/// `Stamp` is whatever the caller uses to recognise a file's content. The journal only stores it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document<Stamp> {
    /// The folder that was open in the window.
    pub folder: String,
    /// The document's own path, or `None` if it was never saved.
    pub path: Option<String>,
    /// The stamp of the file on disk that the text is based on, or `None` if there was no such file.
    pub stamp: Option<Stamp>,
    /// The whole text.
    pub text: String,
}

/// The place where all journals are kept, and the thread that syncs them.
pub struct Journals {
    folder: PathBuf,
    written: mpsc::Sender<Written>,
}

impl Journals {
    /// Keeps journals in `state_folder`, which is created if needed.
    pub fn new(state_folder: &Path) -> io::Result<Self> {
        let folder = state_folder.join("journals");
        fs::create_dir_all(&folder)?;
        let (written, to_sync) = mpsc::channel();
        thread::Builder::new().name("journal sync".into()).spawn(move || sync_written(&to_sync))?;
        Ok(Self { folder, written })
    }

    /// Starts the journal of a document. `document` holds the text before the first change that will be appended.
    pub fn create<Stamp: Serialize>(&self, document: &Document<Stamp>) -> io::Result<Journal> {
        let folder = self.folder.join(random_name());
        fs::create_dir(&folder)?;
        let lock = create_private(&folder.join("lock"))?;
        lock.lock()?;
        let mut journal = Journal {
            lock: Arc::new(Mutex::new(Some(lock))),
            folder,
            number: 0,
            file: None,
            written: self.written.clone(),
        };
        if let Err(error) = journal.start_file(0, document) {
            // What went wrong first is what the user needs to know.
            let _ = journal.delete();
            return Err(error);
        }
        Ok(journal)
    }
}

/// The open lock file of a journal, or `None` once the journal is dropped. Whoever needs the journal to stay locked holds the mutex.
type Lock = Mutex<Option<File>>;

/// The journal of one open document. No other window can recover it while this value exists.
///
/// Dropping it leaves the files for a later recovery. [`Journal::delete`] removes them.
pub struct Journal {
    lock: Arc<Lock>,
    folder: PathBuf,
    /// The name of the file in use.
    number: u64,
    /// The file in use, or `None` after an append or a sync failed.
    file: Option<Arc<OpenFile>>,
    written: mpsc::Sender<Written>,
}

/// The file that a journal writes to and the sync thread syncs.
struct OpenFile {
    file: File,
    /// The lock of its journal.
    lock: Arc<Lock>,
    sync_failed: AtomicBool,
}

impl Journal {
    /// Adds a change. When this returns, the change survives a crash of superedit, and about a second later also a power cut.
    ///
    /// After an error, recovery gives back the text as it was before this change. Later changes are then ignored, without
    /// another error, until [`Journal::replace`] succeeds: replaying them without this one would produce a wrong text.
    /// If earlier changes could not be synced, the next one gets the error.
    pub fn append(&mut self, change: &Change) -> io::Result<()> {
        if let Some(file) = self.file.take() {
            if file.sync_failed.load(Ordering::Relaxed) {
                return Err(io::Error::other("the last edits could not be put on the disk"));
            }
            write_line(&file.file, change)?;
            self.use_file(file);
        }
        Ok(())
    }

    /// Starts again from `document`, which holds the current text. Use it after a save that newer edits have overtaken,
    /// and to make a journal work again after [`Journal::append`] failed.
    ///
    /// After an error, the journal is as it was before.
    pub fn replace<Stamp: Serialize>(&mut self, document: &Document<Stamp>) -> io::Result<()> {
        let next =
            self.number.checked_add(1).ok_or_else(|| io::Error::other("there is no higher number for a file"))?;
        self.start_file(next, document)
    }

    /// Removes the journal, because the document is saved or the user gave up its changes.
    ///
    /// This does not wait for the disk. After a power cut in the next seconds, the document may be offered once more.
    pub fn delete(self) -> io::Result<()> {
        // Recovery skips a folder without a lock file, so a crash after this line cannot bring back an old text.
        fs::remove_file(self.folder.join("lock"))?;
        fs::remove_dir_all(&self.folder)
    }

    /// Writes the first line of a new file, and switches to it.
    fn start_file<Stamp: Serialize>(&mut self, number: u64, document: &Document<Stamp>) -> io::Result<()> {
        let path = self.folder.join(number.to_string());
        let file = create_private(&path)?;
        if let Err(error) = write_line(&file, document) {
            // Recovery passes over half a file, but the disk may be full, and the older file still has to grow.
            let _ = fs::remove_file(path);
            return Err(error);
        }
        self.switch_to(number, file);
        Ok(())
    }

    /// Uses another file from now on.
    fn switch_to(&mut self, number: u64, file: File) {
        self.number = number;
        self.use_file(Arc::new(OpenFile { file, lock: Arc::clone(&self.lock), sync_failed: AtomicBool::new(false) }));
    }

    /// Uses this file for the next change, and has it synced.
    fn use_file(&mut self, file: Arc<OpenFile>) {
        self.file = Some(Arc::clone(&file));
        let written = Written { folder: self.folder.clone(), number: self.number, file };
        self.written.send(written).expect("the sync thread runs as long as there is a journal");
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        // If the sync thread is deleting older files, normally one or two, this waits. Then another window can take the journal at once.
        *self.lock.lock().unwrap() = None;
    }
}

/// Tells the sync thread that a file has something new.
struct Written {
    folder: PathBuf,
    number: u64,
    file: Arc<OpenFile>,
}

/// Syncs the files that were written to, all of them about once a second. Ends when nobody can write any more.
fn sync_written(written: &mpsc::Receiver<Written>) {
    while let Ok(first) = written.recv() {
        let start = Instant::now();
        let mut newest = BTreeMap::from([(first.folder, (first.number, first.file))]);
        while let Ok(next) = written.recv_timeout(SYNC_INTERVAL.saturating_sub(start.elapsed())) {
            newest.insert(next.folder, (next.number, next.file));
        }
        for (folder, (number, file)) in newest {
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
fn sync(folder: &Path, file: &File) -> io::Result<()> {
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
        // Mostly this means that the journal was deleted meanwhile, and the others too. Otherwise they stay for now, which does no harm.
        if fs::remove_file(folder.join(older.to_string())).is_err() {
            return;
        }
    }
}

/// A name that no other journal has.
fn random_name() -> String {
    // The standard library gives each `RandomState` its own random keys, which makes this a random number.
    format!("{:016x}", RandomState::new().hash_one(()))
}

/// The names of the files in a document's folder, apart from the lock.
fn file_numbers(folder: &Path) -> io::Result<BTreeSet<u64>> {
    let mut numbers = BTreeSet::new();
    for entry in fs::read_dir(folder)? {
        numbers.extend(entry?.file_name().to_str().and_then(|name| name.parse::<u64>().ok()));
    }
    Ok(numbers)
}

/// Creates a file that only this user can read, from the first moment.
fn create_private(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create(true).truncate(true);
    // On Windows, the user's own folders are private already, and so is everything in them.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Writes one line of JSON. JSON escapes line breaks inside a text, so a line always ends where it should.
fn write_line(mut file: &File, value: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    file.write_all(&line)
}
