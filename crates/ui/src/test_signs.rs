//! The signs beside the tests of a Rust, Python or JavaScript file: a click runs one, and after a run the sign shows by its shape what
//! became of it.
//!
//! The syntax tree already used to colour the text gives Python names, Rust attributes and calls of the functions in `node:test`. Only
//! pytest, rust-analyzer or Node can confirm them. For Python and JavaScript they are looked up anew for each frame, and only for the lines
//! in view. `test_run` knows what became of each.

mod node_name;
mod rust;

use crate::button::{line_id, sign_button};
use crate::document::name_of;
use crate::drawing::Screen;
use crate::editor::Editor;
use crate::go_to::Purpose;
use crate::highlight::{Highlighter, Language, start_of};
use crate::icon::RUN;
use crate::keys::{DebugTest, RunTest};
use crate::picker::Row;
use crate::test_panel::{FADED, render_sign, sign_of};
use crate::test_results::{Lines, NODE, is_failure, worst};
use crate::test_run::{NAMELESS, NO_TEST, NOT_OF_NODE, NOT_READ, ONLY_PYTHON, REPLACED, TestRun, TestSelection};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    AnyElement, App, Bounds, Canvas, Context, Div, Entity, Pixels, Stateful, Window, canvas, div, point, prelude::*,
};
use protocol::{LONGEST_NODE_NAME, LONGEST_PYTEST_NAME, TestOutcome, TestRunner, TestScope};
use std::ops::Range;
use std::path::Path;
use text::Buffer;
use tree_sitter::Node;

/// How many columns the signs take. They lie between the line numbers and the bar for changed lines.
pub(crate) const SIGN_COLUMNS: usize = 2;

/// How many characters of a file are searched for `node:test`. What a file needs stands at its start, below a licence at most.
const START: usize = 10_000;

/// What looks like a test, a class of tests or a suite.
#[derive(Clone)]
pub(crate) struct LikelyTest {
    /// As pytest or Node calls it, such as `TestPrices::test_total` or `prices > total`. Empty if no usable name is known.
    name: String,
    /// All of it, with its decorators.
    place: Range<usize>,
    /// Where its own name is.
    sign_at: usize,
    kind: Kind,
}

#[derive(Clone, PartialEq)]
enum Kind {
    /// The module or block that binds this Python name.
    Python(Range<usize>),
    TooLong,
    /// A literal name can contain the same signs as a suite boundary.
    Node {
        is_suite: bool,
        around: Vec<u32>,
    },
    /// The others are of Rust.
    Function,
    Module,
    SplitModule,
    Elsewhere(String),
}

impl LikelyTest {
    fn is_module(&self) -> bool {
        self.kind == Kind::Module && !self.name.is_empty()
    }

    /// Some modules of Rust are only partly in this file.
    fn can_run(&self) -> bool {
        !matches!(self.kind, Kind::Elsewhere(_) | Kind::SplitModule | Kind::TooLong)
    }
}

