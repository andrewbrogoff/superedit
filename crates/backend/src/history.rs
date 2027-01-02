//! Records the local history of the open folder, and answers questions about it.
//!
//! The crate `git` has the store, see [`History`]. This file decides when to record: once the watcher sees every change in the folder,
//! then a few seconds after the last change, and at once after a save of ours. Otherwise another program could write over the saved
//! text first, and it would be lost.
//!
//! Each opened folder has a thread of its own. The first recording of a large folder can take half a minute, and neither saves nor Git
//! nor another folder wait for it. The end of the backend does not wait for it either: the thread then has nobody to talk to, and its
//! Git is killed with everything else that the backend has started.

use crate::turns::Turn;
use crate::{files, names};
use ::git::History;
use protocol::{Event, Failure, HistoryRequest, RealPlace, Response, Stamp, ToUi, ToolState};
use std::path::{Path, PathBuf};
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
    /// Answer the request with this number. One that writes a file takes its turn, and the questions after it wait too.
    Answer(u64, HistoryRequest, Option<Turn>),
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
                Ok(Work::Answer(id, request, turn)) => {
                    // Whoever asks right after a save finds it.
                    if due.take_if(|(due, _)| *due <= now).is_some() {
                        self.record();
                    }
                    let changes = matches!(request, HistoryRequest::LeaveOut { .. } | HistoryRequest::Clear { .. });
                    turn.iter().for_each(|turn| turn.wait(|| false));
                    let result = self.answer(request);
                    drop(turn);
                    self.send(ToUi::Response { id, result });
                    if changes {
                        // The next question finds the folder as it is kept from now on.
                        due = Some((now, now));
                    }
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
        let handle = self.handle.clone();
        self.history()?.record_changes(&changes, &|| handle.strong_count() > 0)?;
        self.changes = Some(Vec::new());
        Ok(())
    }

    fn answer(&mut self, request: HistoryRequest) -> Result<Response, Failure> {
        if let HistoryRequest::Keep { path, .. } = &request {
            self.changes = self.changes.take().and_then(|pending| history_paths(pending, [path.into()].into_iter()));
            self.record();
        }
        let history = self.history()?;
        match request {
            HistoryRequest::Keep { path, stamp } => {
                // Without a list, such as of a file above the open folder, the reason comes below.
                let last = history.versions(&path, None).unwrap_or_default().into_iter().next();
                let last = last.map(|version| history.read(&version.at, &path)).transpose()?;
                let place = RealPlace::of(Path::new(&path)).map_err(|error| files::failed(&path, error))?;
                let Some(last) = last.filter(|last| Stamp::of_file(&place, last) == stamp) else {
                    if files::read_with_stamp(Path::new(&path)).is_ok_and(|(_, now)| now != stamp) {
                        return Err(Failure::Stale);
                    }
                    let reason = history.why_not(&path);
                    return Err(Failure::Unsupported(
                        reason.unwrap_or("The local history could not record it.".into()),
                    ));
                };
                // The list would name it, but the window could not show it.
                files::to_unicode(last).map(|_| Response::Done)
            }
            HistoryRequest::Versions { path, text } => {
                let versions = history.versions(&path, text.as_deref());
                // Without a list, the user reads why there is none, and not what Git says about a file that it cannot list.
                let is_listed = versions.as_ref().is_ok_and(|versions| !versions.is_empty());
                match (!is_listed).then(|| history.why_not(&path)).flatten() {
                    Some(reason) => Err(Failure::Unsupported(reason)),
                    None => versions.map(Response::Versions),
                }
            }
            HistoryRequest::Deleted => history.deleted().map(Response::Versions),
            HistoryRequest::Read { at, path } => {
                // A window may still show the list from before the link. What it put back from there, a save would write into
                // the file behind the link. This is the one way to a version, so nothing of the old list can be compared.
                // With no file behind the link there is nothing to save into: the file is gone, and its last text may be seen.
                if history.is_behind_a_link(&path) && Path::new(&path).exists() {
                    let reason = "a link leads to its file by now, and the file behind a link has other versions";
                    return Err(Failure::Unsupported(reason.into()));
                }
                let bytes = history.read(&at, &path)?;
                let stamp = Stamp::of(&bytes);
                Ok(Response::File { text: files::to_unicode(bytes)?, stamp, through_link: false })
            }
            HistoryRequest::PutBack { at, path } => {
                let (file, content, may_run) = history.gone(&at, &path)?;
                let rights = if may_run { names::Rights::PrivateProgram } else { names::Rights::Private };
                names::create_whole(history.root(), &file, content.as_slice(), rights)
                    .map(|()| Response::Done)
                    .map_err(|error| names::not_made(&file, &error))
            }
            HistoryRequest::LeaveOut { path, leave } => history.leave_out(&path, leave).map(|()| Response::Done),
            HistoryRequest::Clear { leaving_out } => {
                leaving_out.map_or(Ok(()), |path| history.leave_out(&path, true))?;
                history.clear().map(|()| Response::Done)
            }
            HistoryRequest::Kept => Ok(Response::Kept { bytes: history.size()?, left_out: history.left_out()? }),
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
