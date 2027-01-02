//! The interface's side of the conversation with the backend: what was asked, what came back, and what to do when the backend ends.
//!
//! The backend never holds the only copy of anything. So when it ends, a new one is started and told everything again: the
//! folder, the texts, and the saves that were not answered. The user can type on all the time.

use crate::Link;
use crate::debugger::DebugAsk;
use crate::document::explain;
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
            restarts: Vec::new(),
            start_error: None,
        }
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
        let (send, receive) = oneshot::channel();
        self.ask(body, Asked::Once(send), cx);
        async { receive.await.unwrap_or_else(|_| Err(Failure::Failed("the backend ended".into()))) }
    }

    /// Starts a backend and tells it all it needs to know.
    pub(crate) fn start_backend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Link { outbox, mut receive } = match (self.backend.connect)() {
            Ok(link) => link,
            Err(error) => {
                self.backend.start_error = Some(error.to_string());
                return self.backend_ended(window, cx);
            }
        };
        self.backend.start_error = None;
        self.backend.outbox = Some(outbox);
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
                if workspace.update_in(cx, |workspace, window, cx| workspace.receive(message, window, cx)).is_err() {
                    return; // The window was closed.
                }
                // A program that prints without end would keep the window from drawing and from hearing the user.
                if executor.now().duration_since(busy_since) > LONGEST_WORK {
                    executor.timer(SHORT_PAUSE).await;
                    busy_since = executor.now();
                }
            }
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                // Without an outbox, the folder was let go for another one, and this view only waits for its own end.
                if workspace.backend.outbox.is_some() {
                    workspace.backend_ended(window, cx);
                }
            });
        });

        self.tell_folder(cx);
        let mut saves = Vec::new();
        for editor in &self.editors {
            editor.update(cx, |editor, _| editor.document.synced = None);
            if let Some(save) = &editor.read(cx).document.saving {
                saves.push((editor.clone(), save.request()));
            }
        }
        self.sync_now(cx);
        for (editor, request) in saves {
            self.send_save(&editor, request, cx);
        }
        self.check_move(window, cx);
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

    /// Starts the backend again, unless that has just been done too often.
    fn backend_ended(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(outbox) = self.backend.outbox.take() {
            outbox.close();
        }
        for (_, asked) in mem::take(&mut self.backend.asked) {
            self.has_no_answer(asked, cx);
        }
        self.debugger_is_gone(cx);
        self.terminals_are_gone();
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
            Asked::Once(send) => drop(send.send(result)), // It fails if the task was given up.
            Asked::Awaited(question) => question.answer(result),
        }
    }
}
