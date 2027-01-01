//! The panel for tests: what became of each on the left, and on the right what the chosen one says. The first line stands for all of
//! them, and shows what the whole run has printed.
//!
//! `test_run` starts the tests, and `test_results` sorts what is told about them.

use crate::button::{DoubleClick, line_id, sign_button};
use crate::debug_panel::{LINE, List, line, note, render_notes};
use crate::debugger::{Debugger, State};
use crate::font::with_keycaps;
use crate::icon::{CHECK, CROSS, Icon, MINUS, RUN, START, TESTS, WARNING, icon};
use crate::keys::{
    self, DebugTest, HidePanel, LeavePanel, OpenSelected, RunAllTests, RunTest, SelectAbove, SelectBelow,
    TestPanel as ShowPanel,
};
use crate::printout::Printout;
use crate::test_results::{Row, TestResults, in_words, is_failure};
use crate::test_run::{
    NO_TEST, NOT_OF_NODE, NOT_READ, ONLY_ONE, ONLY_PYTHON, REPLACED, SEVERAL, TestRun, TestSelection, time_in_words,
};
use crate::theme::{Theme, theme};
use crate::workspace::{Goal, Workspace};
use gpui::{
    Action, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight, MouseButton, Pixels, Role,
    ScrollStrategy, Stateful, Window, div, point, prelude::*, px, relative, rgb,
};
use protocol::{TestNews, TestOutcome, TestResult, TestRunner, TestScope};
use std::ops::Range;
use std::path::Path;
use std::time::Duration;
use text::Point;

const SIZE: Pixels = px(14.0);

/// Its name, its shape and its colour.
type Sign = (&'static str, Icon, u32);

/// In a window that is not this wide, the names need all of the list, and the signs must do.
const WIDE: Pixels = px(700.0);

pub(crate) const FADED: f32 = 0.7;

const NO_PLACE: &str = "It is not known where this is in the code.";

pub(crate) const DOCS: &str = "Run all tests to include Rust documentation tests.";

const NO_MESSAGE: &str = "There is no message here.\nThe first line shows the whole output.";

pub(crate) struct TestPanel {
    pub is_shown: bool,
    /// Of the whole panel.
    pub focus: FocusHandle,
    list: List,
    chosen: Row,
    /// Renames since the tests were chosen. A new choice can be waiting for an answer when the previous run starts.
    pub moves: Option<Vec<(String, String)>>,
    /// The tool already knows the names from moves before this index.
    pub at_launch: usize,
    double_click: DoubleClick,
    /// What all tests have printed.
    pub output: Entity<Printout>,
    /// What the chosen test says.
    pub message: Entity<Printout>,
}

impl TestPanel {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            is_shown: false,
            focus: cx.focus_handle(),
            list: List::new(cx),
            chosen: Row::All,
            moves: None,
            at_launch: 0,
            double_click: DoubleClick::default(),
            output: cx.new(Printout::new),
            message: cx.new(Printout::new),
        }
    }

    /// Returns false if another file took the name. It can be run by name but has its own lines.
    pub fn follow_moves(&self, path: &mut String) -> bool {
        let mut same = true;
        for (from, to) in self.moves.iter().flatten().skip(self.at_launch) {
            if let Some(new) = crate::file_commands::destination(path, from, to) {
                *path = new;
            } else if Path::new(path).starts_with(to) {
                same = false;
            }
        }
        same
    }

    /// The watcher can combine several moves into one notice. A result belongs only to the original file.
    pub fn still_here(&self, path: &str) -> bool {
        if self.moves.as_ref().is_none_or(|moves| moves.len() == self.at_launch) {
            return true;
        }
        let mut current = path.to_owned();
        self.follow_moves(&mut current) && current == path
    }

    /// The one that is on the screen.
    pub fn shown_printout(&self) -> &Entity<Printout> {
        if self.chosen == Row::All { &self.output } else { &self.message }
    }
}

/// How a test ended.
pub(crate) fn sign_of(outcome: TestOutcome, theme: &Theme) -> Sign {
    match outcome {
        TestOutcome::Passed => ("tick", CHECK, theme.added),
        _ if is_failure(outcome) => ("cross", CROSS, theme.error),
        _ => ("line", MINUS, theme.faint_text),
    }
}

