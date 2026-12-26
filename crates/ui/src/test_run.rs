//! Running all tests of the project. `starting` saves, starts and stops them like a program, and they take the place of one in
//! `debugger` and in its panel. Here is what differs: which tool runs them, and what their result says.
//!
//! The backend tells only the exit code. Each of the tools has a case in which no test ran and the code is 0. So a run never counts as
//! passed here. And it says nothing any more about a project that has changed since.

use crate::document::name_of;
use crate::keys::RunAllTests;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use protocol::{Stamp, TestRunner};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

const RUNNERS: [(TestRunner, &str); 3] = [
    (TestRunner::Cargo, "Rust: cargo test"),
    (TestRunner::Pytest, "Python: pytest"),
    (TestRunner::Node, "JavaScript: node --test"),
];

/// What tests and other tools write for themselves in a project of Python.
const NOT_OURS: [&str; 6] = ["__pycache__", ".pytest_cache", ".hypothesis", ".mypy_cache", ".ruff_cache", ".coverage"];

/// The tests that were started last, while they run and after that.
pub(crate) struct TestRun {
    pub runner: TestRunner,
    pub started: Instant,
    /// The command, and what else there is to say about the result. Empty until the tests run.
    pub notes: Vec<String>,
    /// Whether the project has changed since the start.
    pub is_outdated: bool,
    /// What was directly in the open folder at the start.
    names: BTreeSet<String>,
}

impl TestRun {
    /// Must be called when they have ended by themselves. Returns how.
    pub fn end(&mut self, exit: Option<i32>, now: Instant) -> String {
        let time = in_words(now.duration_since(self.started));
        let Some(code) = exit else { return format!("Ended without an exit code after {time}") };
        if code == 0 {
            self.notes
                .push("superedit does not count tests yet. The output says how many ran, or that none did.".into());
        }
        format!("Ended with exit code {code} after {time}")
    }

    /// Whether a changed file says nothing about the project. `is_over` says whether the tests have ended.
    fn may_ignore(&self, path: &Path, stamp: Option<Stamp>, is_over: bool) -> bool {
        let name = path.to_string_lossy();
        // Cargo and pytest give a new folder another name first, so that is gone when we hear of it.
        let was_never_there = stamp.is_none() && path.components().count() == 1 && !self.names.contains(&*name);
        // Cargo writes this one itself, if it has to.
        let is_from_cargo = !is_over && self.runner == TestRunner::Cargo && path.ends_with("Cargo.lock");
        // A save of ours makes one of these for a moment.
        let is_temporary = name.contains(".superedit-");
        let is_not_ours = path.components().any(|part| NOT_OURS.iter().any(|name| part.as_os_str() == *name));
        was_never_there || is_from_cargo || is_temporary || is_not_ours
    }
}

/// Such as "3.2 s" or "2 min 5 s".
fn in_words(time: Duration) -> String {
    match time.as_secs() {
        seconds @ 60.. => format!("{} min {} s", seconds / 60, seconds % 60),
        _ => format!("{:.1} s", time.as_secs_f32()),
    }
}

/// Whether the tool is the right one for a project with this file at its top.
fn suits(runner: TestRunner, name: &str) -> bool {
    match runner {
        TestRunner::Cargo => name == "Cargo.toml",
        TestRunner::Node => name == "package.json",
        TestRunner::Pytest => {
            name.ends_with(".py") || ["pyproject.toml", "pytest.ini", "setup.cfg", "tox.ini"].contains(&name)
        }
    }
}

impl Workspace {
    pub(crate) fn run_all_tests(&mut self, _: &RunAllTests, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.is_none() {
            return;
        }
        if self.trusted != Some(true) {
            return self.ask_for_trust(window, cx);
        }
        let mut runners = RUNNERS.to_vec();
        runners.retain(|(runner, _)| self.tree.names().any(|name| suits(*runner, name)));
        if let [(runner, _)] = runners[..] {
            return self.ask_about_unsaved(runner, window, cx);
        }
        if runners.is_empty() {
            runners = RUNNERS.to_vec();
        }
        // The one of the last time comes first, so that Enter is enough.
        let last = self.debugger.tests.as_ref().map(|tests| tests.runner);
        runners.sort_by_key(|(runner, _)| Some(*runner) != last);
        let mut answers: Vec<_> = runners.iter().map(|(_, name)| *name).collect();
        answers.push("Cancel");
        let detail = "superedit asks unless the files at the top of the folder fit exactly one of them.";
        self.ask_user("Which tests do you want to run?", detail, &answers, window, cx, {
            move |workspace, answer, window, cx| {
                if let Some((runner, _)) = runners.get(answer) {
                    workspace.ask_about_unsaved(*runner, window, cx);
                }
            }
        });
    }

    /// The tests read the files on disk.
    fn ask_about_unsaved(&mut self, runner: TestRunner, window: &mut Window, cx: &mut Context<Self>) {
        let documents = self.editors.iter().map(|editor| &editor.read(cx).document);
        // A new document without a place is no part of the project. What is being saved already will be there.
        let unsaved = documents.filter(|document| document.is_unsaved() && !document.is_being_saved());
        let unsaved: Vec<_> =
            unsaved.filter_map(|document| document.path()).map(|path| self.path_inside(path)).collect();
        let question = match &unsaved[..] {
            [] => return self.start_tests(runner, true, window, cx),
            [only] => format!("{} has changes that are not saved.", name_of(Some(only))),
            _ => format!("{} files have changes that are not saved.", unsaved.len()),
        };
        let detail = format!("The tests read the files on disk, without what is not saved in {}.", unsaved.join(", "));
        let answers = ["Save all and run", "Run saved files", "Cancel"];
        self.ask_user(&question, &detail, &answers, window, cx, move |workspace, answer, window, cx| {
            if answer < 2 {
                workspace.start_tests(runner, answer == 0, window, cx);
            }
        });
    }

    fn start_tests(&mut self, runner: TestRunner, saves_all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let choose = move |workspace: &mut Self| {
            let names = workspace.tree.names().map(String::from).collect();
            workspace.debugger.tests =
                Some(TestRun { runner, started: now, notes: Vec::new(), is_outdated: false, names });
        };
        self.start_chosen(choose, saves_all, window, cx);
    }

    /// Must be called for each file that has changed on disk.
    pub(crate) fn look_at_tests(&mut self, path: &str, stamp: Option<Stamp>, cx: &mut Context<Self>) {
        let Some(tests) = &self.debugger.tests else { return };
        let inside = self.path_inside(path);
        // News of what was saved for the tests comes only after their start.
        let is_known = self.debugger.started.is_same(path, stamp) == Some(true);
        if !is_known && !tests.may_ignore(Path::new(&inside), stamp, !self.debugger.is_active()) {
            self.tests_are_outdated(&format!("{inside} has changed"), cx);
        }
    }

    /// Something has changed since the tests were started, if they were.
    pub(crate) fn tests_are_outdated(&mut self, why: &str, cx: &mut Context<Self>) {
        let was_sent = self.debugger.was_sent();
        if let Some(tests) = &mut self.debugger.tests
            && !tests.is_outdated
            && (was_sent || !tests.notes.is_empty())
        {
            tests.is_outdated = true;
            tests.notes.push(format!("Out of date: {why} since the tests were started."));
            cx.notify();
        }
    }
}
