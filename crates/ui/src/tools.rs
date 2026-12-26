//! What the user has to know about the outside tools, such as language servers.
//!
//! A tool that is missing or has stopped gets a line at the bottom of the window. It stays until the tool works or the user dismisses it.
//! The same line then never comes back in this window, however often the tool stops in the same way. The status bar names those
//! that are starting or loading the project, because until then suggestions are missing, and nobody would know why.
//! While the list of problems is empty, it says which tools report that there are none.

use crate::workspace::Workspace;
use gpui::{App, Context};
use protocol::{ToolState, language_servers};
use std::collections::{BTreeMap, BTreeSet};

/// The name of the one that notices what other programs do to the files.
pub(crate) const FILE_WATCHER: &str = "file watcher";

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
