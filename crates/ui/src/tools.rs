//! What the user has to know about the outside tools, such as language servers.
//!
//! A tool that is missing or has stopped gets a line at the bottom of the window. It stays until the tool works or the user dismisses it.
//! The same line then never comes back in this window, however often the tool stops in the same way. The status bar names those
//! that are starting or loading the project, because until then suggestions are missing, and nobody would know why.
//! While the list of problems is empty, it says which tools report that there are none.
//!
//! A tool can also take long to answer, or hang. If the user waits for it, a line says after two seconds what it is still doing. They can
//! cancel that or start the tool again. Not all tools listen when a question is cancelled, so the window forgets it by itself.

use crate::backend::Asked;
use crate::button::button;
use crate::keys::KeepOneCaret;
use crate::popup::Spot;
use crate::workspace::Workspace;
use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui::{App, Context, Div, ElementId, MouseDownEvent, Stateful, Window, prelude::*};
use protocol::{Failure, LanguageAsk, Place, Request, Response, ToBackend, ToolState, asked_server, language_servers};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// The name of the one that notices what other programs do to the files.
pub(crate) const FILE_WATCHER: &str = "file watcher";

/// How long the user waits for an answer before a line says so.
const SLOW: Duration = Duration::from_secs(2);

/// A question to a language server that the user waits for.
pub(crate) struct Awaited {
    /// `None` if there is none for this kind of file. Then the backend says so at once.
    tool: Option<&'static str>,
    /// What it does, for the user, such as `looking for the definition`. `None` if the mouse has asked, because then nothing is said.
    work: Option<String>,
    since: Instant,
    /// If this is given, the answer is wanted only until the user does something else.
    spot: Option<Spot>,
    send: oneshot::Sender<Result<Response, Failure>>,
}

impl Awaited {
    pub fn answer(self, result: Result<Response, Failure>) {
        let _ = self.send.send(result); // It fails if the task was given up.
    }
}

#[derive(Default)]
pub(crate) struct Tools {
    /// What each tool said last, by its name.
    states: BTreeMap<String, ToolState>,
    /// The names and problems that the user does not want to see again.
    dismissed: BTreeSet<(String, String)>,
}

impl Tools {
    /// Forgets the tools of a backend that has ended.
    pub fn clear(&mut self) {
        self.states.clear();
    }

    /// The tools that the user has to do something about, each with the reason.
    pub fn problems(&self) -> impl Iterator<Item = (String, String)> {
        let problems = self.states.iter().filter_map(|(name, state)| match state {
            ToolState::Missing { hint: reason } | ToolState::Stopped { last_error: reason } => {
                Some((name.clone(), reason.clone()))
            }
            ToolState::Starting | ToolState::Ready => None,
        });
        problems.filter(|problem| !self.dismissed.contains(problem))
    }

    /// Whether a line at the bottom says this already. A question to a missing tool fails for the same reason that the line gives.
    pub fn is_told(&self, reason: &str) -> bool {
        self.problems().any(|(_, told)| told == reason)
    }

    pub fn has_stopped(&self, name: &str) -> bool {
        matches!(self.states.get(name), Some(ToolState::Stopped { .. }))
    }

    pub fn is_starting(&self, name: &str) -> bool {
        self.states.get(name) == Some(&ToolState::Starting)
    }

    /// The names of the tools that are starting, such as `ty, clangd`.
    pub fn starting(&self) -> Option<String> {
        let starting = self.states.iter().filter(|(_, state)| **state == ToolState::Starting);
        let names: Vec<_> = starting.map(|(name, _)| name.as_str()).collect();
        (!names.is_empty()).then(|| names.join(", "))
    }
}

impl Workspace {
    pub(crate) fn tool_changed(&mut self, name: String, state: ToolState, cx: &mut Context<Self>) {
        self.history.is_outdated |= name == "local history"; // It has just recorded something, or has failed to.
        self.tools.states.insert(name, state);
        if self.tools.has_stopped(FILE_WATCHER) {
            self.watcher_has_stopped(cx);
        }
        cx.notify();
    }

