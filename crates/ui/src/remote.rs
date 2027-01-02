//! Fetching and pulling, from the panel "Changes" or with a key, and what a push shares with that. Nothing here happens by itself.
//!
//! A server can be slow or hang. So this is work of its own beside a commit or a switch, which go on meanwhile, and the user can stop it. A
//! pull is a fetch first. Only after that does Git get to the files of the user, and only then does a save wait for it.
//!
//! Git goes forward and does nothing else. If both sides have commits, the user reads that, with the numbers.

use crate::button::{sign_button, tooltip};
use crate::document::explain;
use crate::font::with_keycaps;
use crate::git::{Job, Status};
use crate::icon::{FETCH, Icon, PULL, PUSH, icon};
use crate::keys::{Pull, Push};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{Action, App, Context, Div, Role, Stateful, Window, div, prelude::*, px, rgb};
use protocol::{Apart, Failure, Followed, GitRequest, Outcome, PushTo, Request, Response};

impl Workspace {
    pub(crate) fn fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.status_for(Job::Fetch, cx).is_some() {
            self.use_network(Job::Fetch, GitRequest::Fetch { branch: None }, None, window, cx);
        }
    }

    pub(crate) fn pull(&mut self, _: &Pull, window: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = self.status_for(Job::Pull, cx) else { return };
        let branch = status.branch.clone();
        let fetch = GitRequest::Fetch { branch: Some(branch.clone()) };
        self.use_network(Job::Pull, fetch, Some(GitRequest::FastForward { branch }), window, cx);
    }

    /// What Git said last, unless something is in the way. Mostly the window says that already.
    pub(crate) fn status_for(&mut self, job: Job, cx: &mut Context<Self>) -> Option<&Status> {
        if self.trusted != Some(true) || self.git.remote.is_some() || self.backend.outbox.is_none() {
            return None;
        }
        if let Some(Err(failure)) = &self.git.status {
            let reason = explain(failure.clone());
            self.show_output(format!("The {} failed", job.name()), &reason, cx);
        }
        self.git.status.as_ref()?.as_ref().ok()
    }

    /// `then` is asked after the first request has succeeded.
    pub(crate) fn use_network(
        &mut self,
        job: Job,
        request: GitRequest,
        then: Option<GitRequest>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The answer is about the branch of now. Another one can be checked out until it comes.
        let status = self.git.status.as_ref().and_then(|status| status.as_ref().ok());
        let branch = match &request {
            GitRequest::Push { branch, .. } => branch.clone(), // It can be from before a question.
            _ => status.map_or(String::new(), |status| status.branch.clone()),
        };
        let follows = status.and_then(|status| status.follows.as_ref()).map(|followed| followed.name.clone());
        let answer = self.request_work(Request::Git(request), cx);
        self.work_begins(job, cx);
        cx.spawn_in(window, async move |workspace, cx| {
            let mut answer = answer.await;
            let has_come = matches!(answer, Ok(Response::Remote { outcome: Outcome::Done, .. }));
            if let Some(then) = then.filter(|_| has_come) {
                let next = workspace.update(cx, |workspace, cx| {
                    let is_stopping = workspace.git.remote.as_ref().is_none_or(|work| work.is_stopping);
                    let goes_on = !is_stopping && workspace.trusted == Some(true);
                    goes_on.then(|| workspace.request_work(Request::Git(then), cx))
                });
                let outcome = Outcome::NotDone { has_begun: false, was_stopped: true };
                let stopped = Response::Remote { outcome, said: String::new() };
                answer = match next {
                    Ok(Some(next)) => next.await,
                    _ => Ok(stopped), // The user has stopped it just when the first half was done.
                };
            }
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.network_is_done(&branch, follows, answer, window, cx);
            });
        })
        .detach();
    }

    fn network_is_done(
        &mut self,
        branch: &str,
        follows: Option<String>,
        answer: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(work) = self.git.remote.take() else { return };
        let theirs = follows.as_deref().unwrap_or("the remote");
        match answer {
            Ok(Response::Remote { outcome, said }) => match outcome {
                Outcome::Done | Outcome::Pushed(_) => {
                    let news = match (&outcome, &work.job) {
                        (Outcome::Pushed(PushTo { remote, branch }), _) => format!("Pushed to {remote}/{branch}"),
                        (_, Job::Pull) => "Pulled".into(),
                        _ => "Fetched".into(),
                    };
                    if !said.is_empty() {
                        self.show_output(format!("{news}, and this was printed"), &said, cx);
                    }
                    self.say_for_a_moment(news, cx);
                }
                Outcome::NothingNew => self.say_for_a_moment(format!("Nothing to {}", work.job.name()), cx),
                Outcome::Apart(Apart { ahead, behind }) => {
                    let text = format!(
                        "Both sides have new commits. {branch} has {} that {theirs} does not have, and {theirs} has {} that {branch} does not have. \
                        This needs a merge or a rebase. For now, do that in a terminal, or let an agent do it.",
                        commits(ahead),
                        commits(behind)
                    );
                    self.show_output("Nothing was pulled", &text, cx);
                }
                Outcome::PullFirst => {
                    let text = format!("{theirs} has commits that are not here. Pull first, and then push again.");
                    self.show_output("Nothing was pushed", &text, cx);
                }
                Outcome::AskFirst { .. } if self.trusted != Some(true) => {}
                Outcome::AskFirst { to, will_follow } => {
                    self.ask_before_push(branch.into(), follows, to, will_follow, window, cx);
                }
                Outcome::NotDone { has_begun, was_stopped } => {
                    let end = if work.is_stopping || was_stopped { "was stopped" } else { "failed" };
                    let why = match was_stopped && !work.is_stopping {
                        true => "You do not trust this folder any more.",
                        false => "",
                    };
                    let left = match &work.job {
                        _ if !has_begun => "",
                        Job::Push => "The remote may have the commits already. A fetch shows that.",
                        _ => "Some files may be the new ones already.",
                    };
                    self.show_output(format!("The {} {end}", work.job.name()), &paragraphs([why, left, &said]), cx);
                }
            },
            Err(Failure::Stale) => {
                let text = format!("Another branch than {branch} is checked out now. Try again if that one is meant.");
                self.show_output(format!("The {} failed", work.job.name()), &text, cx);
            }
            Err(failure) => self.show_output(format!("The {} failed", work.job.name()), &explain(failure), cx),
            Ok(_) => {}
        }
        self.look_at_everything(cx); // As after a switch.
    }
}

