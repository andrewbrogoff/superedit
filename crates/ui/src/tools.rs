//! What the user has to know about the outside tools, such as language servers.
//!
//! A tool that is missing or has stopped gets a line at the bottom of the window. It stays until the tool works or the user dismisses it.
//! The same line then never comes back in this window, however often the tool stops in the same way. The status bar names those
//! that are starting, because until then there are no suggestions, and nobody would know why.

use crate::workspace::Workspace;
use gpui::Context;
use protocol::ToolState;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Tools {
    /// The tools that cannot be used now, by their names.
    not_ready: BTreeMap<String, ToolState>,
    /// The names and problems that the user does not want to see again.
    dismissed: BTreeSet<(String, String)>,
}

impl Tools {
    /// Forgets the tools of a backend that has ended.
    pub fn clear(&mut self) {
        self.not_ready.clear();
    }

    /// The tools that the user has to do something about, each with the reason.
    pub fn problems(&self) -> impl Iterator<Item = (String, String)> {
        let problems = self.not_ready.iter().filter_map(|(name, state)| match state {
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

    /// The names of the tools that are starting, such as `ty, clangd`.
    pub fn starting(&self) -> Option<String> {
        let starting = self.not_ready.iter().filter(|(_, state)| **state == ToolState::Starting);
        let names: Vec<_> = starting.map(|(name, _)| name.as_str()).collect();
        (!names.is_empty()).then(|| names.join(", "))
    }
}

impl Workspace {
    pub(crate) fn tool_changed(&mut self, name: String, state: ToolState, cx: &mut Context<Self>) {
        match state {
            ToolState::Ready => self.tools.not_ready.remove(&name),
            _ => self.tools.not_ready.insert(name, state),
        };
        cx.notify();
    }

    pub(crate) fn dismiss_tool(&mut self, problem: (String, String), cx: &mut Context<Self>) {
        self.tools.dismissed.insert(problem);
        cx.notify();
    }
}
