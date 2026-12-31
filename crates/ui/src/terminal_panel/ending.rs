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
    /// The window, if the texts allow it too.
    Window,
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
            if ending == Ending::Window {
                self.terminals.check = None; // A late answer for a tab must not hold up a save and quit.
            }
            return true;
        }
        // Otherwise someone who tries again and again would wait for ever.
        if self.terminals.check.as_ref().is_some_and(|(pending, _)| *pending == ending) {
            return false;
        }
        if ending != Ending::Window {
            self.quitting = false; // This check is only about a tab, even if a save was about to close the window.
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
    pub(crate) fn shells_in(&self, ending: Ending) -> Vec<u64> {
        let tabs = self.terminals.tabs.iter().filter(|tab| tab.takes_input()).map(|tab| tab.id);
        tabs.filter(|id| ending == Ending::Window || ending == Ending::Tab(*id)).collect()
    }

    /// A shell can finish starting while a question about programs or unsaved text is open.
    pub(crate) fn has_new_shell(&self, ending: Ending, checked: &[u64]) -> bool {
        self.shells_in(ending).iter().any(|id| !checked.contains(id))
    }

    fn ask_to_end(
        &mut self,
        ending: Ending,
        answer: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminals.check = None;
        // The shells can be gone by now, also because the backend is.
        let checked = self.shells_in(ending);
        if checked.is_empty() {
            return self.end_now(ending, window, cx);
        }
        let (question, detail, answers): (_, _, &[_]) = match answer {
            Ok(Response::Running { programs }) => {
                let Some(programs) = self.in_words(programs) else { return self.end_now(ending, window, cx) };
                let detail = "Everything that runs there ends, also background jobs with nohup.";
                (format!("End {programs}?"), detail.into(), &["Cancel", "End"])
            }
            Ok(_) => return self.stop_closing(),
            Err(failure) => {
                let detail = format!("{}. If you go on, all of them end.", explain(failure));
                ("Programs may still run in the terminal".into(), detail, &["Cancel", "End anyway", "Retry"])
            }
        };
        self.stop_closing(); // Or a save that ends now would close the window under the question.
        let hold = (ending == Ending::Window).then(|| self.hold_requests());
        self.ask_user(&question, &detail, answers, window, cx, move |workspace, answer, window, cx| {
            drop(hold);
            match answer {
                1 if workspace.has_new_shell(ending, &checked) => workspace.end(ending, window, cx),
                1 => {
                    workspace.quitting = ending == Ending::Window; // So nobody waits for a save any more. It may never end.
                    workspace.end_now(ending, window, cx);
                }
                2 => workspace.end(ending, window, cx),
                _ => workspace.stop_closing(), // The user may have closed it again meanwhile.
            }
        });
    }

    /// Such as `cargo and rustc in bash and node in bash 2`, or `None` if there are no programs.
    fn in_words(&self, programs: Vec<(u64, String)>) -> Option<String> {
        let tabs = self.terminals.tabs.iter().filter_map(|tab| {
            let names = programs.iter().filter(|(id, _)| *id == tab.id).map(|(_, name)| name.clone());
            Some(format!("{} in {}", list(names.collect())?, tab.name))
        });
        list(tabs.collect())
    }

    fn end_now(&mut self, ending: Ending, window: &mut Window, cx: &mut Context<Self>) {
        match ending {
            Ending::Tab(id) => self.remove_terminal(id, window, cx),
            Ending::Window => {
                // Otherwise the question about the texts goes on from there.
                if self.may_lose_texts(window, cx) {
                    window.remove_window();
                }
            }
        }
    }
}

/// Such as `a, b and c`, or `None` if there is nothing.
fn list(mut names: Vec<String>) -> Option<String> {
    let last = names.pop()?;
    Some(if names.is_empty() { last } else { format!("{} and {last}", names.join(", ")) })
}
