//! Rust's syntax gives the signs and the part around the caret. Only rust-analyzer knows which
//! package a file belongs to and what a test is called there, especially with #[path].

use super::{Highlighter, Kind, Language, LikelyTest, start_of};
use crate::debugger::State;
use crate::document::{explain, name_of};
use crate::editor::Editor;
use crate::keys::StopDebugging;
use crate::test_run::{RustTests, TestSelection};
use crate::workspace::Workspace;
use gpui::{Context, Window};
use protocol::{LanguageAsk, Place, Request, Response, RustTest, TestRunner, TestScope};
use std::collections::HashSet;
use text::{Buffer, Point};
use tree_sitter::Node;

const NONE: &str = ": no tests ran. rust-analyzer found no exact test here. Check the module and its enabled features.";

/// All of a file is visited after each letter, so one with more declarations has no signs. Only a program writes such a file.
const MANY_ITEMS: usize = 20_000;

impl Highlighter {
    /// Visit declarations only. Even in a long function its expressions need never be read.
    pub(super) fn rust_tests(&self, text: &Buffer) -> &[LikelyTest] {
        let Some(tree) = self.tree.as_ref().filter(|_| self.language == Language::Rust) else {
            return &[];
        };
        self.rust_tests.get_or_init(|| {
            let mut found: Vec<LikelyTest> = Vec::new();
            let mut modules: Vec<usize> = Vec::new();
            let mut cursor = tree.walk();
            let mut visited = 0;
            loop {
                visited += 1;
                if visited > MANY_ITEMS {
                    return Vec::new();
                }
                let node = cursor.node();
                while modules.last().is_some_and(|&index| found[index].place.end <= node.start_byte()) {
                    if modules.pop() == Some(found.len() - 1) {
                        found.pop();
                    }
                }
                // A query for this file cannot tell us what ran in another file.
                let outside = match node.kind() {
                    "mod_item" => node.child_by_field_name("body").is_none(),
                    "macro_invocation" => node.child_by_field_name("macro").is_some_and(|path| {
                        let name = path.child_by_field_name("name").unwrap_or(path);
                        matches!(start_of(text, name.byte_range()).as_str(), "include" | "r#include")
                    }),
                    _ => false,
                };
                if outside {
                    for &index in &modules {
                        found[index].kind = Kind::SplitModule;
                    }
                }
                if matches!(node.kind(), "mod_item" | "function_item")
                    && let Some(id) = node.child_by_field_name("name")
                {
                    let name = if id.byte_range().len() <= protocol::LONGEST_CARGO_NAME {
                        text.slice(id.byte_range()).unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let (start, is_test) = attributes(node, text);
                    let kind = if node.kind() == "function_item" {
                        is_test.then_some(Kind::Function)
                    } else if node.child_by_field_name("body").is_some() {
                        Some(Kind::Module)
                    } else {
                        Some(Kind::Elsewhere(name.clone()))
                    };
                    if let Some(kind) = kind {
                        let name = match modules.last().map(|&i| &found[i].name) {
                            None => name,
                            Some(parent) if parent.is_empty() || name.is_empty() => String::new(),
                            Some(parent) => format!("{parent}::{name}"),
                        };
                        if kind == Kind::Module {
                            modules.push(found.len());
                        }
                        found.push(LikelyTest { name, place: start..node.end_byte(), sign_at: id.start_byte(), kind });
                    }
                }
                if matches!(node.kind(), "source_file" | "mod_item" | "declaration_list") && cursor.goto_first_child() {
                    continue;
                }
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        while modules.pop().is_some_and(|index| index + 1 == found.len()) {
                            found.pop();
                        }
                        return found;
                    }
                }
            }
        })
    }
}

fn attribute_path(node: Node<'_>, text: &Buffer) -> Option<String> {
    let path = node.named_child(0)?.named_child(0)?;
    Some(start_of(text, path.byte_range()))
}

fn attributes(mut node: Node<'_>, text: &Buffer) -> (usize, bool) {
    let mut test = false;
    let mut start = node.start_byte();
    while let Some(previous) = node.prev_named_sibling() {
        node = previous;
        match node.kind() {
            "line_comment" | "block_comment" => {
                if node.child_by_field_name("outer").is_some() {
                    start = node.start_byte();
                }
            }
            "attribute_item" => {
                start = node.start_byte();
                if let Some(path) = attribute_path(node, text) {
                    test |= matches!(path.rsplit("::").next(), Some("test" | "rstest"));
                }
            }
            _ => break,
        }
    }
    (start, test)
}

impl Editor {
    pub(super) fn rust_caret(&self, start: usize) -> usize {
        let indent: usize =
            self.document.characters_after(start).take_while(|c| matches!(c, ' ' | '\t')).map(char::len_utf8).sum();
        let mut at = self.lead().head.max(start + indent);
        // At the end of a line the caret is just past the closing ] or */.
        if at > start + indent && self.document.characters_after(at).next().is_none_or(|c| matches!(c, '\n' | '\r')) {
            at -= 1;
        }
        at
    }

