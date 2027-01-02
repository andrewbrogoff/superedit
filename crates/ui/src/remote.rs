//! Fetching, from the panel "Changes". Nothing here happens by itself.
//!
//! A server can be slow or hang. So this is work of its own beside a commit or a switch, which go on meanwhile, and the user can stop it.

use crate::button::{sign_button, tooltip};
use crate::document::explain;
use crate::font::with_keycaps;
use crate::git::Job;
use crate::icon::{FETCH, icon};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{App, Context, Div, Role, Stateful, div, prelude::*, px, rgb};
use protocol::{Apart, Failure, Followed, GitRequest, Outcome, Request, Response};

impl Workspace {
    /// If something is in the way, mostly the window says that already.
    pub(crate) fn fetch(&mut self, cx: &mut Context<Self>) {
        if self.trusted != Some(true) || self.git.remote.is_some() || self.backend.outbox.is_none() {
            return;
        }
        let answer = self.request(Request::Git(GitRequest::Fetch), cx);
        self.work_begins(Job::Fetch, cx);
        cx.spawn(async move |workspace, cx| {
            let answer = answer.await;
            let _ = workspace.update(cx, |workspace, cx| workspace.network_is_done(answer, cx));
        })
        .detach();
    }

    fn network_is_done(&mut self, answer: Result<Response, Failure>, cx: &mut Context<Self>) {
        let Some(work) = self.git.remote.take() else { return };
        match answer {
            Ok(Response::Remote { outcome: Outcome::Done, .. }) => self.say_for_a_moment("Fetched".into(), cx),
            Ok(Response::Remote { outcome: Outcome::NotDone { was_stopped }, said }) => {
                let end = if work.is_stopping || was_stopped { "was stopped" } else { "failed" };
                let text = match was_stopped && !work.is_stopping {
                    true => "You do not trust this folder any more.",
                    false if said.is_empty() => "Nothing was printed.",
                    false => &said,
                };
                self.show_output(format!("The fetch {end}"), text, cx);
            }
            Err(failure) => self.show_output("The fetch failed", &explain(failure), cx),
            Ok(_) => {}
        }
        self.look_at_everything(cx); // As after a switch.
    }
}

/// How far the branch is from the one that it follows, and the longer text for whoever rests the mouse on it.
fn distance(follows: Option<&Followed>) -> (String, String) {
    let Some(Followed { name, apart }) = follows else {
        let long = "This branch follows none on a remote, so there is nothing to compare it with.";
        return ("No remote branch".into(), long.into());
    };
    let unknown = format!("{name} is not here: nobody has fetched it yet, or it is gone on the remote.");
    let text = match apart {
        None => return (format!("Not fetched: {name}"), unknown),
        Some(Apart { ahead: 0, behind: 0 }) => format!("Even with {name}"),
        Some(Apart { ahead, behind: 0 }) => format!("{ahead} ahead of {name}"),
        Some(Apart { ahead: 0, behind }) => format!("{behind} behind {name}"),
        Some(Apart { ahead, behind }) => format!("{ahead} ahead, {behind} behind {name}"),
    };
    let long = format!("{text}, as of the last fetch");
    (text, long)
}

/// Drawing it.
impl Workspace {
    /// The button beside the title of the panel. It stays while Git is at work, and the status bar says what it does.
    pub(crate) fn render_fetch(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.git.status.as_ref().filter(|status| status.is_ok() && self.trusted == Some(true))?;
        let sign = icon(FETCH, px(16.0), theme(cx).faint_text);
        let fetch = sign_button("Fetch", "Fetch", None, sign, false, cx).size(px(24.0)).rounded_md();
        Some(fetch.on_click(cx.listener(|workspace, _, _, cx| workspace.fetch(cx))))
    }

    /// The line below the title. It is as old as the last fetch.
    pub(crate) fn render_distance(&self, cx: &App) -> Option<Stateful<Div>> {
        let status = self.git.status.as_ref().filter(|_| self.trusted == Some(true))?.as_ref().ok()?;
        let (text, long) = distance(status.follows.as_ref());
        // In a low window it goes first, so that the button for the commit stays.
        let line = div().id("distance").debug_selector(|| format!("distance:{text}")).min_h_0();
        let line = line.role(Role::Status).aria_label(long.clone());
        let line = line.pl(px(14.0)).pr(px(8.0)).pb_1().text_color(rgb(theme(cx).faint_text));
        // A long name of a branch gets a second line, and no more.
        let line = line.line_clamp(2).text_ellipsis().child(with_keycaps(text));
        Some(line.tooltip(move |_, cx| tooltip(long.clone(), cx)))
    }
}
