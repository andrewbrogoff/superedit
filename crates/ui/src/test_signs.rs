//! The signs beside the tests of a Python or JavaScript file: a click runs one, and after a run the sign shows by its shape what became
//! of it.
//!
//! Which functions are tests is only known once pytest or Node has looked at them. Until then names decide: in Python by the rules that
//! pytest has without any settings, in JavaScript those of the functions in `node:test`. They are looked up in the tree that gives the text
//! its colours, only for the lines in view, and anew for each frame. So a sign is always at the line of its own test, and there is nothing
//! to move along with an edit. `test_run` knows what became of each.

use crate::button::{line_id, sign_button};
use crate::document::name_of;
use crate::drawing::Screen;
use crate::editor::Editor;
use crate::highlight::{Highlighter, Language, start_of};
use crate::icon::RUN;
use crate::keys::RunTest;
use crate::test_panel::{FADED, render_sign, sign_of};
use crate::test_results::NODE;
use crate::test_run::{NAMELESS, NO_TEST, NOT_OF_NODE, NOT_READ, REPLACED, TestRun};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    AnyElement, App, Bounds, Canvas, Context, Div, Entity, Pixels, Stateful, Window, canvas, div, point, prelude::*,
};
use protocol::{TestOutcome, TestRunner, TestScope};
use std::ops::Range;
use std::path::Path;
use text::Buffer;
use tree_sitter::Node;

/// How many columns the signs take. They lie between the line numbers and the bar for changed lines.
pub(crate) const SIGN_COLUMNS: usize = 2;

/// How many characters of a file are searched for `node:test`. What a file needs stands at its start, below a licence at most.
const START: usize = 10_000;

/// The names of longer ones are not looked at. No tool would take them.
const LONGEST: usize = 1000;

/// What looks like a test, a class of tests or a suite.
struct LikelyTest {
    /// As pytest or Node calls it, such as `TestPrices::test_total` or `prices > total`. Empty if only a run can tell.
    name: String,
    /// All of it, with its decorators.
    place: Range<usize>,
    /// Where its own name is.
    sign_at: usize,
    /// The number of the node in which it stands, such as the text of a class or one branch of an `if`.
    parent: Option<usize>,
}

/// Which tool looks for tests in a file with this path in the open folder. `tests.py` and names that end in `_tests` are for Django, whose
/// projects have them in their settings.
pub(crate) fn tool_for(path: &str) -> Option<TestRunner> {
    let (stem, ending) = name_of(Some(path)).rsplit_once('.')?;
    let ends_with = |ends: &[&str]| ends.iter().any(|end| stem.ends_with(end));
    if ending == "py" {
        let is_test = stem.starts_with("test_") || stem == "tests" || ends_with(&["_test", "_tests"]);
        return is_test.then_some(TestRunner::Pytest);
    }
    let mut folders = Path::new(path).parent()?.iter();
    let is_test = stem == "test" || stem.starts_with("test-") || ends_with(&[".test", "-test", "_test"]);
    (is_of_node(path) && (is_test || folders.any(|folder| folder == "test"))).then_some(TestRunner::Node)
}

/// Whether Node runs files with this ending. Newer ones also run TypeScript.
fn is_of_node(path: &str) -> bool {
    let ending = path.rsplit_once('.').map(|(_, ending)| ending);
    ending.is_some_and(|ending| ["js", "mjs", "cjs", "ts", "mts", "cts"].contains(&ending))
}

/// What a call such as `describe.only('prices', …)` makes, if that is a test of Node: whether it is a suite, and its name.
fn test_of_node(text: &Buffer, call: Node) -> Option<(bool, String)> {
    let called = start_of(text, call.child_by_field_name("function")?.byte_range());
    let (function, how) = called.split_once('.').unwrap_or((&called, ""));
    let is_suite = ["describe", "suite"].contains(&function);
    let is_test = is_suite || ["test", "it"].contains(&function);
    let name = call.child_by_field_name("arguments").and_then(|arguments| arguments.named_child(0));
    let name = name.and_then(|name| plain_text(text, name)).unwrap_or_default();
    (is_test && ["", "only", "skip", "todo"].contains(&how)).then_some((is_suite, name))
}

