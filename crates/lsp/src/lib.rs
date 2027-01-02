//! Talks to one language server, and turns what it says into superedit's own messages.
//!
//! The backend starts a [`Client`] for each server in use and passes on what happens in the editor.
//! Answers and news come back through the channel that was given to [`Client::start`].
//!
//! - `session` is the heart: it decides what to ask, when, and what to do with each answer.
//! - `server` knows what differs between the six servers.
//! - `process` runs the server's program and its pipes.
//! - `change` moves what a tool found in the saved text to where that is now.
//! - `fixes` chooses what a server can do about a problem.
//! - [`answer`] checks every place an answer names. [`address`] turns paths into the addresses servers use.
//!
//! # What the backend must do
//!
//! 1. **Give paths without links**, for the folder and for each file. Some servers answer with the real path,
//!    and then an open document would be taken for a different file.
//! 2. **Start servers with the right arguments:** `ty server`, `ruff server`, `tsc --lsp --stdio`, `rust-analyzer`,
//!    `clangd --background-index --rename-file-limit=0 --limit-references=0` and `zls`. Without the limits of 0, clangd refuses
//!    renames in many files, and names only 1,000 uses without a word. ZLS needs Zig on PATH or in `zig_exe_path` in the first
//!    message. Without it a rename may miss files and comes with a warning.
//! 3. **Report changes on disk at once** with [`Client::changed_on_disk`], including new and deleted files.
//! 4. **Before each rename, ask [`Client::must_restart_before_rename`].** clangd and ZLS lose track of changed and closed files,
//!    but a new server reads them all. Before [`LanguageAsk::Uses`] it is enough to do that if there were such files.
//!    The backend keeps the newest snapshot of each open document for this:
//!
//!    ```ignore
//!    if client.must_restart_before_rename() {
//!        client.stop();
//!        client = Client::start("clangd", &command, &folder, &variables, None, send.clone(), false)?;
//!        for snapshot in open_documents.values() {
//!            client.sync(snapshot);
//!        }
//!    }
//!    client.request(id, at, LanguageAsk::Rename { name });
//!    ```
//!
//! 5. **Replace a client whose server ended**, if it should run again. `Tool` with `Stopped` announces the end,
//!    and the old client answers every question with the reason.
//! 6. **Always keep reading what comes through the channel**, also during [`Client::stop`]. If it is full, the session waits,
//!    and then so do `sync`, `stop` and all other calls.

pub mod address;
pub mod answer;
mod change;
mod fixes;
mod message;
mod process;
mod server;
mod session;

use process::Process;
use protocol::{Failure, LanguageAsk, Place, Snapshot, ToUi, ToolCommand, Variables};
use server::Server;
use session::{Input, Session};
use std::path::Path;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::{self, JoinHandle};

/// How the note begins that ends a rename's warning if the project covers only a part of the open folder. It comes with every
/// rename there, also if nothing was missed. So the backend shows it only once.
pub const NOTE_ABOUT_OTHER_PARTS: &str = "Files outside ";

/// How many inputs may wait for the session. More than a few pile up only if the interface reads nothing.
const QUEUE: usize = 64;

/// A running language server.
///
/// No call waits for the server, except [`stop`](Self::stop). Dropping the client does the same as `stop`.
pub struct Client {
    server: Server,
    inputs: SyncSender<Input>,
    session: Option<JoinHandle<()>>,
}

impl Client {
    /// Starts the server `name` for the folder `root`, with these variables. Its answers and news go to `send`.
    ///
    /// The name is given, because the program can be another one that only starts the server, as in `uv run ty server`.
    ///
    /// The first message carries `options` as `initializationOptions` when provided.
    /// An agent waits through slow starts and needs a report tied to its exact snapshot.
    /// The failure is `Unsupported` if the program itself is at fault, so that it may help to install it again.
    pub fn start(
        name: &str,
        command: &ToolCommand,
        root: &Path,
        variables: &Variables,
        options: Option<serde_json::Value>,
        send: SyncSender<ToUi>,
        agent: bool,
    ) -> Result<Self, Failure> {
        let program = &command.program;
        let server = Server::from_name(name)
            .ok_or_else(|| Failure::Failed(format!("superedit does not know the language server {name}.")))?;
        let not_a_folder = || Failure::Failed(format!("{} is not a folder that can be opened.", root.display()));
        let address =
            root.to_str().and_then(|root| address::from_path(root, address::HERE)).ok_or_else(not_a_folder)?;
        let real_root = root.canonicalize().map_err(|_| not_a_folder())?;

        let (inputs, received) = sync_channel(QUEUE);
        let process = Process::start(command, root, variables, &inputs)
            .map_err(|error| Failure::Unsupported(format!("{program} could not be started: {error}")))?;
        let session = Session::new(server, real_root, process, send, received, agent);
        Ok(Self { server, inputs, session: Some(thread::spawn(move || session.run(&address, options))) })
    }

    /// Whether this server must be stopped and started again before a rename. The crate's opening note shows how.
    pub fn must_restart_before_rename(&self) -> bool {
        self.server.loses_track_of_files()
    }

    /// Passes on the newest text of a document. The first time, this opens it.
    pub fn sync(&self, snapshot: &Snapshot) {
        self.pass_on(Input::Sync(snapshot.clone()));
    }

    /// Says that a document was written to disk. Some servers look for more problems then.
    pub fn saved(&self, path: &str) {
        self.pass_on(Input::Saved(path.to_owned()));
    }

    /// Says that files were changed, created or deleted on disk, by us or by another program.
    pub fn changed_on_disk(&self, paths: &[String]) {
        self.pass_on(Input::ChangedOnDisk(paths.to_vec()));
    }

    /// Says that a document's tab was closed.
    pub fn close(&self, path: &str) {
        self.pass_on(Input::Close(path.to_owned()));
    }

    /// Asks about a place in a document. Exactly one answer with this `id` follows, whatever happens to the server.
    pub fn request(&self, id: u64, at: Place, ask: LanguageAsk) {
        self.pass_on(Input::Request { id, at, ask });
    }

    /// Answers this question with `Stale` if it is still open, and tells the server that nobody waits for its answer.
    pub fn cancel(&self, id: u64) {
        self.pass_on(Input::Cancel(id));
    }

    /// Stops the server and waits until it is gone. That takes two seconds if the server does not cooperate,
    /// and for ever if nobody reads the channel meanwhile.
    pub fn stop(self) {}

    fn pass_on(&self, input: Input) {
        // The session ends only when this client does.
        let _ = self.inputs.send(input);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.pass_on(Input::Stop);
        if let Some(session) = self.session.take() {
            let _ = session.join();
        }
    }
}
