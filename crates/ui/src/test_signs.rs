//! The signs beside the tests of a Rust or Python file: a click runs one, and after a run the sign shows by its shape what became of it.
//!
//! The syntax tree already used to colour the text gives Python names and Rust attributes. Only pytest or rust-analyzer
//! can confirm them. `test_run` knows what became of each.

mod rust;

use crate::button::{line_id, sign_button};
use crate::document::name_of;
use crate::drawing::Screen;
use crate::editor::Editor;
use crate::highlight::{Highlighter, Language, start_of};
use crate::icon::RUN;
use crate::keys::RunTest;
use crate::test_panel::{FADED, render_sign, sign_of};
use crate::test_run::{NO_TEST, NOT_READ, REPLACED, TestRun, TestSelection};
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
#[derive(Clone)]
pub(crate) struct LikelyTest {
    /// As pytest calls it, such as `TestPrices::test_total`.
    name: String,
    /// All of it, with its decorators.
    place: Range<usize>,
    /// Where its own name is.
    sign_at: usize,
    kind: Kind,
}

impl LikelyTest {
    fn selection(&self, path: &str) -> TestSelection {
        let scope = TestScope::Named { path: path.into(), name: self.name.clone() };
        TestSelection { scope, is_module: self.kind == Kind::Module }
    }
}

#[derive(Clone, PartialEq)]
enum Kind {
    /// The module or block that binds this Python name.
    Python(Range<usize>),
    TooLong,
    Function,
    Module,
    SplitModule,
    Elsewhere(String),
}

/// Rust tests can be in any source file. Python goes by name. `tests.py` and names that end in `_tests` are for Django, whose projects have
/// them in their settings.
pub(crate) fn may_have_tests(path: &str) -> bool {
    if path.ends_with(".rs") {
        return true;
    }
    let stem = name_of(Some(path)).strip_suffix(".py");
    stem.is_some_and(|stem| {
        stem.starts_with("test_") || stem == "tests" || stem.ends_with("_test") || stem.ends_with("_tests")
    })
}

/// A test beside which a sign is to be drawn.
struct Signed {
    /// The line of its name.
    line: u32,
    test: TestSelection,
    became: Option<(TestOutcome, String)>,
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
    /// The tests that reach into a part of the text, from top to bottom. A class comes before what is in it.
    fn likely_tests(&self, text: &Buffer, part: Range<usize>) -> Vec<LikelyTest> {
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
            if matches!(test.kind, Kind::Elsewhere(_) | Kind::SplitModule | Kind::TooLong) {
                return None;
            }
            let line = self.document.point(test.sign_at)?.line;
            let row = rows.iter().find(|row| row.is_first && row.number == line)?;
            let end = point(test_signs.end, row.top + *line_height);
            let place = Bounds::from_corners(point(test_signs.start, row.top), end);
            let selected = test.selection(path);
            let became = run.and_then(|run| match run.runner {
                TestRunner::Cargo => self.rust_result(&test, run),
                _ => run.became(&selected.scope, |line| self.can_be(&test, line)),
            });
            Some(Signed { line, test: selected, became, place })
        });
        in_view.collect()
    }

    /// The smallest test around a line, or else the class, or else the whole file. If nothing can be run, this says why.
    fn tests_around(&self, line: u32) -> Result<TestSelection, String> {
        let path = self.document.path().filter(|path| may_have_tests(path)).ok_or(NO_TEST)?;
        if !self.highlighter.as_ref().is_some_and(Highlighter::is_read) {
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
        if path.ends_with(".rs") {
            let caret = self.rust_caret(whole.start);
            if let Some(doc) = self.rust_doc_at(caret) {
                // Only a test's own documentation may start it, never the surrounding module or file.
                around.retain(|item| item.kind == Kind::Function && (item.place.start..item.sign_at).contains(&doc));
                if around.is_empty() {
                    return Err(crate::test_panel::DOCS.into());
                }
            }
            // Several declarations can share one line. Indentation still belongs to the item on its right.
            if let Some(index) = around.iter().rposition(|test| test.place.contains(&caret))
                && (around[index].place.start >= whole.start || around[index].place.end <= whole.end)
            {
                around.truncate(index + 1);
            }
            match around.last() {
                Some(LikelyTest { kind: Kind::Elsewhere(name), .. }) => {
                    return Err(format!("Open the file of module {name} to run its tests."));
                }
                Some(LikelyTest { kind: Kind::SplitModule, .. }) => {
                    return Err(
                        "This module spans several files. In Files, right-click each file and choose “Run its tests”."
                            .into(),
                    );
                }
                _ => {}
            }
        } else if around.last().is_some_and(|test| test.kind == Kind::TooLong) {
            return Err("The name of this test is too long to run it alone. Run its file.".into());
        } else if around.iter().any(is_replaced) {
            return Err(REPLACED.into());
        }
        Ok(match around.pop() {
            Some(test) => test.selection(path),
            None => TestScope::File(path.into()).into(),
        })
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
        match self.editor().map_or(Err(NO_TEST.into()), |editor| editor.read(cx).tests_around(line)) {
            Ok(selected) => {
                let rust = self.front_path(cx).is_some_and(|path| path.ends_with(".rs"));
                self.run_tests(if rust { TestRunner::Cargo } else { TestRunner::Pytest }, selected, window, cx);
            }
            Err(why) => self.tell(why, cx),
        }
    }

    fn render_test_sign(&self, test: Signed, cx: &mut Context<Self>) -> Stateful<Div> {
        let Signed { line, test, became, place } = test;
        let run = self.debugger.tests.as_ref();
        let is_faded = became.is_some() && run.is_some_and(TestRun::is_outdated);
        let name = self.name_of_tests(&test.scope);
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
                if matches!(&test.scope, TestScope::Named { path, .. } if path.ends_with(".rs"))
                    && workspace
                        .editor()
                        .is_some_and(|e| e.read(cx).highlighter.as_ref().is_some_and(Highlighter::is_read))
                {
                    workspace.run_tests(TestRunner::Cargo, test.clone(), window, cx);
                } else {
                    workspace.run_tests_around(line, window, cx);
                }
            }))
    }
}