    pub(crate) fn dismiss_tool(&mut self, problem: (String, String), cx: &mut Context<Self>) {
        self.tools.dismissed.insert(problem);
        cx.notify();
    }

    /// What an empty list of problems means for the text in front: which tools report that there are none, and why others do not.
    /// It says no more than they did, because a tool can also be told to leave a file out, and then reports none.
    pub(crate) fn what_was_reported(&self, cx: &App) -> String {
        let Some(editor) = self.editor() else { return "No file is open.".into() };
        let editor = editor.read(cx);
        let Some(path) = editor.document.path() else {
            return "This text is not in a file yet, so nothing has checked it.".into();
        };
        if editor.document.read_only().is_some() {
            return "This text can only be read, so nothing checks it.".into();
        }
        let tools = language_servers(path);
        if tools.is_empty() {
            return "Nothing checks this kind of file.".into();
        }
        if self.trusted != Some(true) {
            return "This folder is not trusted, so nothing has checked this.".into();
        }

        // What can be said of one tool, and of two. A tool that is still loading the project has not seen everything that matters.
        const NONE: [&str; 2] = ["reports no problems", "report no problems"];
        const MISSING: [&str; 2] = ["is missing", "are missing"];
        const STOPPED: [&str; 2] = ["has stopped", "have stopped"];
        let what = |tool: &str| match self.tools.states.get(tool) {
            Some(ToolState::Starting) => ["is still starting", "are still starting"],
            Some(ToolState::Missing { .. }) => MISSING,
            Some(ToolState::Stopped { .. }) => STOPPED,
            _ if editor.reported.get(tool) == Some(&Some(editor.document.version())) => NONE,
            _ => ["has not reported on this text yet", "have not reported on this text yet"],
        };
        let mut said = BTreeMap::<_, Vec<_>>::new();
        tools.iter().for_each(|tool| said.entry(what(tool)).or_default().push(*tool));
        let sentence = |([one, two], tools): (&[&str; 2], &Vec<&str>)| {
            format!("{} {}", tools.join(" and "), if tools.len() == 1 { one } else { two })
        };
        let text = said.iter().map(sentence).collect::<Vec<_>>().join(". ");
        match said.keys().collect::<Vec<_>>()[..] {
            [&MISSING | &STOPPED] => format!("{text}, so nothing has checked this."),
            // rust-analyzer runs it, if the file belongs to a project.
            [&NONE] if tools == ["rust-analyzer"] && editor.document.is_unsaved() => {
                format!("{text}. rustc checks only saved text.")
            }
            _ => format!("{text}."),
        }
    }
}

