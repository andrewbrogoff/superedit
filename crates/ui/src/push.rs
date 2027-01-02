//! Pushing, and the question before the first push of a branch. What Git does and what the window says at the end is in `remote.rs`.

use crate::git::Job;
use crate::keys::Push;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use protocol::{GitRequest, PushTo};

impl Workspace {
    pub(crate) fn push(&mut self, _: &Push, window: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = self.status_for(Job::Push, cx) else { return };
        let request = GitRequest::Push { branch: status.branch.clone(), agreed: None };
        self.use_network(Job::Push, request, None, window, cx);
    }

    /// The answer is about this branch, also if another one is checked out by then.
    pub(crate) fn ask_before_push(
        &mut self,
        branch: String,
        follows: Option<String>,
        to: PushTo,
        will_follow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PushTo { remote, branch: there } = &to;
        let now = follows.map_or("follows no remote branch yet".into(), |name| format!("follows {name} now"));
        let question = format!("Push {branch} to {remote}?");
        let then = if will_follow { ", and from then on it follows that one" } else { "" };
        let detail = format!("{branch} {now}. Its commits go to the branch {there} on {remote}{then}.");
        self.ask_user(&question, &detail, &["Cancel", "Push"], window, cx, |workspace, answer, window, cx| {
            if answer == 1 && workspace.status_for(Job::Push, cx).is_some() {
                let request = GitRequest::Push { branch, agreed: Some(to) };
                workspace.use_network(Job::Push, request, None, window, cx);
            }
        });
    }
}