/// Which tool looks for tests in a file with this path in the open folder. Rust tests can be in any source file. `tests.py` and names that
/// end in `_tests` are for Django, whose projects have them in their settings.
pub(crate) fn tool_for(path: &str) -> Option<TestRunner> {
    let (stem, ending) = name_of(Some(path)).rsplit_once('.')?;
    let ends_with = |ends: &[&str]| ends.iter().any(|end| stem.ends_with(end));
    if ending == "rs" {
        return Some(TestRunner::Cargo);
    }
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
fn test_of_node(text: &Buffer, call: Node, suite: Option<&str>) -> Option<(bool, String)> {
    let called = start_of(text, call.child_by_field_name("function")?.byte_range());
    let (function, how) = called.split_once('.').unwrap_or((&called, ""));
    let is_suite = ["describe", "suite"].contains(&function);
    if !(is_suite || ["test", "it"].contains(&function)) || !["", "only", "skip", "todo"].contains(&how) {
        return None;
    }
    let name = call.child_by_field_name("arguments").and_then(|arguments| arguments.named_child(0));
    let mut name = name.and_then(|name| node_name::plain_text(text, name)).unwrap_or_default();
    if let Some(suite) = suite
        && !name.is_empty()
    {
        name = if suite.is_empty() { String::new() } else { format!("{suite}{NODE}{name}") };
        // Otherwise each nested suite keeps another copy of all the names above it.
        if is_suite && name.encode_utf16().count() > LONGEST_NODE_NAME {
            name = String::new();
        }
    }
    Some((is_suite, name))
}

/// A call evaluated as an argument runs before the enclosing test or suite starts.
fn in_arguments(mut node: Node) -> bool {
    while let Some(parent) = node.parent() {
        if parent.kind() == "arguments" && !matches!(node.kind(), "arrow_function" | "function_expression") {
            return true;
        }
        node = parent;
    }
    false
}

/// The same line can contain a Rust module and a function with the same name.
#[derive(PartialEq)]
struct SignTest {
    scope: TestScope,
    is_module: bool,
    result: Option<(TestOutcome, String)>,
}

/// A sign that is to be drawn.
struct Signed {
    line: u32,
    /// The tests whose names are in this line, and what became of them.
    tests: Vec<SignTest>,
    place: Bounds<Pixels>,
}

/// A prefix can name a different test. Refuse a long name instead of cutting it short.
fn test_name(text: &Buffer, place: Range<usize>, class: Option<&LikelyTest>) -> Option<String> {
    let mut name = text.short_slice(place, LONGEST_PYTEST_NAME)?;
    if let Some(class) = class {
        if class.kind == Kind::TooLong {
            return None;
        }
        name = format!("{}::{name}", class.name);
        return (name.chars().count() <= LONGEST_PYTEST_NAME).then_some(name);
    }
    Some(name)
}

impl Highlighter {
    /// The tests that reach into a part of the text, from top to bottom. A class or suite comes before what is in it.
    fn likely_tests(&self, text: &Buffer, part: Range<usize>, require_known_calls: bool) -> Vec<LikelyTest> {
        if self.language == Language::Rust {
            let tests = self.rust_tests(text);
            return tests
                .iter()
                .take_while(|test| test.place.start < part.end)
                .filter(|test| test.place.end > part.start)
                .cloned()
                .collect();
        }
        let mut found: Vec<LikelyTest> = Vec::new();
        let is_known = matches!(self.language, Language::Python | Language::JavaScript);
        let Some(tree) = self.tree.as_ref().filter(|_| is_known) else { return found };
        // Each enclosing class or suite, by its number in `found` and the end of its scope.
        let mut around: Vec<(usize, usize)> = Vec::new();
        let mut cursor = tree.walk();
        loop {
            let node = cursor.node();
            while around.pop_if(|(_, end)| *end <= node.start_byte()).is_some() {}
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
                        let name = test_name(text, part.byte_range(), around.last().map(|&(class, _)| &found[class]));
                        let decorated = node.parent().filter(|parent| parent.kind() == "decorated_definition");
                        let whole = decorated.unwrap_or(node);
                        if is_class {
                            around.push((found.len(), whole.end_byte()));
                        }
                        let parent = whole.parent().unwrap_or(whole).byte_range();
                        let kind = if name.is_some() { Kind::Python(parent) } else { Kind::TooLong };
                        found.push(LikelyTest {
                            name: name.unwrap_or_default(),
                            place: whole.byte_range(),
                            sign_at,
                            kind,
                        });
                    }
                    is_test_class
                }
                "call_expression" => {
                    let suite = around.last().map(|&(suite, _)| found[suite].name.as_str());
                    let test = test_of_node(text, node, suite);
                    // A helper or a computed name can introduce another parent on the same line.
                    if require_known_calls
                        && (test.as_ref().is_none_or(|(_, name)| name.is_empty()) || in_arguments(node))
                    {
                        return Vec::new();
                    }
                    if let Some((is_suite, name)) = test {
                        let ends = if name.is_empty() {
                            Vec::new()
                        } else {
                            around.iter().map(|&(suite, _)| found[suite].name.len() as u32).collect()
                        };
                        let place = node.byte_range();
                        let kind = Kind::Node { is_suite, around: ends };
                        found.push(LikelyTest { name, sign_at: place.start, place, kind });
                        true
                    } else {
                        false
                    }
                }
                // An earlier argument may itself register a suite. Only the callback inherits the caller's name.
                "arrow_function" | "function_expression" => {
                    let call = node.parent().filter(|args| args.kind() == "arguments").and_then(|args| args.parent());
                    let caller =
                        call.and_then(|call| found.binary_search_by_key(&call.start_byte(), |test| test.sign_at).ok());
                    match caller {
                        Some(index) if matches!(found[index].kind, Kind::Node { is_suite: true, .. }) => {
                            around.push((index, node.end_byte()));
                            true
                        }
                        Some(_) => false,
                        None => require_known_calls,
                    }
                }
                "arguments" | "lexical_declaration" | "variable_declaration" | "variable_declarator" => true,
                // A test can also be below an `if` or a `try`.
                "module" | "program" | "ERROR" | "block" | "statement_block" | "await_expression" => true,
                // The part can end in a decorator, for example if the caret is there. That belongs to the test too.
                "decorated_definition" if cursor.goto_last_child() => continue,
                // Expressions can be large. Only the parent check needs to find calls inside them.
                kind => require_known_calls || kind.ends_with("_statement") || kind.ends_with("_clause"),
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
        self.highlighter.as_ref().map_or(Vec::new(), |known| known.likely_tests(&self.document, part, false))
    }

    /// Only the enclosing test or suite can stand for a subtest in the panel.
    pub(crate) fn contains_subtest(&self, name: &str, line: u32, child: u32, suite: bool) -> bool {
        let Some(known) = self.highlighter.as_ref().filter(|known| known.is_read()) else { return false };
        // Either edge of a test can share the child's line with another suite of the same name.
        let Some(start) = self.document.offset(text::Point { line: child, utf16: 0 }) else { return false };
        let tests = known.likely_tests(&self.document, start..self.whole_line(child).end, true);
        let parent = tests
            .iter()
            .find(|test| test.name == name && matches!(test.kind, Kind::Node { is_suite, .. } if is_suite == suite));
        let Some(parent) = parent else { return false };
        // Node gives only a line. A separate call there may register the child through a callback.
        self.line_of(parent.sign_at) == line
            && tests.iter().all(|test| test.place.contains(&parent.sign_at) || parent.place.contains(&test.sign_at))
    }

    /// Whether what ran in some lines can be this test. A file can have several of one name, such as in the branches of an `if`, and only one
    /// of them ran. A test can also come from elsewhere, for example from the class above that of the test, or with Node from a function
    /// that several suites call. `own` are the lines of those that have the name itself.
    fn can_be(&self, test: &LikelyTest, lines: Lines, own: Lines) -> bool {
        // Until the text is read again after an edit, a place can be inside of a character. That has no line.
        let line_at = |place| self.document.point(place).map(|point| point.line);
        let is_inside = |line| (line_at(test.place.start)..=line_at(test.place.end)).contains(&Some(line));
        let is_test = matches!(test.kind, Kind::Node { is_suite: false, .. });
        let is_another = |other: &LikelyTest| other.name == test.name;
        let can_be_here = |line| is_inside(line) || !self.likely_tests(self.whole_line(line)).iter().any(is_another);
        // Another function can make a test with the same name, and nothing here tells that it does. Only a suite has tests from elsewhere.
        let is_its_own = |(first, last)| is_inside(first) && is_inside(last);
        (!is_test || own.or(lines).is_some_and(is_its_own))
            && lines.is_none_or(|(first, last)| can_be_here(first) && can_be_here(last))
    }

    /// The tests whose names are in view.
    fn tests_in_view(&self, workspace: &Workspace) -> Vec<Signed> {
        let Screen { rows, test_signs, line_height, .. } = &self.screen;
        let (Some(path), Some(first), Some(last)) = (self.document.path(), rows.first(), rows.last()) else {
            return Vec::new();
        };
        if test_signs.is_empty() {
            return Vec::new();
        }
        let run = workspace.debugger.tests.as_ref().filter(|_| workspace.test_panel.still_here(path));
        let tests = self.likely_tests(self.whole_line(first.number).start..self.whole_line(last.number).end);
        let mut signs: Vec<Signed> = Vec::new();
        for test in tests.into_iter().filter(LikelyTest::can_run) {
            let Some(line) = self.document.point(test.sign_at).map(|point| point.line) else { continue };
            let Some(row) = rows.iter().find(|row| row.is_first && row.number == line) else { continue };
            let end = point(test_signs.end, row.top + *line_height);
            let place = Bounds::from_corners(point(test_signs.start, row.top), end);
            let scope = scope_of(path, &test.name);
            let became = run.and_then(|run| match run.runner {
                TestRunner::Cargo if test.name.is_empty() => None,
                TestRunner::Cargo => self.rust_result(&test, run),
                _ => run.became(&scope, |lines, own| self.can_be(&test, lines, own)),
            });
            let entry = SignTest { scope, is_module: test.is_module(), result: became };
            match signs.last_mut().filter(|sign| sign.line == line) {
                Some(sign) => {
                    // Those without a known name all stand for the file.
                    if sign.tests.last() != Some(&entry) {
                        sign.tests.push(entry);
                    }
                }
                None => signs.push(Signed { line, tests: vec![entry], place }),
            }
        }
        signs
    }

    /// The smallest test around the caret, its class, module or suite, or else the file. There are several if they share
    /// the line and the caret is in none of them. After a click there is no caret, and those count
    /// that have their sign in the line. If nothing can be run, this says why.
    fn tests_around(&self, line: u32, caret: Option<usize>) -> Result<(TestRunner, Vec<TestSelection>), String> {
        let path = self.document.path().ok_or(NO_TEST)?;
        let runner = self.test_tool().ok_or(if is_of_node(path) { NOT_OF_NODE } else { NO_TEST })?;
        if self.highlighter.as_ref().is_some_and(|known| !known.is_read()) {
            return Err(NOT_READ.into());
        }
        // pytest would run the later one. This looks through the rest of the file, so it is not done for each sign that is drawn.
        let is_replaced = |test: &LikelyTest| {
            let later = self.likely_tests(test.place.end..self.document.len());
            // A definition after an `if` replaces one in either branch, but the branches do not replace each other.
            later.iter().any(|other| {
                other.name == test.name && matches!(&other.kind, Kind::Python(parent) if parent.contains(&test.sign_at))
            })
        };
        let whole = self.whole_line(line);
        let mut around = self.likely_tests(whole.clone());
        if around.last().is_some_and(|test| test.kind == Kind::TooLong) {
            return Err("The name of this test is too long to run it alone. Run its file.".into());
        }
        if runner == TestRunner::Pytest && around.iter().any(is_replaced) {
            return Err(REPLACED.into());
        }
        if caret.is_some()
            && runner == TestRunner::Cargo
            && let Some(doc) = self.rust_doc_at(self.rust_caret(whole.start))
        {
            // Only a test's own documentation may start it, never the surrounding module or file.
            around.retain(|item| item.kind == Kind::Function && (item.place.start..item.sign_at).contains(&doc));
            if around.is_empty() {
                return Err(crate::test_panel::DOCS.into());
            }
        }
        let begins_here = |test: &LikelyTest| whole.contains(&test.place.start);
        // The space at the start of a line belongs to what comes after it.
        let caret = caret.map(|caret| caret.max(self.document.indentation(line as usize).end));
        // Behind a test, the caret is in the suite around that. This counts only where the suite itself begins or ends.
        let at_caret = caret.and_then(|caret| around.iter().rposition(|test| test.place.contains(&caret)));
        let at_caret = at_caret.filter(|at| begins_here(&around[*at]) || around[*at].place.end <= whole.end);
        if caret.is_none() {
            around.retain(|test| whole.contains(&test.sign_at));
        } else if let Some(at) = at_caret {
            around = vec![around.swap_remove(at)];
        } else if around.iter().any(begins_here) {
            around.retain(begins_here);
        } else {
            around.drain(..around.len().saturating_sub(1));
        }
        match around.last().filter(|_| !around.iter().any(LikelyTest::can_run)).map(|test| &test.kind) {
            Some(Kind::Elsewhere(name)) => return Err(format!("Open the file of module {name} to run its tests.")),
            Some(_) => {
                let why =
                    "This module spans several files. In Files, right-click each file and choose “Run its tests”.";
                return Err(why.into());
            }
            None => around.retain(LikelyTest::can_run),
        }
        let select = |test: LikelyTest| {
            let scope = scope_of(path, &test.name);
            let mut selected = TestSelection::from(scope);
            selected.is_module = test.is_module();
            if let Kind::Node { is_suite, around } = test.kind
                && !test.name.is_empty()
            {
                selected.place = (!is_suite).then(|| (path.into(), Some(self.line_of(test.sign_at))));
                selected.around = around;
            }
            selected
        };
        if around.is_empty() {
            return Ok((runner, vec![TestScope::File(path.into()).into()]));
        }
        if around.iter().all(|test| test.name.is_empty()) {
            return Err(NAMELESS.into());
        }
        let mut tests: Vec<_> = around.into_iter().map(select).collect();
        tests.dedup();
        Ok((runner, tests))
    }
}

