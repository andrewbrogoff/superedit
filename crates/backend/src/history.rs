//! Records the local history of the open folder, and answers questions about it.
//!
//! The crate `git` has the store, see [`History`]. This file decides when to record: once the watcher sees every change in the folder,
//! then a few seconds after the last change, and at once after a save of ours. Otherwise another program could write over the saved
//! text first, and it would be lost.
//!
//! Each opened folder has a thread of its own. The first recording of a large folder can take half a minute, and neither saves nor Git
//! nor another folder wait for it. The end of the backend does not wait for it either: the thread then has nobody to talk to, and its
//! Git is killed with everything else that the backend has started.

use crate::files;
use ::git::History;
use protocol::{Event, Failure, HistoryRequest, Response, Stamp, ToUi, ToolState};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

/// How long a folder must be quiet before it is recorded, so that work in several steps leaves one version.
const PAUSE: Duration = Duration::from_secs(3);

/// How long a change can wait for that. An agent may never pause, and then leaves one version a minute.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// Above this many paths a recording checks the whole folder instead of keeping a growing list.
const MOST_PATHS: usize = 128;

/// Add a watcher batch or a save to the paths waiting for a recording. No paths, or too many, require a full check.
pub fn history_paths(mut pending: Vec<PathBuf>, more: impl ExactSizeIterator<Item = PathBuf>) -> Option<Vec<PathBuf>> {
    let room = MOST_PATHS.saturating_sub(pending.len());
    if !(1..=room).contains(&more.len()) {
        return None;
    }
    pending.extend(more);
    Some(pending)
}

/// What the thread is told.
pub enum Work {
    /// An empty list asks for a full check. A save does not wait for the folder to go quiet.
    Record { paths: Vec<PathBuf>, immediate: bool },
    /// Answer the request with this number.
    Answer(u64, HistoryRequest),
}

/// Keeps the recording going. When it is dropped, nothing new is recorded, and the thread ends after the last question.
pub type Handle = Arc<Sender<Work>>;

/// For whoever has something to tell the thread, but must not keep it going.
pub type Listener = Weak<Sender<Work>>;

/// Tells the thread something, if its folder is still the open one.
pub fn tell(listener: &Listener, work: Work) {
    if let Some(handle) = listener.upgrade() {
        // Sending fails only if the thread has crashed. The next question then ends the backend.
        let _ = handle.send(work);
    }
}

/// Starts to work for `folder`, which the user trusts. `state` is superedit's own folder. `send` goes to the interface, until the
/// backend ends.
pub fn start(state: PathBuf, folder: PathBuf, send: Weak<SyncSender<ToUi>>) -> Handle {
    let (sender, work) = mpsc::channel();
    let handle = Arc::new(sender);
    let recorder = Recorder { state, folder, history: None, changes: None, handle: Arc::downgrade(&handle), send };
    thread::spawn(move || recorder.run(&work));
    handle
}

struct Recorder {
    state: PathBuf,
    folder: PathBuf,
    /// `None` until it could be opened.
    history: Option<History>,
    /// Until the first successful recording, and after lost events, check everything.
    changes: Option<Vec<PathBuf>>,
    handle: Listener,
    send: Weak<SyncSender<ToUi>>,
}

impl Recorder {
    fn run(mut self, work: &Receiver<Work>) {
        // When to record, and until when more changes can put that off.
        let mut due: Option<(Instant, Instant)> = None;
        loop {
            let next = match due {
                Some((due, _)) => work.recv_timeout(due.saturating_duration_since(Instant::now())),
                None => work.recv().map_err(RecvTimeoutError::from),
            };
            let now = Instant::now();
            match next {
                Ok(Work::Record { paths, immediate }) => {
                    self.changes = self.changes.take().and_then(|pending| history_paths(pending, paths.into_iter()));
                    let latest = if immediate { now } else { due.map_or(now + LONGEST_WAIT, |(_, latest)| latest) };
                    due = Some((latest.min(now + PAUSE), latest));
                }
                Ok(Work::Answer(id, request)) => {
                    // Whoever asks right after a save finds it.
                    if due.take_if(|(due, _)| *due <= now).is_some() {
                        self.record();
                    }
                    let result = self.answer(request);
                    self.send(ToUi::Response { id, result });
                }
                Err(RecvTimeoutError::Timeout) => {
                    due = None;
                    self.record();
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Records the folder, and tells how that went.
    fn record(&mut self) {
        if !self.is_wanted() {
            return;
        }
        let mut result = self.try_to_record();
        if matches!(result, Err(Failure::Failed(_))) && self.is_wanted() {
            // The Git of a window that was killed can go on for a moment, and be in the way.
            result = self.try_to_record();
        }
        let state = match result {
            Ok(()) => ToolState::Ready,
            Err(Failure::Unsupported(hint)) => ToolState::Missing { hint },
            Err(Failure::Failed(last_error)) => ToolState::Stopped { last_error },
            Err(failure) => unreachable!("no recording fails with {failure:?}"),
        };
        if self.is_wanted() {
            self.send(ToUi::Event(Event::Tool { name: "local history".into(), state }));
        }
    }

    /// Whether this folder is still the open one, and the user still trusts it.
    fn is_wanted(&self) -> bool {
        self.handle.strong_count() > 0
    }

    fn try_to_record(&mut self) -> Result<(), Failure> {
        let changes = self.changes.take().unwrap_or_default();
        self.history()?.record_changes(&changes)?;
        self.changes = Some(Vec::new());
        Ok(())
    }

    fn answer(&mut self, request: HistoryRequest) -> Result<Response, Failure> {
        let history = self.history()?;
        match request {
            HistoryRequest::Versions { path } => history.versions(&path).map(Response::Versions),
            HistoryRequest::Deleted => history.deleted().map(Response::Versions),
            HistoryRequest::Read { at, path } => {
                let bytes = history.read(&at, &path)?;
                let stamp = Stamp::of(&bytes);
                Ok(Response::File { text: files::to_unicode(bytes)?, stamp })
            }
        }
    }

    fn history(&mut self) -> Result<&History, Failure> {
        match self.history {
            Some(ref history) => Ok(history),
            None => Ok(self.history.insert(History::open(&self.state, &self.folder)?)),
        }
    }

    fn send(&self, message: ToUi) {
        // There is nobody to send it to once the backend ends.
        if let Some(send) = self.send.upgrade() {
            let _ = send.send(message);
        }
    }
}