/// The same for the whole run. It has none while it can still pass.
fn sign_of_all(tests: &TestRun, theme: &Theme) -> Option<Sign> {
    if tests.results.has_failures() {
        return Some(sign_of(TestOutcome::Failed, theme));
    }
    if tests.results.count_with(TestOutcome::NotRun) > 0 {
        return Some(sign_of(TestOutcome::NotRun, theme));
    }
    let is_over = !tests.how.is_empty();
    let unclear = ("warning", WARNING, theme.warning);
    is_over.then_some(if tests.has_passed() { sign_of(TestOutcome::Passed, theme) } else { unclear })
}

/// `before` is what it stands before.
pub(crate) fn render_sign((name, lines, colour): Sign, before: &str) -> Div {
    div().debug_selector(|| format!("{name} before {before}")).child(icon(lines, SIZE, colour))
}

fn results_of(debugger: &Debugger) -> Option<&TestResults> {
    // Without a report, such as after a failed build, the output needs the room.
    debugger.tests.as_ref().filter(|tests| tests.how.is_empty() || tests.results.are_told()).map(|tests| &tests.results)
}

/// Showing it, and going through it with the keyboard.
impl Workspace {
    /// Shows the panel and gives it the keyboard, or hides it if it has that already.
    pub(crate) fn test_panel(&mut self, _: &ShowPanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.test_panel.is_shown && self.test_panel.focus.contains_focused(window, cx) {
            self.hide_test_panel(&HidePanel, window, cx);
        } else if self.store.is_some() {
            self.show_test_panel(window, cx);
            self.focus_tests(window, cx);
        }
    }

    pub(crate) fn show_test_panel(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.clear_place_below(window, cx);
        self.test_panel.is_shown = true;
        cx.notify();
    }

    fn focus_tests(&self, window: &mut Window, cx: &mut Context<Self>) {
        let output = self.test_panel.shown_printout().read(cx).editor.focus_handle(cx);
        let focus = if results_of(&self.debugger).is_some() { &self.test_panel.list.focus } else { &output };
        self.focus_panel(focus, window, cx);
    }

