//! The queue of messages waiting to be sent to the backend.
//!
//! The interface adds messages and never waits. A writer thread takes them out and writes them to the pipe, which may be slow.
//! Without this queue, a stuck backend would freeze typing. Without dropping replaced text, it would fill the memory:
//! each [`Snapshot`](crate::Snapshot) holds a whole document.

use crate::ToBackend;
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard};

/// A first-in, first-out queue of [`ToBackend`] messages that keeps only the newest text of each document.
#[derive(Default)]
pub struct Outbox {
    queue: Mutex<Queue>,
    /// Wakes the writer thread when the queue changes.
    changed: Condvar,
}

#[derive(Default)]
struct Queue {
    messages: VecDeque<ToBackend>,
    closed: bool,
}

impl Outbox {
    /// Makes an empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a message without waiting. After [`close`](Self::close) it does nothing.
    ///
    /// A `Sync` takes the place of an unsent `Sync` for the same document. It never does so across a `Request` or a `Close`,
    /// because the request may be about the older text: "sync, rename, sync" must give the rename the first text.
    pub fn push(&self, message: ToBackend) {
        let mut queue = self.lock();
        if queue.closed {
            return;
        }
        match replaceable(&mut queue.messages, &message) {
            Some(older) => *older = message,
            None => queue.messages.push_back(message),
        }
        self.changed.notify_one();
    }

    /// Waits for the next message to send. Returns `None` once the queue is closed.
    pub fn next(&self) -> Option<ToBackend> {
        let mut queue = self.lock();
        loop {
            if queue.closed {
                return None;
            }
            if let Some(message) = queue.messages.pop_front() {
                return Some(message);
            }
            queue = self.changed.wait(queue).expect(NEVER_POISONED);
        }
    }

    /// Drops everything unsent and ends the writer thread. Called when the backend is gone, so nobody could read it.
    pub fn close(&self) {
        let mut queue = self.lock();
        queue.closed = true;
        queue.messages.clear();
        self.changed.notify_all();
    }

    /// Whether [`close`](Self::close) was called.
    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().expect(NEVER_POISONED)
    }
}

/// A lock is poisoned when a thread panics while holding it. Nothing in this file can panic while it does.
const NEVER_POISONED: &str = "no code panics while holding the outbox lock";

/// Finds the unsent text that `message` makes useless, if there is any.
fn replaceable<'a>(messages: &'a mut VecDeque<ToBackend>, message: &ToBackend) -> Option<&'a mut ToBackend> {
    let ToBackend::Sync(newer) = message else { return None };
    messages
        .iter_mut()
        .rev()
        .take_while(|unsent| matches!(unsent, ToBackend::Sync(_)))
        .find(|unsent| matches!(unsent, ToBackend::Sync(older) if older.path == newer.path))
}
