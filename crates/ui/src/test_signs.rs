//! The signs beside the tests of a Python file: a click runs one, and after a run the sign shows by its shape what became of it.
//!
//! Which functions are tests is only known once pytest has looked at them. Until then the names decide, by the rules that pytest has without
//! any settings. They are looked up in the tree that gives the text its colours, only for the lines in view, and anew for each frame. So a
//! sign is always at the line of its own test, and there is nothing to move along with an edit. `test_run` knows what became of each.

use crate::button::{line_id, sign_button};
use crate::document::name_of;
use crate::drawing::Screen;
use crate::editor::Editor;
use crate::highlight::{Highlighter, Language, start_of};
use crate::icon::RUN;
use crate::keys::RunTest;
use crate::test_panel::{FADED, render_sign, sign_of};
use crate::test_run::{NO_TEST, NOT_READ, REPLACED, TestRun};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    AnyElement, App, Bounds, Canvas, Context, Div, Entity, Pixels, Stateful, Window, canvas, div, point, prelude::*,
};
use protocol::{LONGEST_PYTEST_NAME, TestOutcome, TestRunner, TestScope};
use std::ops::Range;
use text::Buffer;

/// How many columns the signs take. They lie between the line numbers and the bar for changed lines.
pub(crate) const SIGN_COLUMNS: usize = 2;

/// What looks like a test or a class of tests.
struct LikelyTest {
    /// As pytest calls it, such as `TestPrices::test_total`, or absent if too long to run alone.
    name: Option<String>,
    /// All of it, with its decorators.
    place: Range<usize>,
    /// Where its own name is.
    sign_at: usize,
    /// The module or block in which it stands, such as the body of a class or one branch of an `if`.
    parent: Range<usize>,
}

/// Whether pytest looks for tests in a file with this name. `tests.py` and names that end in `_tests` are for Django, whose projects have
/// them in their settings.
pub(crate) fn may_have_tests(path: &str) -> bool {
    let stem = name_of(Some(path)).strip_suffix(".py");
    stem.is_some_and(|stem| {
        stem.starts_with("test_") || stem == "tests" || stem.ends_with("_test") || stem.ends_with("_tests")
    })
}

/// A test beside which a sign is to be drawn.
struct Signed {
    /// The line of its name.
    line: u32,
    test: TestScope,
    became: Option<(TestOutcome, String)>,
    place: Bounds<Pixels>,
}

/// A prefix can name a different test. Refuse a long name instead of cutting it short.
fn test_name(text: &Buffer, place: Range<usize>, class: Option<&LikelyTest>) -> Option<String> {
    let mut name = text.short_slice(place, LONGEST_PYTEST_NAME)?;
    if let Some(class) = class {
        name = format!("{}::{name}", class.name.as_ref()?);
        return (name.chars().count() <= LONGEST_PYTEST_NAME).then_some(name);
    }
    Some(name)
}