    pub(super) fn rust_doc_at(&self, at: usize) -> Option<usize> {
        let tree = self.highlighter.as_ref()?.tree.as_ref()?;
        let mut node = tree.root_node().descendant_for_byte_range(at, at);
        while let Some(n) = node {
            if n.child_by_field_name("doc").is_some()
                || matches!(n.kind(), "attribute_item" | "inner_attribute_item")
                    && attribute_path(n, &self.document).as_deref() == Some("doc")
            {
                return Some(n.start_byte());
            }
            node = n.parent();
        }
        None
    }

    /// Match the whole local function path first. `tax::tests::cased::case_1` belongs to `tests::cased`.
    fn in_item(&self, item: &LikelyTest, case: &RustTest) -> Option<String> {
        let at = self.document.offset(case.at)?;
        if !item.place.contains(&at) {
            return None;
        }
        let function = if item.kind == Kind::Module {
            let tests = self.highlighter.as_ref()?.rust_tests(&self.document);
            let index = tests.partition_point(|test| test.sign_at < at);
            tests.get(index).filter(|test| test.kind == Kind::Function && test.sign_at == at)?
        } else {
            item
        };
        let mut path = case.name.as_str();
        let local = function.name.replace("r#", "");
        loop {
            let full = path.replace("r#", "");
            if full == local || full.strip_suffix(&local).is_some_and(|prefix| prefix.ends_with("::")) {
                break;
            }
            path = path.rsplit_once("::")?.0;
        }
        // The function can have the same name as any of its enclosing modules.
        for _ in function.name.strip_prefix(&item.name)?.matches("::") {
            path = path.rsplit_once("::")?.0;
        }
        Some(path.into())
    }

    fn selection(&self, selected: &TestSelection, cases: &[RustTest]) -> Result<TestScope, &'static str> {
        let mut chosen: Vec<_> = cases.iter().collect();
        if let TestScope::Named { name, .. } = &selected.scope {
            let tree = self.highlighter.as_ref().ok_or(NONE)?;
            let kind = if selected.is_module { Kind::Module } else { Kind::Function };
            let mut items =
                tree.rust_tests(&self.document).iter().filter(|item| item.name == *name && item.kind == kind);
            let item = items.next().ok_or(NONE)?;
            if items.next().is_some() {
                return Err(": two tests have this name. Run the file instead.");
            }
            chosen.retain(|case| match item.kind {
                Kind::Module => self.document.offset(case.at).is_some_and(|at| item.place.contains(&at)),
                _ => self.in_item(item, case).is_some(),
            });
        }
        let group = chosen.first().ok_or(NONE)?.group.clone();
        if chosen.iter().any(|case| case.group != group) {
            return Err(": rust-analyzer found more than one target here. Run all tests instead.");
        }
        let mut features: Vec<_> = chosen.iter().flat_map(|test| test.features.iter().cloned()).collect();
        features.sort_unstable();
        features.dedup();
        let names = chosen.into_iter().map(|test| test.name.clone()).collect();
        Ok(TestScope::Cargo { group, names, features })
    }

    pub(super) fn rust_result(
        &self,
        item: &LikelyTest,
        run: &super::TestRun,
    ) -> Option<(protocol::TestOutcome, String)> {
        let path = self.document.path()?;
        if run.changed.contains(path) {
            return None;
        }
        let RustTests::Found(tests) = run.rust.get(path)? else { return None };
        let start = self.document.point(item.place.start)?;
        let end = self.document.point(item.place.end)?;
        let first = tests.partition_point(|case| case.at < start);
        let cases = tests[first..].iter().take_while(|case| case.at < end);
        if item.kind == Kind::Function {
            return run.results.rust_cases(cases.filter(|case| self.in_item(item, case).is_some()), true);
        }
        // Cargo can report a failure rust-analyzer missed. Each target needs a known function to locate the module.
        let mut complete = run.results.is_whole();
        if run.results.has_failures() {
            let mut checked = HashSet::new();
            for case in cases.clone() {
                if checked.contains(&case.group) {
                    continue;
                }
                let Some(name) = self.in_item(item, case) else { continue };
                if let Some(failure) = run.results.rust_module_failure(&case.group, &name) {
                    return Some(failure);
                }
                checked.insert(&case.group);
            }
            complete &= cases.clone().all(|case| checked.contains(&case.group));
        }
        let all = match &run.selected.scope {
            TestScope::All | TestScope::CargoTarget { .. } => true,
            TestScope::File(file) => file == path,
            TestScope::Named { path: file, name } => {
                run.selected.is_module
                    && file == path
                    && (item.name == *name || item.name.starts_with(&format!("{name}::")))
            }
            TestScope::Cargo { .. } => false,
        };
        run.results.rust_cases(cases, all && complete)
    }
}

