//! The interface's side of the conversation with the backend: what was asked, what came back, and what to do when the backend ends.
//!
//! The backend never holds the only copy of anything. So when it ends, a new one is started and told everything again: the
//! folder, the texts, and the saves that were not answered. The user can type on all the time.

use crate::Link;
use crate::debugger::DebugAsk;
use crate::document::explain;
use crate::keys::StopDebugging;
use crate::popup::Content;
use crate::terminal::End;
use crate::tools::Awaited;
use crate::workspace::Workspace;
use futures::{FutureExt, StreamExt, channel::oneshot};
use gpui::{Context, EntityId, Task, Window};
use protocol::{Event, Failure, Outbox, Request, Response, ToBackend, ToUi};
use std::{
    collections::HashMap,
    io, mem,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// A backend that ends is started again, but at most `MOST_RESTARTS` times within `RESTART_PERIOD`.
const MOST_RESTARTS: usize = 5;
const RESTART_PERIOD: Duration = Duration::from_secs(60);

/// How long a backend that the user no longer trusts may take for its last answers. A hook gets five seconds to end, and its output one.
const LAST_ANSWERS: Duration = Duration::from_secs(7);

/// How long the messages of the backend may keep the window busy at a time, and for how long it then has time for everything else.
const LONGEST_WORK: Duration = Duration::from_millis(4);
const SHORT_PAUSE: Duration = Duration::from_millis(1);

/// The connection to the backend.
pub(crate) struct Backend {
    /// The next window in the same place starts its backends the same way, see `folders.rs`.
    pub connect: Rc<dyn Fn() -> io::Result<Link>>,
    /// `None` while there is no backend.
    pub outbox: Option<Arc<Outbox>>,
    /// Takes in what the backend says.
    listening: Task<()>,
    /// The requests that were not answered yet, by their number.
    pub(crate) asked: HashMap<u64, Asked>,
    /// A command-line request can share a read with the debugger or a tab from the last session.
    pub(crate) requested_carets: HashMap<String, text::Point>,
    last_id: u64,
    /// What was asked up to this number went to an earlier backend. One that the user no longer trusts may still answer it.
    last_before: u64,
    /// When it was started again lately.
    restarts: Vec<Instant>,
    /// Why the last start failed.
    pub start_error: Option<String>,
}

impl Backend {
    pub fn new(connect: Rc<dyn Fn() -> io::Result<Link>>) -> Self {
        Self {
            connect,
            outbox: None,
            listening: Task::ready(()),
            asked: HashMap::new(),
            requested_carets: HashMap::new(),
            last_id: 0,
            last_before: 0,
            restarts: Vec::new(),
            start_error: None,
        }
    }

    fn is_current(&self, outbox: &Arc<Outbox>) -> bool {
        self.outbox.as_ref().is_some_and(|current| Arc::ptr_eq(current, outbox))
    }

    /// A pending read can open a tab before the backend reaches a rename.
    pub fn opening_paths(&self) -> impl Iterator<Item = &str> {
        self.asked.values().filter_map(Asked::opening_path)
    }

    pub fn is_opening_inside(&self, folder: &str) -> bool {
        self.opening_paths().any(|path| std::path::Path::new(path).starts_with(folder))
    }

    /// Takes back every such read, so that its answer changes nothing.
    pub fn take_opening_inside(&mut self, folder: &str) -> Vec<(u64, Asked)> {
        let is_inside = |path: &str| std::path::Path::new(path).starts_with(folder);
        self.asked.extract_if(|_, asked| asked.opening_path().is_some_and(is_inside)).collect()
    }

    /// A tab can be discarded before its last save finishes, or still be waiting for its file to be created.
    pub fn is_writing_inside(&self, folder: &str) -> bool {
        self.asked.values().any(|asked| {
            matches!(asked, Asked::Save { path, .. } | Asked::Create { path, folder: false, .. } | Asked::CheckJavaScript { path }
                if std::path::Path::new(path).starts_with(folder))
        })
    }

    /// Whether a file is still being read that has breakpoints and no tab.
    pub fn is_reading_closed(&self) -> bool {
        self.asked.values().any(|asked| matches!(asked, Asked::Closed { .. }))
    }
}

/// What a request was for.
pub(crate) enum Asked {
    OpenFolder,
    /// The entries of a folder, for the tree.
    List {
        path: String,
    },
    /// What Git ignores in a folder.
    Ignored {
        path: String,
    },
    /// A file for a new tab.
    Open {
        path: String,
    },
    /// The file of a tab that was open the last time.
    Tab {
        path: String,
    },
    /// The file of an open document, because it may have changed.
    Look {
        id: EntityId,
        path: String,
        /// How many saves of the document were sent before this.
        saves: u64,
    },
    /// All files of the open folder.
    Files,
    /// The tools of a language.
    Environment,
    Save {
        id: EntityId,
        path: String,
    },
    Create {
        path: String,
        folder: bool,
        acts: u64,
        input: crate::file_commands::Input,
    },
    CheckJavaScript {
        path: String,
    },
    Move,
    CheckMove,
    /// A file without a tab that has breakpoints, because it may have changed.
    Closed {
        path: String,
    },
    Debug(DebugAsk),
    Terminal,
    /// A commit, a switch of the branch, something over the network, or undoing a file.
    GitWork(oneshot::Sender<Result<Response, Failure>>),
    /// Something that a single task waits for.
    Once(oneshot::Sender<Result<Response, Failure>>),
    /// The same for the user, who can see what takes so long.
    Awaited(Awaited),
}

impl Asked {
    /// Only reads that can supply the text of a new tab. Creating a file asks for such a read afterwards.
    fn opening_path(&self) -> Option<&str> {
        match self {
            Self::Open { path } | Self::Tab { path } | Self::Debug(DebugAsk::Source { path, .. }) => Some(path),
            Self::OpenFolder
            | Self::List { .. }
            | Self::Ignored { .. }
            | Self::Look { .. }
            | Self::Files
            | Self::Environment
            | Self::Save { .. }
            | Self::Create { .. }
            | Self::CheckJavaScript { .. }
            | Self::Move
            | Self::CheckMove
            | Self::Closed { .. }
            | Self::Terminal
            | Self::GitWork(_)
            | Self::Debug(
                DebugAsk::Launch { .. }
                | DebugAsk::Breakpoints { .. }
                | DebugAsk::Step { .. }
                | DebugAsk::Stack { .. }
                | DebugAsk::Inside { .. }
                | DebugAsk::Expression { .. }
                | DebugAsk::Value { .. }
                | DebugAsk::Stop,
            )
            | Self::Once(_)
            | Self::Awaited(_) => None,
        }
    }
}

impl Workspace {
    /// A second answer could bring back a tab the user has already closed.
    pub(crate) fn read_for_tab(&mut self, path: String, cx: &mut Context<Self>) {
        let opening = self.backend.asked.values_mut().find(|asked| asked.opening_path() == Some(&path));
        match opening {
            // Even if the program runs on, the user still gets the tab.
            Some(Asked::Debug(DebugAsk::Source { also_open, .. })) => *also_open = true,
            // The user wants it in front now, and wants to hear if it cannot be opened.
            Some(tab @ Asked::Tab { .. }) => *tab = Asked::Open { path },
            Some(_) => (),
            None => {
                self.ask(Request::ReadFile { path: path.clone() }, Asked::Open { path }, cx);
            }
        }
    }

    /// Sends a request, and returns its number if there is a backend. Its answer will arrive in [`Workspace::answered`].
    pub(crate) fn ask(&mut self, body: Request, asked: Asked, cx: &mut Context<Self>) -> Option<u64> {
        let Some(outbox) = &self.backend.outbox else {
            self.has_no_answer(asked, cx);
            return None;
        };
        self.backend.last_id += 1;
        let id = self.backend.last_id;
        self.backend.asked.insert(id, asked);
        outbox.push(ToBackend::Request { id, body });
        Some(id)
    }

    /// Sends a request, and returns its answer once it is there. This is for whoever can go on with nothing else before that.
    pub(crate) fn request(
        &mut self,
        body: Request,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Result<Response, Failure>> + use<> {
        self.request_as(Asked::Once, body, cx)
    }

    /// The same for work of Git that changes something. Its answer still counts if the user takes their trust back.
    pub(crate) fn request_work(
        &mut self,
        body: Request,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Result<Response, Failure>> + use<> {
        self.request_as(Asked::GitWork, body, cx)
    }

    fn request_as(
        &mut self,
        asked: fn(oneshot::Sender<Result<Response, Failure>>) -> Asked,
        body: Request,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Result<Response, Failure>> + use<> {
        let (send, receive) = oneshot::channel();
        self.ask(body, asked(send), cx);
        async { receive.await.unwrap_or_else(|_| Err(Failure::Failed("the backend ended".into()))) }
    }

    /// Starts a backend and tells it all it needs to know.
    pub(crate) fn start_backend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backend.last_before = self.backend.last_id;
        let Link { outbox, mut receive } = match (self.backend.connect)() {
            Ok(link) => link,
            Err(error) => {
                self.backend.start_error = Some(error.to_string());
                return self.backend_ended(window, cx);
            }
        };
        self.backend.start_error = None;
        self.backend.outbox = Some(outbox.clone());
        self.backend.listening = cx.spawn_in(window, async move |workspace, cx| {
            let executor = cx.background_executor().clone();
            let mut busy_since = executor.now();
            loop {
                let mut message = receive.next().now_or_never();
                if message.is_none() {
                    message = Some(receive.next().await);
                    busy_since = executor.now();
                }
                let Some(Some(message)) = message else { break };
                let receive = |workspace: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    // Of a backend from before the user took their trust back, only the last answers count, and which file it moves.
                    let is_last = matches!(message, ToUi::Response { .. } | ToUi::Event(Event::Moving { .. }));
                    if is_last || workspace.backend.is_current(&outbox) {
                        workspace.receive(message, window, cx);
                    }
                };
                if workspace.update_in(cx, receive).is_err() {
                    return; // The window was closed.
                }
                // A program that prints without end would keep the window from drawing and from hearing the user.
                if executor.now().duration_since(busy_since) > LONGEST_WORK {
                    executor.timer(SHORT_PAUSE).await;
                    busy_since = executor.now();
                }
            }
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                // Otherwise another one has taken its place, or the folder was let go and this view only waits for its own end.
                if workspace.backend.is_current(&outbox) {
                    workspace.backend_ended(window, cx);
                }
            });
        });

        self.tell_folder(cx);
        let mut saves = Vec::new();
        for editor in &self.editors {
            editor.update(cx, |editor, _| editor.document.synced = None);
            let id = editor.entity_id();
            let is_under_way = |asked: &Asked| matches!(asked, Asked::Save { id: saved, .. } if *saved == id);
            // The backend before this one may still be at it.
            if let Some(save) = &editor.read(cx).document.saving
                && !self.backend.asked.values().any(is_under_way)
            {
                saves.push((editor.clone(), save.request()));
            }
        }
        self.sync_now(cx);
        for (editor, request) in saves {
            self.send_save(&editor, request, cx);
        }
        if !self.backend.asked.values().any(|asked| matches!(asked, Asked::Move)) {
            self.check_move(window, cx);
        }
        // Before it answers `OpenFolder`, it goes through the whole project. That can take seconds, and the tree must not wait.
        self.list_folders(cx);
        self.list_files(cx);
        self.read_tabs(cx);
        cx.notify();
    }

    /// Says which folder is open, and whether tools may run its code.
    pub(crate) fn tell_folder(&mut self, cx: &mut Context<Self>) {
        self.environments.found.clear();
        // A folder of ours whose name is not Unicode cannot be told. Then there is no local history.
        let history = self.state_dir.to_str().map(String::from);
        let (path, chosen) = (self.tree.root.clone(), self.environments.chosen.clone().into_iter().collect());
        let request = Request::OpenFolder { path, trusted: self.trusted == Some(true), chosen, history };
        self.ask(request, Asked::OpenFolder, cx);
        self.git_changed(cx);
        cx.notify();
    }

    /// Must be called when the user no longer trusts the open folder. Everything that runs for it ends, and the window looks as if it had
    /// never been trusted.
    ///
    /// A new backend takes the place of the old one, which ends with all that it has started, whatever that hangs in. So nothing that was
    /// asked under trust can still open or start anything. The old one only finishes what it is writing, or two backends could write the
    /// same file, and says what became of a commit.
    pub(crate) fn end_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = window.focused(cx);
        let is_typing = self.commit.message.read(cx).focus.is_focused(window)
            || self.popup.as_ref().is_some_and(|popup| matches!(popup.content, Content::NewName { .. }));
        self.stop_debugging(&StopDebugging, window, cx);
        self.debugger_is_gone(cx);
        let reason = "This ended, because you no longer trust the folder";
        self.terminals_are_gone(&End::Exited { code: None, reason: reason.into() });
        self.tools.clear();
        self.forget_problems(cx);
        self.forget_git(window, cx);
        self.popup = None;
        self.show_folders(cx); // An open list still offers to stop trusting.
        if is_typing || window.focused(cx) != before {
            window.focus(&self.aside, cx); // Or the next keys would change a file.
        }
        cx.notify();
        let Some(old) = self.backend.outbox.take() else { return }; // The next one is told the truth.

        let is_last = |_: &u64, asked: &mut Asked| {
            matches!(asked, Asked::Save { .. } | Asked::Create { .. } | Asked::CheckJavaScript { .. })
                || matches!(asked, Asked::Move | Asked::GitWork(_))
        };
        let last: HashMap<_, _> = self.backend.asked.extract_if(is_last).collect();
        let others = mem::replace(&mut self.backend.asked, last);
        let waiting: Vec<_> = self.backend.asked.keys().copied().collect();
        // It stops its tools at once, also if a slow disk holds up the last answers.
        let path = self.tree.root.clone();
        for body in [
            Request::StopGit,
            Request::StopRemote,
            Request::OpenFolder { path, trusted: false, chosen: Vec::new(), history: None },
        ] {
            self.backend.last_id += 1;
            old.push(ToBackend::Request { id: self.backend.last_id, body });
        }
        let listening = mem::replace(&mut self.backend.listening, Task::ready(()));
        self.end_backend(old, listening, waiting, window, cx);

        let mut opening = Vec::new();
        for asked in others.into_values() {
            match asked {
                // Reading a file needs no trust.
                Asked::Open { path } | Asked::Debug(DebugAsk::Source { path, also_open: true, .. }) => {
                    opening.push(path)
                }
                Asked::Once(send) => drop(send.send(Err(Failure::Untrusted))),
                Asked::Awaited(question) => question.answer(Err(Failure::Untrusted)),
                asked => self.has_no_answer(asked, cx),
            }
        }
        self.start_backend(window, cx);
        opening.into_iter().for_each(|path| self.read_for_tab(path, cx));
        self.search_files(window, cx);
        self.search_again(cx);
    }

    /// Lets a backend go once it has answered these requests, and asks the new one for what it has not answered.
    fn end_backend(
        &mut self,
        old: Arc<Outbox>,
        listening: Task<()>,
        waiting: Vec<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let end = cx.background_executor().now() + LAST_ANSWERS;
        cx.spawn_in(window, async move |workspace, cx| {
            let is_waiting = |workspace: &mut Self, _: &mut Context<Self>| {
                waiting.iter().any(|id| workspace.backend.asked.contains_key(id))
            };
            while workspace.update(cx, is_waiting).unwrap_or(false) && cx.background_executor().now() < end {
                cx.background_executor().timer(Duration::from_millis(20)).await;
            }
            old.close();
            listening.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                for asked in waiting.iter().filter_map(|id| workspace.backend.asked.remove(id)).collect::<Vec<_>>() {
                    match asked {
                        Asked::Save { id, .. } => {
                            let Some(editor) = workspace.find(id) else { continue };
                            let save = editor.read(cx).document.saving.as_ref().map(|save| save.request());
                            save.into_iter().for_each(|request| workspace.send_save(&editor, request, cx));
                        }
                        Asked::Move => workspace.check_move(window, cx),
                        asked => workspace.has_no_answer(asked, cx),
                    }
                }
            });
        })
        .detach();
    }

    /// Starts the backend again, unless that has just been done too often.
    fn backend_ended(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(outbox) = self.backend.outbox.take() {
            outbox.close();
        }
        let first = self.backend.last_before + 1;
        for (_, asked) in self.backend.asked.extract_if(|id, _| *id >= first).collect::<Vec<_>>() {
            self.has_no_answer(asked, cx);
        }
        self.debugger_is_gone(cx);
        self.terminals_are_gone(&End::BackendLost);
        self.tools.clear();
        self.forget_problems(cx); // The tools that found them ended too, and the next ones do not know what to take back.
        let now = cx.background_executor().now();
        self.backend.restarts.retain(|start| now.duration_since(*start) < RESTART_PERIOD);
        if self.backend.restarts.len() < MOST_RESTARTS {
            self.backend.restarts.push(now);
            self.start_backend(window, cx);
        }
        self.search_files(window, cx); // An open box says what became of the list.
        cx.notify();
    }

    /// The user pressed the Restart button.
    pub(crate) fn restart_backend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backend.restarts.clear();
        self.start_backend(window, cx);
    }

    /// There is no backend to answer. Everything but the opening of a file is asked again when there is one.
    fn has_no_answer(&mut self, asked: Asked, cx: &mut Context<Self>) {
        match asked {
            Asked::Open { path } | Asked::Debug(DebugAsk::Source { path, also_open: true, .. }) => {
                self.backend.requested_carets.remove(&path);
                self.tell(format!("{path} was not opened, because the backend ended"), cx)
            }
            Asked::Look { id, .. } => {
                if let Some(editor) = self.find(id) {
                    editor.update(cx, |editor, _| editor.document.reading = false);
                }
            }
            Asked::Create { path, .. } | Asked::CheckJavaScript { path } => {
                self.tell(format!("The backend ended. Check whether {path} was created."), cx)
            }
            Asked::Move | Asked::CheckMove => (), // Checked when the next backend starts.
            Asked::Files => self.no_files_come(),
            Asked::Awaited(question) => question.answer(Err(Failure::Failed("the backend ended".into()))),
            Asked::Debug(DebugAsk::Launch { run }) => {
                self.launch_was_answered(run, Err(Failure::Failed("the backend ended".into())), cx);
            }
            Asked::Debug(_)
            | Asked::Environment
            | Asked::OpenFolder
            | Asked::List { .. }
            | Asked::Ignored { .. }
            | Asked::Save { .. }
            | Asked::Closed { .. }
            | Asked::Tab { .. }
            | Asked::Terminal
            | Asked::GitWork(_)
            | Asked::Once(_) => {}
        }
    }

    fn receive(&mut self, message: ToUi, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            ToUi::Response { id, result } => {
                if let Some(asked) = self.backend.asked.remove(&id) {
                    self.answered(id, asked, result, window, cx);
                }
            }
            ToUi::Event(Event::FileChanged { path, stamp }) => {
                self.look_at_tests(&path, stamp, cx);
                self.look_at_rules(&path, cx);
                self.look_at_indentation(&path, cx);
                self.file_changed(&path, stamp, cx);
            }
            ToUi::Event(Event::DirChanged { path }) => self.folder_changed(path, cx),
            ToUi::Event(Event::ChangesMissed) => {
                self.test_watcher_gap(cx);
                self.look_at_everything(cx);
                self.search_missed_changes(cx);
            }
            ToUi::Event(Event::Tool { name, state }) => self.tool_changed(name, state, cx),
            ToUi::Event(Event::Diagnostics { tool, path, version, items, unchecked_types }) => {
                self.problems_were_found(tool, path, version, items, unchecked_types, cx);
            }
            ToUi::Event(Event::Paths { id, paths }) => self.files_came(id, paths),
            ToUi::Event(Event::Found { id, files }) => self.lines_were_found(id, files, cx),
            ToUi::Event(Event::Moving { id, identity }) => self.moving(id, identity),
            ToUi::Event(Event::GitChanged) => self.git_changed(cx),
            ToUi::Event(Event::TerminalOutput { id, bytes }) => self.terminal_has_printed(id, bytes),
            ToUi::Event(Event::InputRefused { id }) => self.input_was_refused(id, cx),
            ToUi::Event(Event::TerminalEnded { id, code, reason }) => {
                self.terminal_has_ended(id, End::Exited { code, reason }, cx);
            }
            ToUi::Event(event) => self.debugger_said(event, window, cx),
        }
    }

    pub(crate) fn answered(
        &mut self,
        id: u64,
        asked: Asked,
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match asked {
            Asked::OpenFolder => {
                if let Err(failure) = result {
                    self.tell(format!("Changes by other programs will not be noticed: {}", explain(failure)), cx);
                }
                // Changes are reported from now on. What happened before may have been missed.
                self.test_watcher_gap(cx);
                self.look_at_everything(cx);
            }
            Asked::Move => self.moved(result, false, window, cx),
            Asked::CheckMove => self.moved(result, true, window, cx),
            Asked::CheckJavaScript { path } => {
                match result {
                    Ok(_) => self.read_for_tab(path, cx),
                    Err(error) => self.tell(format!("{path} was not created: {}", explain(error)), cx),
                }
                self.try_move(cx);
            }
            Asked::Create { path, folder, acts, input } => {
                match result {
                    Ok(_) => {
                        if self.acts == acts {
                            self.show_entry(&path, cx);
                            if !folder {
                                self.open_file(path, None, window, cx);
                            }
                        } else if !folder && !self.reserved(&path) && self.position(&path, cx).is_none() {
                            self.read_for_tab(path, cx);
                        }
                    }
                    Err(error) => self.retry_name(input, acts, error, window, cx),
                }
                self.try_move(cx);
            }
            Asked::List { path } => self.folder_was_listed(path, result, window, cx),
            Asked::Ignored { path } => self.rules_were_read(path, result, cx),
            Asked::Open { path } => self.show_file(path, result, window, cx),
            Asked::Tab { path } => self.tab_came(&path, result, window, cx),
            Asked::Look { id, path, saves } => {
                let Some(editor) = self.find(id) else { return };
                if editor.read(cx).document.path() != Some(&path) {
                    return; // It got another place.
                }
                if editor.read(cx).document.saves != saves {
                    // Saving waits for no reading. So this may be the text from before the save, even if the save is answered already.
                    editor.update(cx, |editor, _| editor.document.reading = false);
                    return self.look(&editor, cx);
                }
                let was_new = editor.read(cx).document.is_new;
                let compared =
                    self.compared_in_front(cx).filter(|compared| *compared == editor).map(|_| result.clone());
                let through_link = matches!(result, Ok(Response::File { through_link: true, .. }));
                let before = editor.read(cx).document.disk_stamp();
                editor.update(cx, |editor, cx| editor.file_was_read(result, cx));
                let after = editor.read(cx).document.disk_stamp();
                if before != after {
                    self.look_at_tests(&path, after, cx);
                }
                if let Some(file) = compared {
                    self.compare_with(file, &editor, window, cx);
                }
                self.file_of_earlier_was_read(&editor, through_link, window, cx);
                // Language servers may know the text from before the file grew. They do not get this one.
                let was_known = editor.update(cx, |editor, _| {
                    editor.document.read_only().is_some() && editor.document.synced.take().is_some()
                });
                if was_known {
                    self.tell_closed(Some(path));
                }
                if was_new && !editor.read(cx).document.is_new {
                    self.give_breakpoints(&editor, cx);
                }
                self.git_changed(cx);
                if editor.read(cx).document.outdated {
                    self.look(&editor, cx);
                }
                self.go_on_starting(window, cx);
            }
            Asked::Files => self.files_are_complete(id, result, window, cx),
            Asked::Environment => self.environment_came(id, result, window, cx),
            Asked::Save { id, .. } => {
                if let Some(editor) = self.find(id) {
                    self.save_was_answered(&editor, result, window, cx);
                }
                self.try_move(cx);
            }
            Asked::Closed { path } => {
                let stamp = match &result {
                    Ok(Response::File { stamp, .. } | Response::Start { stamp, .. }) => Some(*stamp),
                    _ => None,
                };
                self.read_for_tests(&path, stamp, cx);
                self.closed_file_was_read(&path, result, cx);
                self.go_on_starting(window, cx);
            }
            Asked::Debug(asked) => self.debugger_answered(asked, result, window, cx),
            Asked::Terminal => self.terminal_was_started(id, result, cx),
            Asked::GitWork(send) | Asked::Once(send) => drop(send.send(result)), // It fails if the task was given up.
            Asked::Awaited(question) => question.answer(result),
        }
    }
}