impl Highlighter {
    /// The tests that reach into a part of the text, from top to bottom. A class comes before what is in it.
    fn likely_tests(&self, text: &Buffer, part: Range<usize>) -> Vec<LikelyTest> {
        let mut found: Vec<LikelyTest> = Vec::new();
        let Some(tree) = self.tree.as_ref().filter(|_| self.language == Language::Python) else { return found };
        // The classes around the current place, by their number in `found`.
        let mut around: Vec<usize> = Vec::new();
        let mut cursor = tree.walk();
        loop {
            let node = cursor.node();
            while around.pop_if(|class| found[*class].place.end <= node.start_byte()).is_some() {}
            let has_more = match node.kind() {
                kind @ ("class_definition" | "function_definition") => {
                    let is_class = kind == "class_definition";
                    let test = node.child_by_field_name("name").filter(|part| {
                        let prefix = if is_class { "Test" } else { "test" };
                        let start = part.start_byte();
                        let end = part.end_byte().min(start + prefix.len());
                        text.slice(start..end).as_deref() == Some(prefix)
                            || is_class
                                && node
                                    .child_by_field_name("superclasses")
                                    .is_some_and(|bases| start_of(text, bases.byte_range()).contains("TestCase"))
                    });
                    let is_test_class = is_class && test.is_some();
                    if let Some(part) = test {
                        let sign_at = part.start_byte();
                        let name = test_name(text, part.byte_range(), around.last().map(|class| &found[*class]));
                        let decorated = node.parent().filter(|parent| parent.kind() == "decorated_definition");
                        if is_class {
                            around.push(found.len());
                        }
                        let whole = decorated.unwrap_or(node);
                        let parent = whole.parent().unwrap_or(whole).byte_range();
                        found.push(LikelyTest { name, place: whole.byte_range(), sign_at, parent });
                    }
                    is_test_class
                }
                // A test can also be below an `if` or a `try`. Expressions are not looked into, because they can be very large.
                "module" | "ERROR" | "block" => true,
                // The part can end in a decorator, for example if the caret is there. That belongs to the test too.
                "decorated_definition" if cursor.goto_last_child() => continue,
                kind => kind.ends_with("_statement") || kind.ends_with("_clause"),
            };
            if !(has_more && cursor.goto_first_child_for_byte(part.start).is_some()) {
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        return found;
                    }
                }
            }
            if cursor.node().start_byte() >= part.end {
                return found;
            }
        }
    }
}

impl Editor {
    /// Whether there is a column for signs beside the text.
    pub(crate) fn has_test_signs(&self) -> bool {
        self.document.path().is_some_and(may_have_tests)
    }

    fn likely_tests(&self, part: Range<usize>) -> Vec<LikelyTest> {
        let known = self.highlighter.as_ref().filter(|_| self.has_test_signs());
        known.map_or(Vec::new(), |known| known.likely_tests(&self.document, part))
    }

    /// Whether what ran in a line can be this test. A file can have several of one name, such as in the branches of an `if`, and only one of
    /// them ran. A test can also come from elsewhere, for example from the class above that of the test.
    fn can_be(&self, test: &LikelyTest, line: u32) -> bool {
        // Until the text is read again after an edit, a place can be inside of a character. That has no line.
        let line_at = |place| self.document.point(place).map(|point| point.line);
        let is_inside = (line_at(test.place.start)..=line_at(test.place.end)).contains(&Some(line));
        is_inside || !self.likely_tests(self.whole_line(line)).iter().any(|other| other.name == test.name)
    }

    /// The tests whose names are in view.
    fn tests_in_view(&self, run: Option<&TestRun>) -> Vec<Signed> {
        let Screen { rows, test_signs, line_height, .. } = &self.screen;
        let (Some(path), Some(first), Some(last)) = (self.document.path(), rows.first(), rows.last()) else {
            return Vec::new();
        };
        let tests = self.likely_tests(self.whole_line(first.number).start..self.whole_line(last.number).end);
        let in_view = tests.into_iter().filter_map(|test| {
            let line = self.document.point(test.sign_at)?.line;
            let row = rows.iter().find(|row| row.is_first && row.number == line)?;
            let end = point(test_signs.end, row.top + *line_height);
            let place = Bounds::from_corners(point(test_signs.start, row.top), end);
            let scope = TestScope::Named { path: path.into(), name: test.name.clone()? };
            let became = run.and_then(|run| run.became(&scope, |line| self.can_be(&test, line)));
            Some(Signed { line, test: scope, became, place })
        });
        in_view.collect()
    }