/// What a text in the code of JavaScript stands for. `None` if it is put together, or has a sign that is written in a rare way.
fn plain_text(text: &Buffer, node: Node) -> Option<String> {
    let is_text = ["string", "template_string"].contains(&node.kind()) && node.byte_range().len() <= LONGEST;
    let parts = node.named_children(&mut node.walk()).collect::<Vec<_>>();
    let read = |part: Node| {
        let written = start_of(text, part.byte_range());
        Some(match (part.kind(), &*written) {
            ("string_fragment", _) => written,
            ("escape_sequence", r"\n") => "\n".into(),
            ("escape_sequence", r"\t") => "\t".into(),
            ("escape_sequence", r"\'" | r#"\""# | r"\`" | r"\\") => written[1..].into(),
            _ => return None,
        })
    };
    is_text.then(|| parts.into_iter().map(read).collect())?
}

/// A test beside which a sign is to be drawn.
struct Signed {
    /// The line of its name.
    line: u32,
    test: TestScope,
    became: Option<(TestOutcome, String)>,
    place: Bounds<Pixels>,
}

impl Highlighter {
    /// The tests that reach into a part of the text, from top to bottom. A class or suite comes before what is in it.
    fn likely_tests(&self, text: &Buffer, part: Range<usize>) -> Vec<LikelyTest> {
        let mut found: Vec<LikelyTest> = Vec::new();
        let is_known = matches!(self.language, Language::Python | Language::JavaScript);
        let Some(tree) = self.tree.as_ref().filter(|_| is_known) else { return found };
        // The classes and suites around the current place, by their number in `found`.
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
                        let whole = decorated.unwrap_or(node);
                        let parent = whole.parent().map(|parent| parent.id());
                        found.push(LikelyTest { name, place: whole.byte_range(), sign_at, parent });
                    }
                    is_test_class
                }
                "call_expression" => {
                    let test = test_of_node(text, node);
                    let is_suite = matches!(test, Some((true, _)));
                    if let Some((_, mut name)) = test {
                        if let Some(suite) = around.last().map(|suite| &found[*suite].name)
                            && !name.is_empty()
                        {
                            name = if suite.is_empty() { String::new() } else { format!("{suite}{NODE}{name}") };
                        }
                        if is_suite {
                            around.push(found.len());
                        }
                        let place = node.byte_range();
                        found.push(LikelyTest { name, sign_at: place.start, place, parent: None });
                    }
                    // Node finds a test inside of another one only together with that.
                    is_suite
                }
                // Here is what a suite does.
                "arguments" | "arrow_function" | "function_expression" => true,
                // A test can also be below an `if` or a `try`. Expressions are not looked into, because they can be very large.
                "module" | "program" | "ERROR" | "block" | "statement_block" | "await_expression" => true,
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
    /// The tool that can run this file. The tests of other tools for JavaScript look the same, but Node's own need `node:test`.
    fn test_tool(&self) -> Option<TestRunner> {
        let path = self.document.path()?;
        if !is_of_node(path) {
            return tool_for(path);
        }
        let start: String = self.document.characters_after(0).take(START).collect();
        ["'node:test'", "\"node:test\""].iter().any(|name| start.contains(name)).then_some(TestRunner::Node)
    }

    /// Whether there is a column for signs beside the text. superedit cannot read TypeScript yet, so it only runs such a file as a whole.
    pub(crate) fn has_test_signs(&self) -> bool {
        self.highlighter.is_some() && self.test_tool().is_some()
    }

    fn likely_tests(&self, part: Range<usize>) -> Vec<LikelyTest> {
        self.highlighter.as_ref().map_or(Vec::new(), |known| known.likely_tests(&self.document, part))
    }

    /// Whether what ran in a line can be this test. A file can have several of one name, such as in the branches of an `if`, and only one of
    /// them ran. A test can also come from elsewhere, for example from the class above that of the test, or with Node from a function that
    /// several suites call. But Node takes no test from one place in the code to another.
    fn can_be(&self, test: &LikelyTest, line: u32) -> bool {
        // Until the text is read again after an edit, a place can be inside of a character. That has no line.
        let line_at = |place| self.document.point(place).map(|point| point.line);
        let is_inside = (line_at(test.place.start)..=line_at(test.place.end)).contains(&Some(line));
        let is_of_node = self.highlighter.as_ref().is_some_and(|known| known.language == Language::JavaScript);
        let is_another =
            |other: &LikelyTest| other.name == test.name || is_of_node && !other.place.contains(&test.place.start);
        is_inside || !self.likely_tests(self.whole_line(line)).iter().any(is_another)
    }

    /// The tests whose names are in view.
    fn tests_in_view(&self, run: Option<&TestRun>) -> Vec<Signed> {
        let Screen { rows, test_signs, line_height, .. } = &self.screen;
        let (Some(path), Some(first), Some(last)) = (self.document.path(), rows.first(), rows.last()) else {
            return Vec::new();
        };
        if test_signs.is_empty() {
            return Vec::new();
        }
        let tests = self.likely_tests(self.whole_line(first.number).start..self.whole_line(last.number).end);
        let in_view = tests.into_iter().filter_map(|test| {
            let line = self.document.point(test.sign_at)?.line;
            let row = rows.iter().find(|row| row.is_first && row.number == line)?;
            let end = point(test_signs.end, row.top + *line_height);
            let place = Bounds::from_corners(point(test_signs.start, row.top), end);
            let scope = match &test.name {
                name if name.is_empty() => TestScope::File(path.into()),
                name => TestScope::Named { path: path.into(), name: name.clone() },
            };
            let became = run.and_then(|run| run.became(&scope, |line| self.can_be(&test, line)));
            Some(Signed { line, test: scope, became, place })
        });
        in_view.collect()
    }

    /// The smallest test around a line, or else the class or suite, or else the whole file. If nothing can be run, this says why.
    fn tests_around(&self, line: u32) -> Result<(TestRunner, TestScope), &'static str> {
        let path = self.document.path().ok_or(NO_TEST)?.to_owned();
        let runner = self.test_tool().ok_or(if is_of_node(&path) { NOT_OF_NODE } else { NO_TEST })?;
        if self.highlighter.as_ref().is_some_and(|known| !known.is_read()) {
            return Err(NOT_READ);
        }
        // pytest would run the later one. This looks through the rest of the file, so it is not done for each sign that is drawn.
        let is_replaced = |test: &LikelyTest| {
            let later = self.likely_tests(test.place.end..self.document.len());
            later.iter().any(|other| other.parent == test.parent && other.name == test.name)
        };
        let mut around = self.likely_tests(self.whole_line(line));
        if runner == TestRunner::Pytest && around.iter().any(is_replaced) {
            return Err(REPLACED);
        }
        let scope = match around.pop() {
            Some(LikelyTest { name, .. }) if name.is_empty() => return Err(NAMELESS),
            Some(LikelyTest { name, .. }) => TestScope::Named { path, name },
            None => TestScope::File(path),
        };
        Ok((runner, scope))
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
            Ok((runner, scope)) => self.run_tests(runner, scope, window, cx),
            Err(NAMELESS) => self.offer_file(window, cx),
            Err(why) => self.tell(why.into(), cx),
        }
    }

    /// Node finds a test by its name, so it cannot run one alone if that is put together.
    fn offer_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.front_path(cx) else { return };
        let detail = "Node finds a test by its name, and here only a run can tell the whole name.";
        let answers = ["Run the whole file", "Cancel"];
        self.ask_user(NAMELESS, detail, &answers, window, cx, move |workspace, answer, window, cx| {
            if answer == 0 {
                workspace.run_tests(TestRunner::Node, TestScope::File(path), window, cx);
            }
        });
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