/// `name` is that of a test, or empty for the whole file.
fn scope_of(path: &str, name: &str) -> TestScope {
    let path = path.to_owned();
    if name.is_empty() { TestScope::File(path) } else { TestScope::Named { path, name: name.into() } }
}

/// Lies over the text and shows the signs. This must come after the text, which knows the places only once it was laid out.
pub(crate) fn test_signs(editor: Entity<Editor>, cx: &mut Context<Workspace>) -> Canvas<AnyElement> {
    let workspace = cx.entity();
    let prepare = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let signs = editor.read(cx).tests_in_view(workspace.read(cx));
        let signs = workspace.update(cx, |workspace, cx| {
            let sign = |mut sign: Signed| {
                sign.place.origin -= bounds.origin;
                workspace.render_test_sign(sign, cx)
            };
            signs.into_iter().map(sign).collect::<Vec<_>>()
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
        self.run_test_here(false, window, cx);
    }

    /// The same under the debugger.
    pub(crate) fn debug_test(&mut self, _: &DebugTest, window: &mut Window, cx: &mut Context<Self>) {
        self.run_test_here(true, window, cx);
    }

    fn run_test_here(&mut self, is_debugged: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.test_panel.focus.contains_focused(window, cx) {
            return self.run_chosen_tests(is_debugged, window, cx);
        }
        let editor = self.editor().map(|editor| editor.read(cx));
        let tool = editor.and_then(Editor::test_tool);
        if is_debugged && tool.is_some_and(|tool| tool != TestRunner::Pytest) {
            return self.tell(ONLY_PYTHON.into(), cx);
        }
        let (line, caret) = editor.map_or((0, 0), |editor| (editor.line_of(editor.lead().head), editor.lead().head));
        self.run_tests_around(line, Some(caret), is_debugged, window, cx);
    }

    fn run_tests_around(
        &mut self,
        line: u32,
        caret: Option<usize>,
        is_debugged: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let around = self.editor().map_or(Err(NO_TEST.into()), |editor| editor.read(cx).tests_around(line, caret));
        match around {
            Ok((_, tests)) if tests.len() > 1 => {
                self.open_picker(Purpose::Tests, "Choose a test", "A part of the name".into(), window, cx);
                if let Some(open) = &mut self.picking {
                    open.tests = tests;
                }
                self.show_tests(cx);
            }
            Ok((runner, mut tests)) => {
                let mut selected = tests.remove(0);
                selected.is_debugged = is_debugged;
                if !(is_debugged && self.offer_known_tests(&selected.scope, window, cx)) {
                    self.run_tests(runner, selected, window, cx);
                }
            }
            Err(why) if why == NAMELESS => self.offer_file(window, cx),
            Err(why) => self.tell(why, cx),
        }
    }

    /// The tests whose names match what is in the box.
    fn fitting_tests(&self, cx: &Context<Self>) -> Vec<(Row, &TestSelection)> {
        let Some(open) = self.picking.as_ref().filter(|open| open.purpose == Purpose::Tests) else { return Vec::new() };
        let typed = open.view.read(cx).text(cx).to_lowercase();
        let row = |test: &TestSelection| {
            let detail = if test.is_module {
                "module"
            } else if matches!(test.scope, TestScope::File(_)) {
                "the whole file, because the test name is unknown or too long"
            } else {
                ""
            };
            let label = self.name_of_tests(&test.scope);
            Row { key: format!("{detail}/{label}"), label, detail: detail.into(), about: String::new() }
        };
        open.tests
            .iter()
            .map(row)
            .zip(&open.tests)
            .filter(|(row, _)| row.label.to_lowercase().contains(&typed))
            .collect()
    }

    pub(crate) fn show_tests(&mut self, cx: &mut Context<Self>) {
        let rows = self.fitting_tests(cx).into_iter().map(|(row, _)| row).collect();
        if let Some(open) = self.picking.as_ref().filter(|open| open.purpose == Purpose::Tests) {
            open.view.update(cx, |view, cx| view.show(rows, None, false, cx));
        }
    }

    pub(crate) fn take_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let runner = self.editor().and_then(|editor| editor.read(cx).test_tool());
        let taken = self.picking.as_ref().and_then(|open| open.view.update(cx, |view, _| view.take(false)));
        let row = taken.and_then(|index| self.fitting_tests(cx).into_iter().nth(index));
        if let (Some((_, test)), Some(runner)) = (row, runner) {
            let selected = test.clone();
            self.close_picker(window, cx);
            self.run_tests(runner, selected, window, cx);
        }
    }

    /// A test without a usable name can still run with the rest of its file.
    fn offer_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.front_path(cx) else { return };
        let Some(runner) = self.editor().and_then(|editor| editor.read(cx).test_tool()) else { return };
        let detail = "The test name is too long or superedit cannot read it from the code.";
        let answers = ["Run the whole file", "Cancel"];
        self.ask_user(NAMELESS, detail, &answers, window, cx, move |workspace, answer, window, cx| {
            if answer == 0 {
                workspace.run_tests(runner, TestScope::File(path).into(), window, cx);
            }
        });
    }

    fn render_test_sign(&self, sign: Signed, cx: &mut Context<Self>) -> Stateful<Div> {
        let Signed { line, tests, place } = sign;
        let run = self.debugger.tests.as_ref();
        let known: Vec<_> = tests.iter().filter_map(|test| test.result.as_ref().map(|(outcome, _)| *outcome)).collect();
        // As with a suite, a failure counts at once.
        let outcome = worst(&known).filter(|worst| is_failure(*worst) || known.len() == tests.len());
        let is_faded = !known.is_empty() && run.is_some_and(TestRun::is_outdated);
        let names: Vec<_> = tests
            .iter()
            .map(|test| {
                let mut name = self.name_of_tests(&test.scope);
                if test.is_module && tests.len() > 1 {
                    name.push_str(" (module)");
                }
                name
            })
            .collect();
        let name = names.join(", ");
        let id = line_id(line as usize, &name);
        let outdated = if is_faded { ", out of date" } else { "" };
        let said = tests.iter().zip(&names).map(|(test, name)| match &test.result {
            Some((_, words)) => format!("{name}: {words}"),
            None => name.clone(),
        });
        let said = said.collect::<Vec<_>>().join(", ");
        let label = match (known.is_empty(), tests.len()) {
            (true, 1) => format!("Run {name}"),
            (true, _) => format!("Run one of {name}"),
            (false, 1) => format!("{said}{outdated}. Run again"),
            (false, _) => format!("{said}{outdated}. Choose one to run"),
        };
        let sign = outcome.map_or(("triangle", RUN, theme(cx).accent), |outcome| sign_of(outcome, theme(cx)));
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
                workspace.run_tests_around(line, None, false, window, cx);
            }))
    }
}
