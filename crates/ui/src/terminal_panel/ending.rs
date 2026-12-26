//! Asks before a tab or the window closes and would end a program in a terminal.
//!
//! A shell that only waits for a command ends without a question. Only the backend knows what runs. It gets two seconds to say so, and then
//! the user decides without it, so it can never keep the window open.

use crate::document::explain;
use crate::workspace::Workspace;
use futures::future::{Either, select};
use gpui::{Context, Window};
use protocol::{Failure, Request, Response};
use std::time::Duration;

const LONGEST_CHECK: Duration = Duration::from_secs(2);

/// What closes unless the user says no.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Ending {
    /// The tab of this terminal.
    Tab(u64),
    /// The window. With `discards`, the user has given up all text that is not saved.
    Window { discards: bool },
}

impl Workspace {
    /// Closes it now, or after a question.
    pub(crate) fn end(&mut self, ending: Ending, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_end(ending, window, cx) {
            self.end_now(ending, window, cx);
        }
    }

    /// Says whether it can close at once. If not, the backend is asked what runs there, and it closes later.
    pub(crate) fn may_end(&mut self, ending: Ending, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let terminals = self.shells_in(ending);
        if terminals.is_empty() {
            return true;
        }
        // Otherwise someone who tries again and again would wait for ever.
        if self.terminals.check.as_ref().is_some_and(|(pending, _)| *pending == ending) {
            return false;
        }
        let answer = Box::pin(self.request(Request::Running { terminals }, cx));
        let late = cx.background_executor().timer(LONGEST_CHECK);
        let check = cx.spawn_in(window, async move |workspace, cx| {
            let answer = match select(answer, late).await {
                Either::Left((answer, _)) => answer,
                Either::Right(_) => Err(Failure::Failed("There was no answer within two seconds".into())),
            };
            let _ = workspace.update_in(cx, |workspace, window, cx| workspace.ask_to_end(ending, answer, window, cx));
        });
        self.terminals.check = Some((ending, check));
        false
    }

    /// The shells that would end. One that is still starting has nothing to lose.
    fn shells_in(&self, ending: Ending) -> Vec<u64> {
        let tabs = self.terminals.tabs.iter().filter(|tab| tab.takes_input()).map(|tab| tab.id);
        tabs.filter(|id| matches!(ending, Ending::Window { .. }) || ending == Ending::Tab(*id)).collect()
    }

    fn ask_to_end(
        &mut self,
        ending: Ending,
        answer: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminals.check = None;
        let (question, detail, answers): (_, _, &[_]) = match answer {
            // The shells can be gone by now, also because the backend is.
            _ if self.shells_in(ending).is_empty() => return self.end_now(ending, window, cx),
            Ok(Response::Running { programs }) => {
                let Some(programs) = self.in_words(programs) else { return self.end_now(ending, window, cx) };
                let detail = "This also ends background jobs, even with nohup.";
                (format!("End {programs}?"), detail.into(), &["Cancel", "End"])
            }
            Ok(_) => return,
            Err(failure) => {
                let detail = format!("{}. If you go on, all of them end.", explain(failure));
                ("Programs may still run in the terminal".into(), detail, &["Cancel", "End anyway", "Retry"])
            }
        };
        self.ask_user(&question, &detail, answers, window, cx, move |workspace, answer, window, cx| match answer {
            1 => workspace.end_now(ending, window, cx),
            2 => workspace.end(ending, window, cx),
            _ => workspace.stop_closing(),
        });
    }

    /// Such as `cargo in bash and node in bash 2`, or `None` if there are no programs.
    fn in_words(&self, programs: Vec<(u64, String)>) -> Option<String> {
        let tab = |id| self.terminals.tabs.iter().find(|tab| tab.id == id);
        let names = programs.into_iter().filter_map(|(id, name)| Some(format!("{name} in {}", tab(id)?.name)));
        let mut names: Vec<_> = names.collect();
        let last = names.pop()?;
        Some(if names.is_empty() { last } else { format!("{} and {last}", names.join(", ")) })
    }

    fn end_now(&mut self, ending: Ending, window: &mut Window, cx: &mut Context<Self>) {
        match ending {
            Ending::Tab(id) => self.remove_terminal(id, window, cx),
            Ending::Window { discards } => {
                let unsaved = self.unsaved(cx);
                if discards || unsaved.is_empty() {
                    unsaved.iter().for_each(|editor| editor.update(cx, |editor, _| editor.document.discard()));
                    window.remove_window();
                } else {
                    // Its file was changed or deleted while the user was asked about the terminals.
                    self.may_lose_texts(window, cx);
                }
            }
        }
    }
}