/// What is known about the end of something, with an empty line between the parts.
pub(crate) fn paragraphs(parts: [&str; 3]) -> String {
    let text = parts.iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join("\n\n");
    if text.is_empty() { "Nothing was printed.".into() } else { text }
}

fn commits(count: u32) -> String {
    format!("{count} {}", if count == 1 { "commit" } else { "commits" })
}

/// How far the branch is from the one that it follows, and the longer text for whoever rests the mouse on it.
fn distance(follows: Option<&Followed>) -> (String, String) {
    let Some(Followed { name, apart }) = follows else {
        let long = "This branch follows none on a remote. Push it to have it there.";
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
    /// The buttons beside the title of the panel. They stay while Git is at work, and the status bar says what it does.
    pub(crate) fn render_remote_buttons(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.git.status.as_ref().filter(|status| status.is_ok() && self.trusted == Some(true))?;
        let fetch = remote_button("Fetch", None, FETCH, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.fetch(window, cx)));
        let pull = remote_button("Pull", Some(&Pull), PULL, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.pull(&Pull, window, cx)));
        let push = remote_button("Push", Some(&Push), PUSH, cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.push(&Push, window, cx)));
        Some(div().flex_none().flex().gap_1().child(fetch).child(pull).child(push))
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

fn remote_button(name: &'static str, shortcut: Option<&dyn Action>, lines: Icon, cx: &App) -> Stateful<Div> {
    let sign = icon(lines, px(16.0), theme(cx).faint_text);
    sign_button(name, name, shortcut, sign, false, cx).size(px(24.0)).rounded_md()
}
