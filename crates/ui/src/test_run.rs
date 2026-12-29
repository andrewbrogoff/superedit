//! Running the tests of the project, all or a part of them. `starting` saves, starts and stops them like a program, and they take the place
//! of one in `debugger`. Here is what differs: which tool runs them, and what their result says. `test_panel` shows it.
//!
//! Each of the tools has a case in which no test ran and the exit code is 0. So a run has passed only if the tool has told what became of
//! each test. And the result says nothing any more about a project that has changed since.

use crate::debugger::{Started, State};
use crate::document::name_of;
use crate::editor::Editor;
use crate::keys::RunAllTests;
use crate::test_results::{Lines, NODE, TestResults};
use crate::tools::FILE_WATCHER;
use crate::workspace::Workspace;
use gpui::{Context, Entity, EntityId, Window};
use protocol::{Stamp, TestOutcome, TestResult, TestRunner, TestScope};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::Path;
use std::time::{Duration, Instant};

const RUNNERS: [(TestRunner, &str); 3] = [
    (TestRunner::Cargo, "Rust: cargo test"),
    (TestRunner::Pytest, "Python: pytest"),
    (TestRunner::Node, "JavaScript: node --test"),
];

pub(crate) const NO_TEST: &str = "There is no test of Python or JavaScript here. The names of Python’s files with tests are like test_prices.py. \
     Shift+F10 runs all tests.";

pub(crate) const NOT_OF_NODE: &str = "This file does not import node:test. superedit runs only Node’s own test runner.";

pub(crate) const NOT_READ: &str = "This file is still being read. Try again.";

/// The user is asked whether to run the file instead.
pub(crate) const NAMELESS: &str = "This test cannot run alone.";

pub(crate) const REPLACED: &str = "A later one with the same name replaces this test, so Python never runs it.";

/// What tests and other tools write for themselves. The first is in each folder of that kind, and pytest-cov writes the last five.
const NOT_OURS: [&str; 11] = [
    "CACHEDIR.TAG",
    "__pycache__",
    ".pytest_cache",
    ".hypothesis",
    ".mypy_cache",
    ".ruff_cache",
    ".coverage",
    "htmlcov",
    "coverage.xml",
    "coverage.json",
    "coverage.lcov",
];

const ONLY_OTHERS: &str = "This test did not run, only others in this file with the same name.";

/// The window keeps Node's suite boundaries and the declaration that was chosen, even for Run again.
#[derive(Clone, PartialEq)]
pub(crate) struct TestSelection {
    pub scope: TestScope,
    pub around: Vec<u32>,
    /// A suite has no place. A test whose line was lost must never match another declaration.
    pub place: Option<(String, Option<u32>)>,
}

impl From<TestScope> for TestSelection {
    fn from(scope: TestScope) -> Self {
        Self { scope, around: Vec::new(), place: None }
    }
}

impl TestSelection {
    /// Only the actual suite boundaries become spaces in Node's filter.
    pub fn for_runner(&self) -> TestScope {
        let mut scope = self.scope.clone();
        // Keep an overlong name intact so the backend refuses it even if removing separators would make it fit.
        if let TestScope::Named { name, .. } = &mut scope
            && !self.around.is_empty()
            && name.encode_utf16().count() <= protocol::LONGEST_NODE_NAME
        {
            for &end in self.around.iter().rev() {
                let start = end as usize;
                if name.get(start..).is_some_and(|rest| rest.starts_with(NODE)) {
                    name.replace_range(start..start + NODE.len(), " ");
                }
            }
        }
        scope
    }

    /// Node can run other declarations with the same name. A suite has no result of its own.
    pub fn includes(&self, result: &TestResult) -> bool {
        let TestScope::Named { path, name } = &self.scope else { return false };
        if *path != result.group || !result.around.starts_with(&self.around) {
            return false;
        }
        if *name == result.name {
            return self.around == result.around
                && self
                    .place
                    .as_ref()
                    .zip(result.place.as_ref())
                    .is_some_and(|((file, line), (reported, at))| file == reported && *line == Some(*at));
        }
        result.name.starts_with(name) && result.around.get(self.around.len()) == Some(&(name.len() as u32))
    }
}