    /// Must be called when others were chosen. These can have a list for the first time, or none any more.
    pub(crate) fn new_tests_keep_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.test_panel.focus.contains_focused(window, cx) {
            self.focus_tests(window, cx);
        }
    }

    fn hide_test_panel(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.test_panel.is_shown = false;
        self.focus_document(window, cx);
        cx.notify();
    }

    fn leave_test_panel(&mut self, _: &LeavePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_document(window, cx);
    }

    /// Must be called when other tests take the place of the last ones.
    pub(crate) fn forget_chosen_test(&mut self) {
        self.test_panel.chosen = Row::All;
        let old = [NO_PLACE, NO_TEST, NOT_OF_NODE, NOT_READ, REPLACED, DOCS, ONLY_ONE, ONLY_PYTHON, SEVERAL];
        self.messages.retain(|message| !old.contains(&message.as_str()));
    }

    /// Shows the tests that a name stands for, so that the user can choose one to debug. Returns whether several are known.
    fn offer_tests(&mut self, scope: &TestScope, window: &Window, cx: &mut Context<Self>) -> bool {
        let (TestScope::Named { path, name }, Some(tests)) = (scope, &self.debugger.tests) else { return false };
        let Some(row) = tests.row_to_debug(path, name) else { return false };
        self.show_test_panel(window, cx);
        self.choose_test(row, cx);
        self.tell(SEVERAL.into(), cx);
        true
    }

    /// Does this before the start, if the last run has told of all of them and their file has not changed since.
    pub(crate) fn offer_known_tests(&mut self, scope: &TestScope, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let has_changed =
            |tests: &TestRun| matches!(scope, TestScope::Named { path, .. } if tests.may_have_changed(path));
        let knows_all = |tests: &TestRun| tests.results.is_whole() && !has_changed(tests);
        let is_offered = self.debugger.tests.as_ref().is_some_and(knows_all) && self.offer_tests(scope, window, cx);
        if is_offered {
            self.focus_tests(window, cx);
        }
        is_offered
    }

    /// Does this after the end, if several were found where one was to be debugged. The user may be typing, so the keyboard stays there.
    pub(crate) fn offer_found_tests(&mut self, window: &Window, cx: &mut Context<Self>) {
        let debugged = self.debugger.current_tests().filter(|tests| tests.selected.is_debugged);
        if let Some(scope) = debugged.map(|tests| tests.selected.scope.clone()) {
            self.offer_tests(&scope, window, cx);
        }
    }

    /// The chosen test keeps its place on the screen, even if others come above it. If the user has scrolled away from it, it stays away.
    pub(crate) fn add_test_results(&mut self, news: Vec<TestNews>) {
        let Some(tests) = self.debugger.tests.as_mut().filter(|_| self.debugger.is_testing) else { return };
        let chosen = self.test_panel.chosen;
        let top_of_chosen = |results: &TestResults| {
            let place = results.rows().position(|row| row == chosen).unwrap_or_default();
            (place, LINE * place as f32)
        };
        let (_, before) = top_of_chosen(&tests.results);
        news.into_iter().for_each(|news| tests.results.add(news, &tests.selected));
        let (place, after) = top_of_chosen(&tests.results);

        let mut scroll = self.test_panel.list.scroll.0.borrow_mut();
        // It can have been chosen since the list was last drawn.
        scroll.deferred_scroll_to_item.iter_mut().for_each(|wanted| wanted.item_index = place);
        let height = scroll.last_item_size.map_or(Pixels::ZERO, |size| size.item.height);
        let offset = scroll.base_handle.offset();
        let on_screen = before + offset.y;
        if (-LINE..height).contains(&on_screen) {
            let y = (on_screen - after).min(Pixels::ZERO);
            scroll.base_handle.set_offset(point(offset.x, y));
        }
    }

    fn choose_test(&mut self, row: Row, cx: &mut Context<Self>) {
        let Some(results) = results_of(&self.debugger) else { return };
        let place = results.rows().position(|other| other == row).unwrap_or_default();
        self.test_panel.list.scroll.scroll_to_item(place, ScrollStrategy::Nearest);
        if self.test_panel.chosen != row {
            let message = results.test(row).map_or("", |test| &test.message);
            let message = if message.is_empty() { NO_MESSAGE } else { message };
            self.test_panel.message.update(cx, |printout, cx| printout.show_text(message, cx));
            self.messages.retain(|message| message != NO_PLACE);
            self.test_panel.chosen = row;
        }
        cx.notify();
    }

    fn choose_test_beside(&mut self, choose: impl FnOnce(usize) -> usize, cx: &mut Context<Self>) {
        let Some(results) = results_of(&self.debugger) else { return };
        let place = results.rows().position(|row| row == self.test_panel.chosen).unwrap_or_default();
        let next = results.rows().nth(choose(place));
        self.choose_test(next.unwrap_or(self.test_panel.chosen), cx);
    }

    fn test_above(&mut self, _: &SelectAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.choose_test_beside(|place| place.saturating_sub(1), cx);
    }

    fn test_below(&mut self, _: &SelectBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.choose_test_beside(|place| place + 1, cx);
    }

    /// Goes to the chosen test in its file, or opens the chosen file.
    fn open_test(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        let Some(results) = results_of(&self.debugger) else { return };
        let place = match self.test_panel.chosen {
            Row::All => None,
            Row::Group(group) => Some((results.group(group).name.clone(), None)),
            row => results
                .test(row)
                .and_then(|test| test.place.clone())
                .map(|(path, line)| (path, Some(Goal::Point(Point { line, utf16: 0 })))),
        };
        if let Some((mut path, goal)) = place.filter(|(path, _)| Path::new(path).is_absolute()) {
            self.test_panel.follow_moves(&mut path);
            self.open_file(path, goal, window, cx);
        } else if self.test_panel.chosen != Row::All {
            self.tell(NO_PLACE.into(), cx);
        }
    }

    /// The tests that the chosen line stands for. `None` if their tool cannot run them without others.
    fn chosen_tests(&self, cx: &Context<Self>) -> Option<TestSelection> {
        let tests = self.debugger.tests.as_ref()?;
        let mut selected = self.reported_tests(tests, cx)?;
        if let TestScope::File(path) | TestScope::Named { path, .. } = &mut selected.scope {
            self.test_panel.follow_moves(path);
        }
        Some(selected)
    }

    fn reported_tests(&self, tests: &TestRun, cx: &Context<Self>) -> Option<TestSelection> {
        let Some(results) = results_of(&self.debugger) else { return Some(tests.selected.clone()) };
        let group = match self.test_panel.chosen {
            Row::All => return Some(tests.selected.clone()),
            Row::Group(group) | Row::Failed(group, _) | Row::Other(group, _) => results.group(group),
        };
        if tests.runner == TestRunner::Cargo {
            let target = protocol::cargo_group(&group.name).to_owned();
            if !target.contains(" · ") || target.contains(" · doc ") {
                return None;
            }
            let mut names = match results.test(self.test_panel.chosen) {
                Some(test) => vec![test.name.clone()],
                None if results.is_whole()
                    && matches!(tests.selected.scope, TestScope::All | TestScope::CargoTarget { .. }) =>
                {
                    Vec::new()
                }
                None => group.failed.iter().chain(&group.others).map(|test| test.name.clone()).collect(),
            };
            // A custom harness reports the target itself as "All of it", without a test name.
            names.retain(|name| !name.is_empty());
            if names.is_empty() {
                return Some(TestScope::CargoTarget { group: target, features: tests.features.clone() }.into());
            }
            return Some(TestScope::Cargo { group: target, names, features: tests.features.clone() }.into());
        }
        if results.unknown_caller || group.is_helper() {
            return Some(tests.selected.clone()); // The source can be a helper that registers nothing on its own.
        }
        let path = group.name.clone();
        let Some(test) =
            results.test(self.test_panel.chosen).filter(|test| !test.name.is_empty() && !test.name_repaired)
        else {
            return Some(TestScope::File(path).into());
        };
        if tests.runner != TestRunner::Node {
            return Some(TestScope::Named { path, name: test.name.clone() }.into());
        }
        let parent = group.outermost(test).filter(|parent| {
            // The reporter may have shortened this name, even before the first suite boundary.
            if parent.name_repaired || parent.name.encode_utf16().count() > protocol::LONGEST_NODE_NAME {
                return false;
            }
            // Until the report is complete, a missing parent can still be a test that finishes after its children.
            if !parent.around.is_empty() && !results.is_whole() {
                return false;
            }
            if parent.name == test.name {
                return true;
            }
            let Some((file, line)) = &parent.place else { return false };
            let Some((child_file, child_line)) = &test.place else { return false };
            file == child_file
                && !tests.may_have_changed(file)
                && self.test_panel.still_here(file)
                && self.position(file, cx).is_some_and(|i| {
                    self.editors[i].read(cx).contains_subtest(&parent.name, *line, *child_line, parent.is_suite)
                })
        });
        let Some(test) = parent else { return Some(TestScope::File(path).into()) };
        let scope = TestScope::Named { path, name: test.name.clone() };
        // A repaired suite reports its children, with no result at the suite's own line.
        let place = test.place.as_ref().filter(|_| !test.is_suite).map(|(path, line)| (path.clone(), Some(*line)));
        Some(TestSelection { around: test.around.clone(), place, ..scope.into() })
    }

    pub(crate) fn run_chosen_tests(&mut self, is_debugged: bool, window: &mut Window, cx: &mut Context<Self>) {
        match (self.debugger.tests.as_ref(), self.chosen_tests(cx)) {
            (Some(tests), _) if is_debugged && tests.runner != TestRunner::Pytest => self.tell(ONLY_PYTHON.into(), cx),
            (None, _) if is_debugged => self.tell(ONLY_ONE.into(), cx),
            (None, _) => self.run_all_tests(&RunAllTests, window, cx),
            (Some(tests), Some(mut selection)) => {
                selection.is_debugged = is_debugged;
                if let Some((path, line)) = &mut selection.place {
                    if !self.test_panel.follow_moves(path) {
                        *line = None;
                    }
                    selection.replaced = selection.replaced.or_else(|| tests.first_reads.get(path).cloned());
                    // A launch behind the stop question can clear the record of changes. Only its original tab can trace the line.
                    let saving = self.debugger.is_testing && matches!(self.debugger.state, State::Saving);
                    if saving || tests.may_have_changed(path) {
                        *line = self.position(path, cx).and_then(|i| {
                            let editor = &self.editors[i];
                            let old = if saving {
                                let (original, state) = tests.origin.as_ref()?;
                                (original == editor).then_some(*state)?
                            } else {
                                *tests.node_states.get(&editor.entity_id())?
                            };
                            let text = &editor.read(cx).document;
                            text.line_between((*line)?, old, text.state())
                        });
                    }
                }
                self.run_tests(tests.runner, selection, window, cx);
            }
            (Some(_), None) => self.tell(DOCS.into(), cx),
        }
    }
}

