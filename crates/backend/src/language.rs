//! Answers questions about code. The language panel will connect the `lsp` crate here; until then the answer says that it is missing.
//!
//! Language servers must hear about everything that happens to files, so this is where the other parts of the backend report it.

use protocol::{Failure, Outbox, Request, ToBackend, ToUi};
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::thread;

/// The language servers of the open folder.
pub struct Language {
    /// Messages for the thread of this file. An [`Outbox`] keeps only the newest text of each document,
    /// so a stuck server does not pile up copies.
    inbox: Outbox,
    send: SyncSender<ToUi>,
}

impl Language {
    /// Starts the thread that answers. It ends after [`stop`](Self::stop).
    pub fn start(send: SyncSender<ToUi>) -> Arc<Self> {
        let language = Arc::new(Self { inbox: Outbox::new(), send });
        let worker = Arc::clone(&language);
        thread::spawn(move || worker.run());
        language
    }

    /// Passes on a text, a closed document, an opened folder or a question. It never waits.
    ///
    /// Questions come only for a folder the user trusts. The rest comes for every folder, and must not start a server for an
    /// untrusted one.
    pub fn give(&self, message: ToBackend) {
        self.inbox.push(message);
    }

    /// Our own save changed this file.
    pub fn saved(&self, _path: &str) {}

    /// These files in the open folder are new, changed or gone.
    pub fn changed_on_disk(&self, _paths: &[String]) {}

    /// Files changed and nobody knows which, so what the servers know can no longer be trusted.
    pub fn changes_were_lost(&self) {}

    /// Ends the thread. Questions that still wait are dropped, because nobody is left to read the answers.
    pub fn stop(&self) {
        self.inbox.close();
    }

    fn run(&self) {
        while let Some(message) = self.inbox.next() {
            if let ToBackend::Request { id, body: Request::Language { .. } } = message {
                let failure = Failure::Unsupported("superedit cannot use language servers yet".into());
                let _ = self.send.send(ToUi::Response { id, result: Err(failure) });
            }
        }
    }
}
