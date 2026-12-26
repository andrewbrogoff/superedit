//! The recovery journal: a copy on disk of every document with unsaved edits, so that a crash or a power cut does not lose them.
//!
//! The interface keeps one [`Journal`] per changed document. It creates the journal after the first edit, appends each later
//! [`Change`], and deletes the journal when the document is saved. When a folder is opened, the interface calls
//! [`Journals::recover`], which finds what an earlier window left behind.
//!
//! A disk can be stuck for seconds, and typing must go on. So nothing here waits for it, except [`Journals::recover`],
//! [`Journals::wait`] and [`Journals::finish`]. All other calls only leave an order for a thread of our own, in `writer`, which
//! does them one after the other. While the disk works, that takes far less than the 50 ms that the user is promised. Another
//! thread, in `sync`, makes what was written safe from a power cut about once a second. That can take long, and what is typed
//! must not wait behind it.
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
//! is a usable file at every moment. While that fails, only the oldest and the newest stay. A damaged file is kept, as
//! `journals/5d1f09c2ab734e60.<random number>.damaged`. Damage that still reads as a valid change is not noticed. `recovery`
//! reads the files.

mod recovery;
mod sync;
mod writer;

pub use recovery::Recovery;
pub use writer::create_private;

use serde::{Deserialize, Serialize};
use std::hash::{BuildHasher, RandomState};
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use sync::Written;
use text::{Change, Edit, MAX_BYTES};
use writer::{Files, FirstLine, Order, Status, Task, Waiting};

/// How many bytes may wait for the disk. What would exceed this is left out.
///
/// It is the whole text of three of the largest documents and hours of typing. So only a disk that is stuck gets there, and then
/// superedit still needs far less memory than the 250 MB that it promises for large files.
const MOST_WAITING: usize = 32 << 20;

/// How long the disk may take before the user hears of it. A busy one can need most of a second, and is not worth a warning.
const MOMENT: Duration = Duration::from_secs(1);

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

/// The place where all journals are kept, and the threads that write and sync them.
pub struct Journals {
    folder: PathBuf,
    orders: Orders,
    written: mpsc::Sender<Written>,
}

impl Journals {
    /// Keeps journals in `state_folder`, which is created when it is needed.
    ///
    /// # Panics
    ///
    /// If the system has no room for two more threads.
    pub fn new(state_folder: &Path) -> Self {
        let (written, to_sync) = mpsc::channel();
        thread::spawn(move || sync::sync_all(&to_sync));
        let (send, orders) = mpsc::channel();
        let waiting = Arc::new(Waiting::default());
        let orders_of_window = Orders { send, waiting: Arc::clone(&waiting) };
        thread::spawn(move || writer::write_all(orders, &waiting));
        Self { folder: state_folder.join("journals"), orders: orders_of_window, written }
    }

    /// Starts the journal of a document. `document` holds the text before the first change that will be appended.
    pub fn create<Stamp: Serialize + Send + 'static>(&self, document: Document<Stamp>) -> Journal {
        let folder = self.folder.join(format!("{:016x}", random_number()));
        let mut journal = self.open(Files::new(folder, self.written.clone()));
        journal.replace(document);
        journal
    }

    /// Leaves files to the writer, and returns what the interface needs to give orders about them.
    fn open(&self, files: Files) -> Journal {
        let journal =
            Journal { id: random_number(), orders: self.orders.clone(), status: files.status(), has_gap: false };
        journal.order(Task::Open(files));
        journal
    }

    /// Writes all that waits, and lets go of every journal, so that another window can recover it. After that, orders do nothing.
    ///
    /// Call this when the window has closed, after giving the whole text to each journal that has stopped. Returns whether it was
    /// done within `patience`.
    pub fn finish(&self, patience: Duration) -> bool {
        self.orders.send(0, 0, Task::LetGoOfAll);
        self.wait(patience)
    }

    /// Waits until every order so far was carried out. Returns false if that takes longer than `patience`.
    pub fn wait(&self, patience: Duration) -> bool {
        let (done, is_done) = mpsc::channel();
        self.orders.send(0, 0, Task::Report(done));
        is_done.recv_timeout(patience).is_ok()
    }
}

