//! The thread that writes all journals, so that the interface never waits for the disk.
//!
//! It alone creates and writes the files of the journals in use, and it alone locks them and lets go of them. It also deletes whole
//! journals, while the thread in `sync` deletes the files that a newer one replaces. The interface gives it [`Order`]s, which it carries
//! out one after the other. So a journal is never let go before all of it is written.
//!
//! What goes wrong is noted in the [`Status`] of the journal, where the interface looks from time to time.

use crate::MOMENT;
use crate::sync::{Lock, OpenFile, Written};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;
use text::Change;

/// Something for the writer to do.
pub struct Order {
    /// The number of the journal, or anything if the task is not about a single one. An order for one that is not open does nothing.
    pub journal: u64,
    /// How much memory it needs until it is carried out.
    pub bytes: usize,
    pub sent: Instant,
    pub task: Task,
}

pub enum Task {
    Open(Files),
    /// Adds a line to the file in use.
    Append(Change),
    /// Starts a new file. If the interface has left out a change before this, nothing more may be added to the older file, even if the
    /// new one cannot be written.
    Replace {
        line: FirstLine,
        has_gap: bool,
    },
    Delete,
    LetGo,
    LetGoOfAll,
    /// Tells the sender that all orders before this one were carried out.
    Report(mpsc::Sender<()>),
}

/// Makes the first line of a file. The writer calls it, because that takes longer than copying the text did.
pub type FirstLine = Box<dyn FnOnce() -> io::Result<Vec<u8>> + Send>;

/// Turns a value into one line of JSON. JSON escapes line breaks inside a text, so a line always ends where it should.
pub fn line(value: &impl Serialize) -> io::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    Ok(line)
}

/// What the writer has not done yet, for all journals together.
#[derive(Default)]
pub struct Waiting {
    bytes: AtomicUsize,
    /// When the order was sent that the writer is busy with.
    since: Mutex<Option<Instant>>,
}

impl Waiting {
    pub fn add(&self, bytes: usize) {
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn bytes(&self) -> usize {
        self.bytes.load(Ordering::Relaxed)
    }

    /// Whether the disk takes so long that the user must know.
    pub fn is_stuck(&self) -> bool {
        self.since.lock().unwrap().is_some_and(|since| since.elapsed() >= MOMENT)
    }
}

/// How one journal is doing.
#[derive(Default)]
pub struct Status {
    /// How many of its changes and whole texts wait for the writer.
    waiting: AtomicUsize,
    health: Mutex<Health>,
}

#[derive(Default)]
struct Health {
    /// Why the last line was not written.
    error: Option<String>,
    /// Whether the file in use could not be synced. The sync thread sets this.
    sync_failed: Arc<AtomicBool>,
}

impl Status {
    pub fn add_one(&self) {
        self.waiting.fetch_add(1, Ordering::Relaxed);
    }

    pub fn is_waiting(&self) -> bool {
        // Whoever sees that all is done must also see how it went.
        self.waiting.load(Ordering::Acquire) > 0
    }

    pub fn error(&self) -> Option<String> {
        let health = self.health.lock().unwrap();
        let sync_failed = health.sync_failed.load(Ordering::Relaxed);
        health.error.clone().or_else(|| sync_failed.then(|| "the last edits could not be put on the disk".into()))
    }
}

/// Carries out orders until nobody can send any more.
pub fn write_all(orders: mpsc::Receiver<Order>, waiting: &Waiting) {
    let mut open = BTreeMap::new();
    for Order { journal, bytes, sent, task } in orders {
        *waiting.since.lock().unwrap() = Some(sent);
        carry_out(task, journal, &mut open);
        *waiting.since.lock().unwrap() = None;
        waiting.bytes.fetch_sub(bytes, Ordering::Relaxed);
    }
}

fn carry_out(task: Task, journal: u64, open: &mut BTreeMap<u64, Files>) {
    match task {
        Task::Open(files) => drop(open.insert(journal, files)),
        Task::Append(change) => {
            if let Some(files) = open.get_mut(&journal) {
                files.append(&change);
            }
        }
        Task::Replace { line, has_gap } => {
            if let Some(files) = open.get_mut(&journal) {
                if has_gap {
                    files.file = None;
                }
                files.replace(line);
            }
        }
        Task::Delete => {
            if let Some(mut files) = open.remove(&journal) {
                files.delete();
            }
        }
        Task::LetGo => drop(open.remove(&journal)),
        Task::LetGoOfAll => open.clear(),
        Task::Report(done) => drop(done.send(())), // It fails if nobody waits any more.
    }
}

/// The files of one journal. Dropping this lets go of them.
pub struct Files {
    folder: PathBuf,
    /// `None` as long as there is no folder.
    lock: Option<Arc<Lock>>,
    /// The name of the newest file, or `None` if there is none.
    newest: Option<u64>,
    /// The file that the next change is added to. `None` before the first one, and after a change is missing in it.
    file: Option<Arc<OpenFile>>,
    status: Arc<Status>,
    written: mpsc::Sender<Written>,
}

impl Files {
    /// The files of a new journal. The first [`Task::Replace`] creates them.
    pub fn new(folder: PathBuf, written: mpsc::Sender<Written>) -> Self {
        Self { folder, lock: None, newest: None, file: None, status: Arc::default(), written }
    }