/// The tests that were started last, while they run and after that.
pub(crate) struct TestRun {
    pub runner: TestRunner,
    /// What was asked for, and its name for the user.
    pub selected: TestSelection,
    pub rust: HashMap<String, Vec<protocol::RustTest>>,
    pub what: String,
    pub started: Instant,
    /// The unsaved files that the user did not want to save for this run.
    pub left_out: Vec<String>,
    /// The command. `None` until the tests run.
    pub command: Option<String>,
    exit: Option<i32>,
    pub results: TestResults,
    /// How they ended, in words. It is empty until then.
    pub how: String,
    /// Whether they ended by themselves and the tool has not told everything.
    is_cut_off: bool,
    /// The files at the start.
    pub files: Started,
    /// Why the result says nothing about the project as it is now.
    outdated: Option<String>,
    /// What was directly in the open folder at the start.
    names: BTreeSet<String>,
    /// The files of the project whose text is another one than the tests have read, or may be.
    pub changed: HashSet<String>,
    /// The state Node read in each open editor. Reopening a file gives it a new editor.
    pub node_states: HashMap<EntityId, u64>,
}

impl TestRun {
    /// Must be called when they have ended by themselves. Returns how.
    pub fn end(&mut self, exit: Option<i32>, now: Instant) -> String {
        self.exit = exit;
        let results = &self.results;
        self.is_cut_off = results.are_told() && !results.is_whole();
        let mut parts = Vec::new();
        if results.count() > 0 {
            parts.push(results.sum());
        } else if results.is_whole() {
            parts.push("no tests found".into());
        }
        let is_part = self.runner == TestRunner::Cargo && self.selected.scope != TestScope::All;
        if (is_part || matches!(self.selected.scope, TestScope::Named { .. }))
            && results.is_whole()
            && results.count() == results.count_with(TestOutcome::NoTests)
        {
            parts = vec!["no tests ran".into()];
        }
        if results.missing() > 0 {
            parts.push(format!("{} without a result", results.missing()));
        }
        // A failed test explains the code, and nothing needs to be explained if all is well.
        if !self.has_passed() && !results.has_failures() {
            let code = exit.map_or("no exit code".into(), |code| format!("exit code {code}"));
            parts.push(code);
        }
        let how = parts.join(", ");
        let how = how[..1].to_uppercase() + &how[1..];
        format!("{how} after {}", in_words(now.duration_since(self.started)))
    }

    /// Whether all is well: the tool has told everything and says so too, and at least one test has passed that was asked for.
    pub fn has_passed(&self) -> bool {
        let results = &self.results;
        let is_good = self.exit == Some(0) && results.is_whole() && !results.has_failures();
        let has_passed = match &self.selected.scope {
            TestScope::Named { .. } if self.runner == TestRunner::Node => {
                results.has_one_passed(self.selected.place.is_some())
            }
            _ => results.count_with(TestOutcome::Passed) > 0,
        };
        is_good && has_passed
    }