/// Drawing it.
impl Workspace {
    pub(crate) fn render_test_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = results_of(&self.debugger).map(TestResults::row_count);
        if count.is_none() && self.test_panel.list.focus.is_focused(window) {
            self.focus_tests(window, cx); // The list has just gone.
        }
        let is_outdated = self.debugger.tests.as_ref().is_some_and(TestRun::is_outdated);
        let list = count.map(|count| {
            let list = self.render_tests(count, cx).flex_none().w(relative(0.45));
            list.border_r_1().border_color(rgb(theme(cx).border)).when(is_outdated, |list| list.opacity(FADED))
        });
        let (printout, is_searched) = self.render_printout(self.test_panel.shown_printout(), window, cx);
        let notes = match &self.debugger.tests {
            Some(tests) => tests.notes(),
            None => vec!["No tests have run yet. Shift+F10 runs all of them.".into()],
        };
        // The command belongs to the whole output. There, it takes no room from the list.
        let command = self.debugger.tests.as_ref().and_then(|tests| tests.command.clone());
        let command = command.filter(|_| self.test_panel.chosen == Row::All);
        let output = div().flex_1().min_w_0().h_full().flex().flex_col();
        let output = output.children(command.map(|command| note(command).flex_none().px(px(18.0))));
        let content = div().flex_1().min_h_0().flex().children(list).child(output.child(printout.flex_1().min_h_0()));
        let content = div().flex_1().min_h_0().flex().flex_col().child(render_notes(notes)).child(content);
        self.render_lower_panel(self.render_test_title(is_outdated, window, cx), content, window, cx)
            .when(is_searched, |panel| panel.min_h_auto())
            .key_context(keys::TESTS)
            .track_focus(&self.test_panel.focus)
            .on_action(cx.listener(Self::hide_test_panel))
            .on_action(cx.listener(Self::leave_test_panel))
    }

    fn render_test_title(&self, is_outdated: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let title =
            div().debug_selector(|| "lower title:Tests".into()).font_weight(FontWeight::SEMIBOLD).child("Tests");
        let run =
            sign_button("tests", "Run all tests", Some(&RunAllTests), icon(TESTS, px(16.0), theme.accent), false, cx)
                .size(LINE)
                .rounded_md()
                .on_click(cx.listener(|workspace, _, window, cx| workspace.run_all_tests(&RunAllTests, window, cx)));
        // Elsewhere, the key is for the test at the caret.
        let has_keys = self.test_panel.focus.contains_focused(window, cx);
        let key = has_keys.then_some(&RunTest as &dyn Action);
        let again = self.debugger.tests.as_ref().map(|tests| {
            let what = if self.test_panel.chosen == Row::All && !matches!(tests.selected.scope, TestScope::File(_)) {
                // A file's label follows renames. Reuse the others without copying thousands of Cargo test names.
                Some(tests.what.clone())
            } else if let (TestRunner::Cargo, Row::Group(group), Some(results)) =
                (tests.runner, self.test_panel.chosen, results_of(&self.debugger))
            {
                let name = &results.group(group).name;
                (!name.contains(" · doc ")).then(|| name.clone())
            } else {
                self.chosen_tests(cx).map(|selected| self.name_of_tests(&selected.scope))
            };
            let name = what.as_ref().map_or(DOCS.into(), |what| format!("Run again: {what}"));
            sign_button("tests again", name, key, icon(RUN, px(16.0), theme.accent), false, cx)
                .size(LINE)
                .rounded_md()
                .when(what.is_none(), |button| button.opacity(0.4))
                .on_click(cx.listener(|workspace, _, window, cx| workspace.run_chosen_tests(false, window, cx)))
        });
        let debug = self.debugger.tests.as_ref().map(|tests| {
            let chosen = (tests.runner == TestRunner::Pytest).then(|| self.chosen_tests(cx)).flatten();
            let (can_debug, name) = match chosen.map(|chosen| chosen.scope) {
                Some(TestScope::Named { name, .. }) => (true, format!("Debug: {name}")),
                Some(_) => (false, ONLY_ONE.into()),
                None => (false, ONLY_PYTHON.into()),
            };
            let key = has_keys.then_some(&DebugTest as &dyn Action);
            sign_button("debug test", name, key, icon(START, px(16.0), theme.accent), false, cx)
                .size(LINE)
                .rounded_md()
                .when(!can_debug, |button| button.opacity(0.4))
                .on_click(cx.listener(|workspace, _, window, cx| workspace.run_chosen_tests(true, window, cx)))
        });
        let stop = self.debugger.is_testing.then(|| self.stop_button("stop tests", cx));
        let buttons = div().flex_none().flex().child(run).children(again).children(debug).children(stop);
        let sign = self.debugger.tests.as_ref().and_then(|tests| sign_of_all(tests, theme));
        let mut why = self.debugger.tests_doing();
        if is_outdated {
            why += ", out of date";
        }
        why += &self.debugger.tests.as_ref().map(TestRun::of_what).unwrap_or_default();
        let sign = sign.map(|sign| render_sign(sign, "all").when(is_outdated, |sign| sign.opacity(FADED)));
        let why = div().debug_selector(|| format!("why:{why}")).min_w_0().truncate().child(why);
        let why = div().min_w_0().flex().items_center().gap_2().children(sign).child(why);
        div().min_w_0().flex().items_center().gap_3().child(title).child(buttons).child(why)
    }

    fn render_tests(&self, count: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let rows = cx.processor(|workspace, range: Range<usize>, window, cx| {
            let Some(results) = results_of(&workspace.debugger) else { return Vec::new() };
            let rows = results.rows().enumerate().skip(range.start).take(range.len());
            rows.map(|(index, row)| workspace.render_test(results, index, row, window, cx)).collect()
        });
        self.render_list("tests", "Results of the tests", &self.test_panel.list, count, rows)
            .role(Role::ListBox)
            .on_action(cx.listener(Self::test_above))
            .on_action(cx.listener(Self::test_below))
            .on_action(cx.listener(Self::open_test))
    }

    fn render_test(
        &self,
        results: &TestResults,
        index: usize,
        row: Row,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = theme(cx);
        let (name, state, sign) = match row {
            // The title of the panel says how it ended.
            Row::All => {
                (self.debugger.tests.as_ref().map(|tests| tests.what.clone()).unwrap_or_default(), String::new(), None)
            }
            Row::Group(group) => {
                let group = results.group(group);
                (self.path_inside(&group.name), group.sum(), None)
            }
            Row::Failed(..) | Row::Other(..) => {
                let TestResult { name, outcome, microseconds, .. } = results.test(row).expect("this row has a test");
                let name = if name.is_empty() { "All of it" } else { name };
                let time = Duration::from_micros(*microseconds);
                // Less says nothing, also about a test that did not run.
                let time = (time >= Duration::from_millis(1)).then(|| format!(", {}", time_in_words(time)));
                let state = in_words(*outcome).to_owned() + &time.unwrap_or_default();
                (name.into(), state, Some(sign_of(*outcome, theme)))
            }
        };
        let is_failure = results.test(row).is_some_and(|test| is_failure(test.outcome));
        let is_chosen = row == self.test_panel.chosen;
        let has_keyboard = is_chosen && self.test_panel.list.focus.is_focused(window);
        let label = if state.is_empty() { name.clone() } else { format!("{name}: {state}") };
        let has_room = window.viewport_size().width >= WIDE;
        let sign = sign.map(|sign| render_sign(sign, &label));
        let (pressed, clicked) = (label.clone(), label.clone());
        line(line_id(index, &label), is_chosen, has_keyboard, cx)
            .debug_selector(|| format!("{}:{label}", if is_chosen { "chosen test" } else { "test" }))
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(is_chosen)
            .gap_2()
            .px(px(9.0)) // Below the title and the notes.
            .when(sign.is_some(), |row| row.pl(px(19.0)))
            .children(sign)
            // Names differ at their end: the method, its parameters, or the file. They give way to the state, but not wholly.
            .child(div().min_w(px(60.0)).flex_1().truncate().text_ellipsis_start().child(with_keycaps(name)))
            .children(has_room.then(|| {
                let colour = rgb(if is_failure { theme.error } else { theme.faint_text });
                let place = div().debug_selector(|| format!("state:{state}")).min_w_0();
                place.truncate().text_color(colour).child(state)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event, _, _| workspace.test_panel.double_click.press(&pressed, event)),
            )
            .on_click(cx.listener(move |workspace, event: &ClickEvent, window, cx| {
                window.focus(&workspace.test_panel.list.focus, cx);
                workspace.choose_test(row, cx);
                if workspace.test_panel.double_click.is_over(&clicked, event) {
                    workspace.open_test(&OpenSelected, window, cx);
                }
            }))
    }
}