    /// The files that an earlier window left behind. The next change is written to `file`, which is the one called `number`.
    pub fn taken_over(folder: PathBuf, lock: File, number: u64, file: File, written: mpsc::Sender<Written>) -> Self {
        let mut files = Self::new(folder, written);
        files.lock = Some(Arc::new(Mutex::new(Some(lock))));
        files.switch_to(number, file);
        files
    }

    pub fn status(&self) -> Arc<Status> {
        Arc::clone(&self.status)
    }

    /// Adds a line to the file in use. If that fails, no later one may follow, because the changes would not fit together.
    fn append(&mut self, change: &Change) {
        if let Some(file) = self.file.take().filter(|file| !file.sync_failed.load(Ordering::Relaxed)) {
            match line(change).and_then(|line| (&file.file).write_all(&line)) {
                Ok(()) => self.use_file(file),
                Err(error) => self.status.health.lock().unwrap().error = Some(error.to_string()),
            }
        }
        self.status.waiting.fetch_sub(1, Ordering::Release);
    }

    /// Starts a new file. If that fails, the older one stays in use.
    fn replace(&mut self, line: FirstLine) {
        if let Err(error) = self.start_file(line) {
            if self.newest.is_none() {
                self.delete(); // Nobody needs an empty folder.
            }
            self.status.health.lock().unwrap().error = Some(error.to_string());
        }
        self.status.waiting.fetch_sub(1, Ordering::Release);
    }

    fn start_file(&mut self, line: FirstLine) -> io::Result<()> {
        let line = line()?;
        let number = self.newest.map_or(Some(0), |newest| newest.checked_add(1));
        let number = number.ok_or_else(|| io::Error::other("there is no higher number for a file"))?;
        if self.lock.is_none() {
            fs::create_dir_all(&self.folder)?;
            let lock = create_private(&self.folder.join("lock"))?;
            lock.lock()?;
            self.lock = Some(Arc::new(Mutex::new(Some(lock))));
        }
        let path = self.folder.join(number.to_string());
        let mut file = create_private(&path)?;
        if let Err(error) = file.write_all(&line) {
            // Recovery passes over half a file, but the disk may be full, and the older file still has to grow.
            let _ = fs::remove_file(path);
            return Err(error);
        }
        self.switch_to(number, file);
        Ok(())
    }

    /// Uses another file from now on.
    fn switch_to(&mut self, number: u64, file: File) {
        let lock = Arc::clone(self.lock.as_ref().expect("the folder was locked before it got a file"));
        let file = OpenFile::new(file, lock);
        *self.status.health.lock().unwrap() = Health { error: None, sync_failed: Arc::clone(&file.sync_failed) };
        self.newest = Some(number);
        self.use_file(Arc::new(file));
    }

    /// Uses this file for the next change, and has it synced.
    fn use_file(&mut self, file: Arc<OpenFile>) {
        if let Some(number) = self.newest {
            let written = Written { folder: self.folder.clone(), number, file: Arc::clone(&file) };
            self.written.send(written).expect("the sync thread runs as long as there is a journal");
        }
        self.file = Some(file);
    }

    fn delete(&mut self) {
        // Recovery skips a folder without a lock file, so a crash after the first step cannot bring back an old text.
        // If one of them fails, the worst that can happen is that the text is offered once more.
        let _ = fs::remove_file(self.folder.join("lock")).and_then(|()| fs::remove_dir_all(&self.folder));
        self.let_go();
    }

    fn let_go(&mut self) {
        if let Some(lock) = self.lock.take() {
            // If the sync thread is deleting older files, normally one or two, this waits. Then another window can take the journal at once.
            if let Some(file) = lock.lock().unwrap().take() {
                // Closing is not enough: a program that is being started right now has our open files too, for a moment.
                let _ = file.unlock();
            }
        }
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        self.let_go();
    }
}

/// Creates a file that only this user can read, from the first moment. One that is there already is emptied, and keeps its rights.
pub fn create_private(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create(true).truncate(true);
    // On Windows, the user's own folders are private already, and so is everything in them.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}