    /// What to say if tests ran that were not asked for. Node takes all that have the name, also in a suite with another one around it.
    fn others(&self) -> Option<&'static str> {
        let TestScope::Named { .. } = &self.selected.scope else { return None };
        if matches!(self.selected.place, Some((_, None))) {
            return Some("The test could not be traced through the edits. Run it again from the file.");
        }
        let has_others = self.runner == TestRunner::Node && self.results.has_others();
        has_others.then_some(if !self.results.has_selected() {
            ONLY_OTHERS
        } else {
            "Others in this file with the same name ran too."
        })
    }

    /// What was asked for, to stand behind the result, so that nobody takes a part of the tests for all.
    pub fn of_what(&self) -> String {
        if self.selected.scope == TestScope::All { String::new() } else { format!(" · {}", self.what) }
    }

    /// What became of a test, of all its cases or of a class, for the sign beside it. `is_here` says whether what ran in some lines
    /// can be this one. `None` if that is not known, or its file has changed.
    pub fn became(&self, test: &TestScope, is_here: impl Fn(Lines, Lines) -> bool) -> Option<(TestOutcome, String)> {
        let TestScope::Named { path, name } = test else { return None };
        let had_all_to_run = match &self.selected.scope {
            TestScope::All | TestScope::File(_) => true,
            TestScope::Cargo { .. } | TestScope::CargoTarget(_) => false,
            TestScope::Named { name: asked, .. } => {
                let rest = name.strip_prefix(asked.as_str());
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(self.results.separator))
            }
        };
        self.results.became(path, name, is_here, had_all_to_run).filter(|_| !self.changed.contains(path))
    }

    /// How far they are. `what` is what they do, such as "Running".
    pub fn progress(&self, what: &str) -> String {
        if !self.results.are_told() {
            return what.into();
        }
        let sum = self.results.sum();
        let sum = if sum.is_empty() { sum } else { format!(": {sum}") };
        // Only pytest says in advance how many there are.
        if self.runner != TestRunner::Pytest {
            return format!("{what}{sum}");
        }
        format!("{what}, {} of {}{sum}", self.results.count(), self.results.found())
    }

    /// Whether there is a result, or will be, and it is out of date.
    pub fn is_outdated(&self) -> bool {
        self.command.is_some() && self.outdated.is_some()
    }

    /// What the user has to know about the result. There is little room, so the most important one comes first.
    pub fn notes(&self) -> Vec<String> {
        let cargo = (self.runner == TestRunner::Cargo && self.selected.scope != TestScope::All).then(|| {
            if self.exit == Some(101) && self.results.is_whole() && !self.results.has_failures() {
                "A test in another package failed. See the output of all the tests.".into()
            } else if matches!(self.selected.scope, TestScope::CargoTarget(_)) {
                "Matching targets in other packages run too. Only the chosen target counts.".into()
            } else {
                "Tests with the same names in other packages run too. Only the chosen target counts.".into()
            }
        });
        if self.command.is_none() {
            return cargo.into_iter().collect();
        }
        let outdated = self.outdated.as_ref().map(|why| format!("Out of date: {why}"));
        let left_out = (!self.left_out.is_empty())
            .then(|| format!("Tested without what is not saved in {}.", self.left_out.join(", ")));
        let uncounted = "Tests are not counted. Look in the output for how many ran.";
        let show_uncounted = self.exit == Some(0) || self.runner == TestRunner::Node && self.exit.is_some();
        let uncounted = (show_uncounted && !self.results.are_told()).then(|| uncounted.into());
        let cut_off = if self.results.lack_room {
            "There are too many results to show all of them. The output may have more."
        } else if self.results.count() > self.results.found() {
            "There are more results than tests. The output may say why."
        } else {
            "These are not all results. The output may say why."
        };
        let cut_off = self.is_cut_off.then(|| cut_off.into());
        let others = self.others().filter(|_| !self.how.is_empty()).map(String::from);
        [outdated, cut_off, others, left_out, uncounted, cargo].into_iter().flatten().collect()
    }

    /// Whether a changed file says nothing about the project. `is_over` says whether the tests have ended. It remembers that Cargo has made
    /// its lock file, because that is ignored only once.
    fn may_ignore(&mut self, path: &Path, stamp: Option<Stamp>, is_over: bool) -> bool {
        let name = path.to_string_lossy();
        // Cargo and pytest give a new folder another name first. It is mostly gone when we hear of it, or of a file in it.
        let is_known = path.iter().next().and_then(OsStr::to_str).is_some_and(|top| self.names.contains(top));
        let was_never_there = stamp.is_none() && !is_known;
        // Cargo makes this one if there is none. Whoever changes it after that is somebody else.
        let is_from_cargo = !is_over
            && self.runner == TestRunner::Cargo
            && path == Path::new("Cargo.lock")
            && self.names.insert("Cargo.lock".into());
        // A save of ours makes one of these for a moment.
        let is_temporary = name.contains(".superedit-");
        // Tests in several processes write `.coverage.` and a number.
        let is_written_by_tools = |name: &str| {
            NOT_OURS.contains(&name) || name.starts_with(".coverage.") || name.starts_with("pytest-cache-files-")
        };
        let is_not_ours = path.iter().filter_map(OsStr::to_str).any(is_written_by_tools);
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

/// The time of a single test, which is mostly short, such as "12 ms".
pub(crate) fn time_in_words(time: Duration) -> String {
    if time.as_secs() == 0 { format!("{} ms", time.as_millis()) } else { in_words(time) }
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
        if !self.may_run_tests(window, cx) {
            return;
        }
        let mut runners = RUNNERS.to_vec();
        runners.retain(|(runner, _)| self.tree.names().any(|name| suits(*runner, name)));
        if let [(runner, _)] = runners[..] {
            return self.ask_about_unsaved(runner, TestScope::All.into(), window, cx);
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
                    workspace.ask_about_unsaved(*runner, TestScope::All.into(), window, cx);
                }
            }
        });
    }

    /// Runs a part of the tests, or the same ones again.
    pub(crate) fn run_tests(
        &mut self,
        runner: TestRunner,
        selected: TestSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.may_run_tests(window, cx) {
            self.ask_about_unsaved(runner, selected, window, cx);
        }
    }

    /// Without trust, the user is asked for it.
    fn may_run_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_trusted = self.trusted == Some(true);
        if self.store.is_some() && !is_trusted {
            self.ask_for_trust(window, cx);
        }
        self.store.is_some() && is_trusted
    }

    /// The tests read the files on disk.
    fn ask_about_unsaved(
        &mut self,
        runner: TestRunner,
        selected: TestSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let documents = self.editors.iter().map(|editor| &editor.read(cx).document);
        // A new document without a place is no part of the project. What is being saved already will be there.
        let unsaved = documents.filter(|document| document.is_unsaved() && !document.is_being_saved());
        let unsaved: Vec<_> =
            unsaved.filter_map(|document| document.path()).map(|path| self.path_inside(path)).collect();
        let question = match &unsaved[..] {
            [] => return self.start_tests(runner, selected, Vec::new(), window, cx),
            [only] => format!("{} has changes that are not saved.", name_of(Some(only))),
            _ => format!("{} files have changes that are not saved.", unsaved.len()),
        };
        let detail = format!("The tests read the files on disk, without what is not saved in {}.", unsaved.join(", "));
        let answers = ["Save all and run", "Run saved files", "Cancel"];
        self.ask_user(&question, &detail, &answers, window, cx, move |workspace, answer, window, cx| match answer {
            0 => workspace.start_tests(runner, selected, Vec::new(), window, cx),
            1 => workspace.start_tests(runner, selected, unsaved, window, cx),
            _ => {}
        });
    }

    /// Saves everything first, unless some files are to be left out.
    fn start_tests(
        &mut self,
        runner: TestRunner,
        mut selected: TestSelection,
        left_out: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((path, line)) = &mut selected.place
            && left_out.contains(&self.path_inside(path))
        {
            *line = self.position(path, cx).and_then(|index| {
                let text = &self.editors[index].read(cx).document;
                if text.conflict().is_some() {
                    return None;
                }
                text.line_between((*line)?, text.state(), text.saved_state())
            });
        }
        let what = self.name_of_tests(&selected.scope);
        let started = cx.background_executor().now();
        let choose = move |workspace: &mut Self| {
            let names = workspace.tree.names().map(String::from).collect();
            workspace.debugger.is_testing = true;
            workspace.debugger.tests = Some(TestRun {
                runner,
                selected,
                rust: HashMap::new(),
                what,
                started,
                left_out,
                command: None,
                exit: None,
                results: TestResults::new(runner),
                how: String::new(),
                is_cut_off: false,
                files: Started::nothing(),
                outdated: None,
                names,
                changed: HashSet::new(),
                node_states: HashMap::new(),
            });
            workspace.forget_chosen_test();
        };
        self.start_chosen(choose, window, cx);
    }

    pub(crate) fn name_of_tests(&self, scope: &TestScope) -> String {
        match scope {
            TestScope::All => "All tests".into(),
            TestScope::File(path) => self.path_inside(path),
            TestScope::Named { name, .. } => name.clone(),
            TestScope::CargoTarget(group) => group.clone(),
            TestScope::Cargo { group, names } => {
                if names.len() == 1 {
                    names[0].clone()
                } else {
                    group.clone()
                }
            }
        }
    }

    /// Must be called when the backend was asked to start something. The result of tests can be out of date from the start.
    pub(crate) fn look_at_new_tests(&mut self, cx: &mut Context<Self>) {
        if !self.debugger.is_testing {
            return;
        }
        self.match_rust_tests(None, cx);
        if self.tools.has_stopped(FILE_WATCHER) {
            self.watcher_has_stopped(cx);
        }
        // The user can have typed something while the files were being saved.
        for editor in self.editors.clone() {
            self.look_at_edit(&editor, cx);
        }
    }

    /// Must be called after each edit. The tests never saw the text of a file that was left out, so there only a save counts.
    pub(crate) fn look_at_edit(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let document = &editor.read(cx).document;
        let Some(path) = document.path() else { return };
        let Some(tests) = &mut self.debugger.tests else { return };
        // A failed test can be opened for the first time from its result row.
        if tests.runner == TestRunner::Node && !tests.changed.contains(path) && document.conflict().is_none() {
            tests.node_states.entry(editor.entity_id()).or_insert(document.saved_state());
        }
        if !document.is_unsaved() {
            return;
        }
        tests.changed.insert(path.into());
        let path = self.path_inside(path);
        if !self.debugger.tests.as_ref().is_some_and(|tests| tests.left_out.contains(&path)) {
            self.tests_are_outdated(&format!("{path} has changed since the start."), cx);
        }
    }

    pub(crate) fn watcher_has_stopped(&mut self, cx: &mut Context<Self>) {
        self.tests_are_outdated("the file watcher may miss changes.", cx);
    }

    /// Must be called for each file that has changed on disk.
    pub(crate) fn look_at_tests(&mut self, path: &str, stamp: Option<Stamp>, cx: &mut Context<Self>) {
        let inside = self.path_inside(path);
        // Tests can read files created while we save or wait for rust-analyzer. Remember their top-level names.
        if let Some(tests) = &mut self.debugger.tests
            && self.debugger.is_testing
            && matches!(self.debugger.state, State::Saving | State::Checking(_))
            && stamp.is_some()
            && let Some(top) = Path::new(&inside).iter().next().and_then(OsStr::to_str)
        {
            tests.names.insert(top.into());
        }
        let is_over = !self.debugger.is_testing || !self.debugger.is_active();
        if let Some(tests) = &mut self.debugger.tests
            // News of what was saved for the tests comes only after their start.
            && tests.files.is_same(path, stamp) != Some(true)
            && !tests.may_ignore(Path::new(&inside), stamp, is_over)
        {
            tests.changed.insert(path.into());
            self.tests_are_outdated(&format!("{inside} has changed since the start."), cx);
        }
    }

    /// The result says nothing any more about the project as it is now, if there are tests that were started.
    pub(crate) fn tests_are_outdated(&mut self, why: &str, cx: &mut Context<Self>) {
        // They can end before the answer to their start is here. If they never started, nobody sees this.
        let was_sent = self.debugger.was_sent() || !self.debugger.is_active();
        if let Some(tests) = &mut self.debugger.tests
            && tests.outdated.is_none()
            && (was_sent || tests.command.is_some())
        {
            tests.outdated = Some(why.into());
            cx.notify();
        }
    }
}