    /// The smallest test around a line, or else the class, or else the whole file. If nothing can be run, this says why.
    fn tests_around(&self, line: u32) -> Result<TestScope, &'static str> {
        let path = self.document.path().filter(|path| may_have_tests(path)).ok_or(NO_TEST)?.to_owned();
        if !self.highlighter.as_ref().is_some_and(Highlighter::is_read) {
            return Err(NOT_READ);
        }
        // pytest would run the later one. This looks through the rest of the file, so it is not done for each sign that is drawn.
        let is_replaced = |test: &LikelyTest| {
            let later = self.likely_tests(test.place.end..self.document.len());
            // A definition after an `if` replaces one in either branch, but the branches do not replace each other.
            later.iter().any(|other| other.name == test.name && other.parent.contains(&test.sign_at))
        };
        let around = self.likely_tests(self.whole_line(line));
        let Some(test) = around.last() else { return Ok(TestScope::File(path)) };
        let name = test.name.as_ref().ok_or("The name of this test is too long to run it alone. Run its file.")?;
        if around.iter().any(is_replaced) {
            return Err(REPLACED);
        }
        Ok(TestScope::Named { path, name: name.clone() })
    }
}

/// Lies over the text and shows the signs. This must come after the text, which knows the places only once it was laid out.
pub(crate) fn test_signs(editor: Entity<Editor>, cx: &mut Context<Workspace>) -> Canvas<AnyElement> {
    let workspace = cx.entity();
    let prepare = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let tests = editor.read(cx).tests_in_view(workspace.read(cx).debugger.tests.as_ref());
        let signs = workspace.update(cx, |workspace, cx| {
            let sign = |mut test: Signed| {
                test.place.origin -= bounds.origin;
                workspace.render_test_sign(test, cx)
            };
            tests.into_iter().map(sign).collect::<Vec<_>>()
        });
        let mut signs = div().size_full().relative().overflow_hidden().children(signs).into_any_element();
        signs.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
        signs
    };
    canvas(prepare, |_, mut signs, window, cx| signs.paint(window, cx)).absolute().top_0().left_0().size_full()
}

impl Workspace {
    /// Runs the test at the caret, or what is chosen in the panel if that has the keyboard.
    pub(crate) fn run_test(&mut self, _: &RunTest, window: &mut Window, cx: &mut Context<Self>) {
        if self.test_panel.focus.contains_focused(window, cx) {
            return self.run_chosen_tests(window, cx);
        }
        let editor = self.editor().map(|editor| editor.read(cx));
        self.run_tests_around(editor.map_or(0, |editor| editor.line_of(editor.lead().head)), window, cx);
    }

    fn run_tests_around(&mut self, line: u32, window: &mut Window, cx: &mut Context<Self>) {
        match self.editor().map_or(Err(NO_TEST), |editor| editor.read(cx).tests_around(line)) {
            Ok(scope) => self.run_tests(TestRunner::Pytest, scope, window, cx),
            Err(why) => self.tell(why.into(), cx),
        }
    }

    fn render_test_sign(&self, test: Signed, cx: &mut Context<Self>) -> Stateful<Div> {
        let Signed { line, test, became, place } = test;
        let run = self.debugger.tests.as_ref();
        let is_faded = became.is_some() && run.is_some_and(TestRun::is_outdated);
        let name = self.name_of_tests(&test);
        let id = line_id(line as usize, &name);
        let (label, sign) = match became {
            Some((outcome, words)) => {
                let outdated = if is_faded { ", out of date" } else { "" };
                (format!("{name}: {words}{outdated}. Run again"), sign_of(outcome, theme(cx)))
            }
            None => (format!("Run {name}"), ("triangle", RUN, theme(cx).accent)),
        };
        sign_button(id, label, None, render_sign(sign, &name), false, cx)
            .tab_stop(false) // There can be one in each line, and the keyboard has a key for this.
            .block_mouse_except_scroll()
            .absolute()
            .left(place.left())
            .top(place.top())
            .w(place.size.width)
            .h(place.size.height)
            .rounded_sm()
            .when(is_faded, |sign| sign.opacity(FADED))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                workspace.run_tests_around(line, window, cx);
            }))
    }
}