/// Slow questions.
impl Workspace {
    /// Asks a language server, and says after a while that it is still doing this `work`. If nobody waits any more, the answer is `None`.
    /// For `spot` see [`Awaited`].
    pub(crate) fn ask_patiently(
        &mut self,
        at: Place,
        ask: LanguageAsk,
        work: Option<String>,
        spot: Option<Spot>,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Option<Result<Response, Failure>>> + use<> {
        let (send, receive) = oneshot::channel();
        let (tool, since) = (asked_server(&at.path, &ask), cx.background_executor().now());
        let id = self.ask(Request::Language { at, ask }, Asked::Awaited(Awaited { tool, work, since, spot, send }), cx);
        cx.notify(); // An older question that the user has gone on from goes at the next drawing.
        let (waiting, is_over) = oneshot::channel::<()>();
        cx.spawn(async move |workspace, cx| {
            let slow = cx.background_executor().timer(SLOW);
            if let Either::Left((_, is_over)) = select(slow, is_over).await {
                let _ = workspace.update(cx, |_, cx| cx.notify());
                let _ = is_over.await;
            }
            // It has its answer, or whoever waited was given up, such as with a tab that was closed.
            let _ = workspace.update(cx, |workspace, cx| {
                id.into_iter().for_each(|id| workspace.forget_question(id));
                cx.notify();
            });
        })
        .detach();
        async move {
            let _waiting = waiting; // It goes with this future, also if nobody waits for its end.
            receive.await.ok()
        }
    }

    /// The numbers of the questions that take long, each with the tool and what it does.
    pub(crate) fn slow_questions(&self, cx: &App) -> Vec<(u64, &'static str, String)> {
        let now = cx.background_executor().now();
        let slow = |(id, asked): (&u64, &Asked)| match asked {
            Asked::Awaited(question) if now.duration_since(question.since) >= SLOW => {
                Some((*id, question.tool?, question.work.clone()?))
            }
            _ => None,
        };
        let mut slow: Vec<_> = self.backend.asked.iter().filter_map(slow).collect();
        slow.sort();
        slow
    }

    /// Drops a question, so that a late answer changes nothing, and tells the server to stop.
    pub(crate) fn forget_question(&mut self, id: u64) {
        let was_open = self.backend.asked.remove(&id).is_some();
        if let Some(outbox) = self.backend.outbox.as_ref().filter(|_| was_open) {
            outbox.push(ToBackend::Cancel { id });
        }
    }

    /// Drops the questions whose answer is of no use because the user has gone on. This is called before each drawing.
    pub(crate) fn forget_unwanted_questions(&mut self, window: &Window, cx: &App) {
        let is_unwanted = |question: &Awaited| question.spot.is_some_and(|spot| !self.is_waiting(spot, window, cx));
        let unwanted = |(id, asked): (&u64, &Asked)| match asked {
            Asked::Awaited(question) if is_unwanted(question) => Some(*id),
            _ => None,
        };
        let unwanted: Vec<_> = self.backend.asked.iter().filter_map(unwanted).collect();
        unwanted.into_iter().for_each(|id| self.forget_question(id));
    }

    /// Escape in the text cancels everything that has a line. Only the next Escape does what it always does.
    pub(crate) fn cancel_slow_questions(&mut self, _: &KeepOneCaret, _: &mut Window, cx: &mut Context<Self>) {
        let slow = self.slow_questions(cx);
        if !slow.is_empty() {
            slow.into_iter().for_each(|(id, ..)| self.forget_question(id));
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The tools that look at the text in front, if they get it.
    pub(crate) fn tools_in_front(&self, cx: &App) -> &'static [&'static str] {
        let path = self.editor().filter(|_| self.can_ask(cx)).and_then(|editor| editor.read(cx).document.path());
        path.map_or(&[], language_servers)
    }

    fn start_again(&mut self, tool: &'static str, cx: &mut Context<Self>) {
        // The user wants to hear what becomes of it, also if it is the same as before.
        self.tools.dismissed.retain(|(name, _)| name != tool);
        drop(self.request(Request::RestartTool { name: tool.into() }, cx));
        cx.notify();
    }
}

/// A button that stops a tool and starts it again. The `question` that it is too slow for is dropped.
pub(crate) fn start_again_button(
    tool: &'static str,
    question: Option<u64>,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let id = ElementId::Name(format!("start {tool} again {question:?}").into());
    button(id, format!("Start {tool} again"), cx)
        .on_any_mouse_down(cx.listener(move |workspace, _: &MouseDownEvent, _, _| {
            // This press is no sign that the user has gone on. The line would go away before the button is released.
            let asked = question.and_then(|id| workspace.backend.asked.get_mut(&id));
            if let Some(Asked::Awaited(Awaited { spot: Some(spot), .. })) = asked {
                spot.acts = workspace.acts;
            }
        }))
        .on_click(cx.listener(move |workspace, _, _, cx| {
            question.into_iter().for_each(|id| workspace.forget_question(id));
            workspace.start_again(tool, cx);
        }))
}
