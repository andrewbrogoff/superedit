//! Pushing, and the question before the first push of a branch. What Git does and what the window says at the end is in `remote.rs`.

use crate::git::Job;
use crate::keys::Push;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use protocol::{GitRequest, PushTo};

impl Workspace {
    pub(crate) fn push(&mut self, _: &Push, window: &mut Window, cx: &mut Context<Self>) {
        self.push_to(None, window, cx);
    }

    /// `agreed` is the place that the user has just said yes to.
    fn push_to(&mut self, agreed: Option<PushTo>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = self.status_for(Job::Push, cx) else { return };
        let branch = status.branch.clone();
        self.use_network(Job::Push, GitRequest::Push { branch, agreed }, None, window, cx);
    }

    pub(crate) fn ask_before_push(
        &mut self,
        follows: Option<String>,
        to: PushTo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PushTo { remote, branch } = &to; // It is called the same on both sides.
        let now = follows.map_or("follows no remote branch yet".into(), |name| format!("follows {name} now"));
        let question = format!("Push {branch} to {remote}?");
        let detail = format!(
            "{branch} {now}. Its commits go to the branch {branch} on {remote}, and from then on it follows that one."
        );
        self.ask_user(&question, &detail, &["Cancel", "Push"], window, cx, |workspace, answer, window, cx| {
            if answer == 1 {
                workspace.push_to(Some(to), window, cx);
            }
        });
    }
}
