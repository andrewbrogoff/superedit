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
use crate::test_run::{NO_TEST, TestRun};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    AnyElement, App, Bounds, Canvas, Context, Div, Entity, Pixels, Stateful, Window, canvas, div, point, prelude::*,
};
use protocol::{TestRunner, TestScope};
use std::ops::Range;
use text::Buffer;

/// How many columns the signs take. They lie between the line numbers and the bar for changed lines.
pub(crate) const SIGN_COLUMNS: usize = 2;

/// What looks like a test or a class of tests.
struct LikelyTest {
    /// As pytest calls it, such as `TestPrices::test_total`.
    name: String,
    /// All of it, with its decorators.
    place: Range<usize>,
    /// Where its own name is.
    sign_at: usize,
}

/// Whether pytest looks for tests in a file with this name. `tests.py` and names that end in `_tests` are for Django, whose projects have
/// them in their settings.
pub(crate) fn may_have_tests(path: &str) -> bool {
    let stem = name_of(Some(path)).strip_suffix(".py");
    stem.is_some_and(|stem| {
        stem.starts_with("test_") || stem == "tests" || stem.ends_with("_test") || stem.ends_with("_tests")
    })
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
                    let field = |field| {
                        node.child_by_field_name(field)
                            .map(|part| (part.start_byte(), start_of(text, part.byte_range())))
                    };
                    let is_test = |(_, name): &(usize, String)| {
                        let of_unittest = || field("superclasses").is_some_and(|(_, names)| names.contains("TestCase"));
                        if is_class { name.starts_with("Test") || of_unittest() } else { name.starts_with("test") }
                    };
                    let test = field("name").filter(is_test);
                    let is_test_class = is_class && test.is_some();
                    if let Some((sign_at, name)) = test {
                        let name =
                            around.last().map_or(name.clone(), |class| format!("{}::{name}", found[*class].name));
                        let decorated = node.parent().filter(|parent| parent.kind() == "decorated_definition");
                        if is_class {
                            around.push(found.len());
                        }
                        found.push(LikelyTest { name, place: decorated.unwrap_or(node).byte_range(), sign_at });
                    }
                    is_test_class
                }
                // A test can also be below an `if` or a `try`. Expressions are not looked into, because they can be very large.
                "module" | "ERROR" | "block" | "decorated_definition" => true,
                kind => kind.ends_with("_statement") || kind.ends_with("_clause"),
            };
            if !(has_more && cursor.goto_first_child_for_byte(part.start).is_some()) {
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        return found;
                    }
                }
            }
            if cursor.node().start_byte() > part.end {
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

    /// The tests whose names are in view, each with its line and the place for its sign.
    fn tests_in_view(&self) -> Vec<(u32, TestScope, Bounds<Pixels>)> {
        let Screen { rows, test_signs, line_height, .. } = &self.screen;
        let (Some(path), Some(first), Some(last)) = (self.document.path(), rows.first(), rows.last()) else {
            return Vec::new();
        };
        let tests = self.likely_tests(first.start..last.start + last.line.len());
        let in_view = tests.into_iter().filter_map(|test| {
            let line = self.document.point(test.sign_at)?.line;
            let row = rows.iter().find(|row| row.is_first && row.number == line)?;
            let end = point(test_signs.end, row.top + *line_height);
            let place = Bounds::from_corners(point(test_signs.start, row.top), end);
            Some((line, TestScope::Named { path: path.into(), name: test.name }, place))
        });
        in_view.collect()
    }

    /// The smallest test around the caret, or else the class, or else the whole file. `None` if this is no file with tests.
    fn tests_at_caret(&self) -> Option<TestScope> {
        let path = self.document.path().filter(|path| may_have_tests(path))?.to_owned();
        let line = self.whole_line(self.line_of(self.lead().head));
        // One that starts right after the line is found too.
        let test = self.likely_tests(line.clone()).into_iter().rfind(|test| test.place.start < line.end);
        Some(match test {
            Some(LikelyTest { name, .. }) => TestScope::Named { path, name },
            None => TestScope::File(path),
        })
    }
}

/// Lies over the text and shows the signs. This must come after the text, which knows the places only once it was laid out.
pub(crate) fn test_signs(editor: Entity<Editor>, cx: &mut Context<Workspace>) -> Canvas<AnyElement> {
    let workspace = cx.entity();
    let prepare = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let tests = editor.read(cx).tests_in_view();
        let signs = workspace.update(cx, |workspace, cx| {
            let sign = |(line, test, mut place): (u32, TestScope, Bounds<Pixels>)| {
                place.origin -= bounds.origin;
                workspace.render_test_sign(line, test, place, cx)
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
        match self.editor().and_then(|editor| editor.read(cx).tests_at_caret()) {
            Some(scope) => self.run_tests(TestRunner::Pytest, scope, window, cx),
            None => self.tell(NO_TEST.into(), cx),
        }
    }

    fn render_test_sign(
        &self,
        line: u32,
        test: TestScope,
        place: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let run = self.debugger.tests.as_ref();
        let became = run.and_then(|run| run.became(&test));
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
                workspace.run_tests(TestRunner::Pytest, test.clone(), window, cx);
            }))
    }
}