/// The way to the writer. All clones lead to the same one.
#[derive(Clone)]
struct Orders {
    send: mpsc::Sender<Order>,
    waiting: Arc<Waiting>,
}

impl Orders {
    fn send(&self, journal: u64, bytes: usize, task: Task) {
        self.waiting.add(bytes);
        let order = Order { journal, bytes, sent: Instant::now(), task };
        self.send.send(order).expect("the writer runs as long as anyone can send orders");
    }
}

/// The journal of one open document. No other window can recover it while this value exists.
///
/// Dropping it leaves the files for a later recovery. [`Journal::delete`] removes them.
pub struct Journal {
    id: u64,
    orders: Orders,
    status: Arc<Status>,
    /// Whether something was left out since the last whole document, because too much was waiting.
    has_gap: bool,
}

impl Journal {
    /// Adds a change. While the disk works, it survives a crash of superedit a moment later, and about a second later also a power cut.
    ///
    /// If it cannot be written, [`Journal::error`] says so, and recovery gives back the text as it was before this change. Later
    /// changes are then ignored until [`Journal::replace`] succeeds: replaying them without this one would produce a wrong text.
    ///
    /// Returns false if this change or an earlier one was left out, because it is larger than any whole text, or too much is waiting for
    /// the disk. Then the journal needs the whole text, as soon as there is room for it.
    pub fn append(&mut self, change: &Change) -> bool {
        let inserted = change.edits.iter().map(|edit| size_of::<Edit>() + edit.insert.len());
        let removed = change.removed.iter().map(|text| size_of::<String>() + text.len());
        let bytes = inserted.chain(removed).sum();
        self.has_gap |= bytes > MAX_BYTES; // No whole text is so large, so starting again takes less room and time.
        if !self.has_gap && self.has_room(bytes) {
            self.order_text(bytes, Task::Append(change.clone()));
        }
        !self.has_gap
    }

    /// Starts again from `document`, which holds the current text. Use it after a save that newer edits have overtaken, and when
    /// [`Journal::must_restart`] says so.
    ///
    /// If it cannot be written, the journal goes on as it was before. If there is no room for it, it is left out.
    pub fn replace<Stamp: Serialize + Send + 'static>(&mut self, document: Document<Stamp>) {
        let bytes = document.text.len();
        if self.has_room(bytes) {
            let line: FirstLine = Box::new(move || writer::line(&document));
            let has_gap = mem::take(&mut self.has_gap);
            self.order_text(bytes, Task::Replace { line, has_gap });
        }
    }

    /// Removes the journal, because the document is saved or the user gave up its changes.
    ///
    /// If that fails, or after a power cut in the next seconds, the document may be offered once more.
    pub fn delete(self) {
        self.order(Task::Delete);
    }

    /// Why a crash would lose text at the moment.
    pub fn error(&self) -> Option<String> {
        if self.has_gap || self.status.is_waiting() && self.orders.waiting.is_stuck() {
            return Some("the disk takes too long".into());
        }
        self.status.error()
    }

    /// Whether the journal has stopped, and needs the whole text to go on. False as long as an earlier order is still to be done.
    pub fn must_restart(&self) -> bool {
        !self.status.is_waiting() && (self.has_gap || self.status.error().is_some())
    }

    /// Whether so many bytes of text more can wait for the disk. If not, they count as left out, so do not even copy them.
    pub fn has_room(&mut self, bytes: usize) -> bool {
        let has_room = self.orders.waiting.bytes() + bytes + size_of::<Order>() <= MOST_WAITING;
        self.has_gap |= !has_room;
        has_room
    }

    fn order_text(&self, bytes: usize, task: Task) {
        self.status.add_one();
        // The order counts too, because it needs more memory than the letter that it brings.
        self.orders.send(self.id, bytes + size_of::<Order>(), task);
    }

    fn order(&self, task: Task) {
        self.orders.send(self.id, 0, task);
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        self.order(Task::LetGo);
    }
}

/// A number that nobody else has.
fn random_number() -> u64 {
    // The standard library gives each `RandomState` its own random keys, which makes this a random number.
    RandomState::new().hash_one(())
}
