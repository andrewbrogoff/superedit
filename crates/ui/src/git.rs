//! What Git knows about the open folder, and when to ask for it again.
//!
//! Agents, terminals and the user change the repository at any moment. So nothing here is worked out from what the user did. Whatever
//! happens only calls [`Workspace::git_changed`], and then everything on the screen is asked again. One round of questions is under way
//! at most: if much happens at once, as in a rebase, the next round comes after it and stands for all of it. Until its answers are
//! there, the old ones stay on the screen, so nothing flickers.
//!
//! In a folder that the user does not trust, nothing is asked, because the settings of a repository can start programs.

use crate::changed_lines;
use crate::workspace::Workspace;
use gpui::Context;
use std::time::Duration;

/// How long to wait before the next round, if something has changed since the last one began.
const PAUSE: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(crate) struct Git {
    /// Whether something may have changed since the last round began.
    pub is_outdated: bool,
    /// Whether a round is under way, or the pause after it.
    is_asking: bool,
}

impl Workspace {
    /// Must be called whenever an answer of Git may be another one than before. That may be wrong or too often, and costs little.
    pub(crate) fn git_changed(&mut self, cx: &mut Context<Self>) {
        self.git.is_outdated = true;
        if self.git.is_asking || !self.may_ask_git() {
            return;
        }
        self.git.is_asking = true;
        cx.spawn(async move |workspace, cx| {
            // It ends when nothing is left to ask, or when the window was closed.
            while let Ok(true) = workspace.update(cx, |workspace, _| workspace.start_round()) {
                changed_lines::ask(&workspace, cx).await;
                if let Ok(true) = workspace.update(cx, |workspace, _| workspace.git.is_outdated) {
                    cx.background_executor().timer(PAUSE).await;
                }
            }
        })
        .detach();
    }

    fn start_round(&mut self) -> bool {
        self.git.is_asking = self.git.is_outdated && self.may_ask_git();
        self.git.is_outdated &= !self.git.is_asking;
        self.git.is_asking
    }

    /// Without a backend there is nobody to ask. A new one is asked everything anyway.
    fn may_ask_git(&self) -> bool {
        self.trusted == Some(true) && self.backend.outbox.is_some()
    }
}