impl Workspace {
    /// The file that may still get a tab before Cargo starts.
    pub(crate) fn pending_rust_test_file(&self) -> Option<&str> {
        if !matches!(self.debugger.state, State::Saving | State::Checking(_)) {
            return None;
        }
        let run = self.debugger.current_tests().filter(|run| run.runner == TestRunner::Cargo)?;
        match &run.selected.scope {
            TestScope::Named { path, .. } | TestScope::File(path) => Some(path),
            _ => None,
        }
    }

    /// Called after saving. Stop drops the checking task, so a late answer cannot launch Cargo.
    pub(crate) fn check_rust_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.pending_rust_test_file().map(String::from) else { return false };
        self.show_test_panel(window, cx);
        let Some(editor) = self.position(&path, cx).map(|i| self.editors[i].clone()) else {
            // The file menu works before the file has a tab. The server needs an open document.
            let answer = self.request(Request::ReadFile { path: path.clone() }, cx);
            self.debugger.state = State::Checking(cx.spawn_in(window, async move |workspace, cx| {
                let answer = answer.await;
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    if !matches!(answer, Ok(Response::File { .. })) {
                        return workspace.not_started(": the Rust test file could not be read in full.", cx);
                    }
                    workspace.show_file(path, answer, window, cx);
                    workspace.debugger.state = State::Saving;
                    workspace.go_on_starting(window, cx);
                });
            }));
            return true;
        };
        let document = &editor.read(cx).document;
        if document.is_unsaved() || document.read_only().is_some() {
            self.not_started(": save the Rust test file first so rust-analyzer and Cargo read the same text.", cx);
            return true;
        }
        let version = document.version();
        self.sync_now(cx);
        let at = Place { path: path.clone(), version, point: Point { line: 0, utf16: 0 } };
        let work = format!("looking for the tests in {}", name_of(Some(&path)));
        let answer = self.ask_patiently(at, LanguageAsk::RustTests, Some(work), None, cx);
        self.debugger.state = State::Checking(cx.spawn_in(window, async move |workspace, cx| {
            let answer = answer.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                let Some(answer) = answer else { return workspace.stop_debugging(&StopDebugging, window, cx) };
                let cases = match answer {
                    Ok(Response::RustTests(cases)) => cases,
                    Err(error) => {
                        return workspace
                            .not_started(&format!(": rust-analyzer could not list tests. {}", explain(error)), cx);
                    }
                    _ => return workspace.not_started(NONE, cx),
                };
                let file = &editor.read(cx).document;
                if file.version() != version
                    || file.path() != Some(&path)
                    || workspace.find(editor.entity_id()).is_none()
                {
                    return workspace.not_started(": the Rust file changed. Try again.", cx);
                }
                let Some(run) = &mut workspace.debugger.tests else { return };
                let scope = match editor.read(cx).selection(&run.selected, &cases) {
                    Ok(scope) => scope,
                    Err(reason) => return workspace.not_started(reason, cx),
                };
                run.rust.insert(path, RustTests::Found(cases));
                workspace.launch(window, cx, Some(scope));
            });
        }));
        true
    }

    /// Running all tests does not need the server. Its answer is only for the signs.
    pub(crate) fn match_rust_tests(&mut self, only: Option<&str>, cx: &mut Context<Self>) {
        if only.is_none()
            && !self.debugger.current_tests().is_some_and(|tests| {
                tests.runner == TestRunner::Cargo
                    && matches!(
                        tests.selected.scope,
                        TestScope::All | TestScope::CargoTarget { .. } | TestScope::Cargo { .. }
                    )
            })
        {
            return;
        }
        let run = self.debugger.run;
        let during_run = self.debugger.is_active();
        self.sync_now(cx);
        for editor in self.editors.clone() {
            let document = &editor.read(cx).document;
            let Some(path) = document.path().filter(|path| path.ends_with(".rs") && !document.is_unsaved()) else {
                continue;
            };
            let Some(tests) = &mut self.debugger.tests else { return };
            if only.is_some_and(|file| file != path) || tests.changed.contains(path) || tests.rust.contains_key(path) {
                continue;
            }
            // A second tab can open while the answer for this one is still on its way.
            tests.rust.insert(path.into(), RustTests::Waiting(run));
            let at = Place { path: path.into(), version: document.version(), point: Point { line: 0, utf16: 0 } };
            let path = path.to_owned();
            let answer = self.request(Request::Language { at, ask: LanguageAsk::RustTests }, cx);
            cx.spawn(async move |workspace, cx| {
                let answer = answer.await;
                let _ = workspace.update(cx, |workspace, cx| {
                    let Some(tests) = &mut workspace.debugger.tests else { return };
                    if !matches!(tests.rust.get(&path), Some(RustTests::Waiting(id)) if *id == run) {
                        return;
                    }
                    if let Ok(Response::RustTests(cases)) = answer {
                        tests.rust.insert(path, RustTests::Found(cases));
                        cx.notify();
                    } else {
                        tests.rust.remove(&path);
                        // Cargo can finish before this refusal arrives. Give it the same single retry.
                        if during_run && !workspace.debugger.is_active() {
                            workspace.match_rust_tests(Some(&path), cx);
                        }
                    }
                });
            })
            .detach();
        }
    }
}
