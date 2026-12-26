//! Rust's syntax gives the signs and the part around the caret. Only rust-analyzer knows which
//! package a file belongs to and what a test is called there, especially with #[path].

use super::{Highlighter, Language, LikelyTest, start_of};
use crate::debugger::State;
use crate::document::explain;
use crate::editor::Editor;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use protocol::{LanguageAsk, Place, Request, Response, RustTest, TestRunner, TestScope};
use text::{Buffer, Point};
use tree_sitter::Node;

const NONE: &str = ": no tests ran. rust-analyzer found no exact test here. Check the module and its enabled features.";

impl Highlighter {
    /// Visit declarations only. Even in a long function its expressions need never be read.
    pub(super) fn rust_tests(&self, text: &Buffer) -> &[LikelyTest] {
        let Some(tree) = self.tree.as_ref().filter(|_| self.is_read() && self.language == Language::Rust) else {
            return &[];
        };
        self.rust_tests.get_or_init(|| {
            let mut found = Vec::new();
            let mut modules: Vec<LikelyTest> = Vec::new();
            let mut listed = 0;
            let mut cursor = tree.walk();
            loop {
                let node = cursor.node();
                while modules.last().is_some_and(|m| m.place.end <= node.start_byte()) {
                    modules.pop();
                    listed = listed.min(modules.len());
                }
                if matches!(node.kind(), "mod_item" | "function_item")
                    && let Some(id) = node.child_by_field_name("name")
                {
                    let name = start_of(text, id.byte_range());
                    let name = modules.last().map_or(name.clone(), |m| format!("{}::{name}", m.name));
                    let (start, is_test) = attributes(node, text);
                    let item =
                        LikelyTest { name, place: start..node.end_byte(), sign_at: id.start_byte(), parent: None };
                    if node.kind() == "mod_item" {
                        modules.push(item);
                    } else if is_test {
                        found.extend_from_slice(&modules[listed..]);
                        listed = modules.len();
                        found.push(item);
                    }
                }
                if matches!(node.kind(), "source_file" | "mod_item" | "declaration_list") && cursor.goto_first_child() {
                    continue;
                }
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        return found;
                    }
                }
            }
        })
    }
}

fn attributes(mut node: Node<'_>, text: &Buffer) -> (usize, bool) {
    let mut test = false;
    let mut start = node.start_byte();
    while let Some(previous) = node.prev_named_sibling() {
        node = previous;
        match node.kind() {
            "line_comment" | "block_comment" => continue,
            "attribute_item" => {
                start = node.start_byte();
                let attribute = start_of(text, node.byte_range());
                let path = attribute.trim_start_matches("#[").split(['(', ']']).next().unwrap_or_default().trim();
                test |= matches!(path.rsplit("::").next(), Some("test" | "rstest"));
            }
            _ => break,
        }
    }
    (start, test)
}

impl Editor {
    /// A name in the tree starts at the file's root, a libtest name starts at the crate's root.
    fn in_item(&self, item: &LikelyTest, case: &RustTest) -> Option<String> {
        let at = self.document.offset(case.at)?;
        if !item.place.contains(&at) {
            return None;
        }
        let mut path = case.name.as_str();
        let local = item.name.replace("r#", "");
        loop {
            let full = path.replace("r#", "");
            if full == local || full.strip_suffix(&local).is_some_and(|prefix| prefix.ends_with("::")) {
                return Some(path.into());
            }
            path = path.rsplit_once("::")?.0;
        }
    }

    fn selection(&self, scope: &TestScope, cases: &[RustTest]) -> Result<TestScope, &'static str> {
        let mut chosen: Vec<_> = cases.iter().collect();
        if let TestScope::Named { name, .. } = scope {
            let tree = self.highlighter.as_ref().ok_or(NONE)?;
            let mut items = tree.rust_tests(&self.document).iter().filter(|item| item.name == *name);
            let item = items.next().ok_or(NONE)?;
            if items.next().is_some() {
                return Err(": two tests have this name. Run the file instead.");
            }
            chosen.retain(|case| self.in_item(item, case).is_some());
        }
        let group = chosen.first().ok_or(NONE)?.group.clone();
        if chosen.iter().any(|case| case.group != group) {
            return Err(": rust-analyzer found more than one target here. Run all tests instead.");
        }
        let names = chosen.into_iter().map(|test| test.name.clone()).collect();
        Ok(TestScope::Cargo { group, names })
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
        let tests = run.rust.get(path)?;
        let first = tests.partition_point(|case| self.document.offset(case.at).is_some_and(|at| at < item.place.start));
        let case = tests.get(first)?;
        let name = self.in_item(item, case)?;
        let all = match &run.scope {
            TestScope::All | TestScope::File(_) => true,
            TestScope::Named { name, .. } => item.name == *name || item.name.starts_with(&format!("{name}::")),
            TestScope::Cargo { .. } => false,
        };
        run.results.became(&case.group, &name, |_| true, all)
    }
}

impl Workspace {
    /// Called after saving. Stop drops the checking task, so a late answer cannot launch Cargo.
    pub(crate) fn check_rust_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(run) = self.debugger.current_tests().filter(|run| run.runner == TestRunner::Cargo) else {
            return false;
        };
        let path = match &run.scope {
            TestScope::Named { path, .. } | TestScope::File(path) => path.clone(),
            _ => return false,
        };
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
        let answer = self.request(Request::Language { at, ask: LanguageAsk::RustTests }, cx);
        self.debugger.state = State::Checking(cx.spawn_in(window, async move |workspace, cx| {
            let answer = answer.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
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
                let scope = match editor.read(cx).selection(&run.scope, &cases) {
                    Ok(scope) => scope,
                    Err(reason) => return workspace.not_started(reason, cx),
                };
                run.rust.insert(path, cases);
                workspace.launch(window, cx, Some(scope));
            });
        }));
        true
    }

    /// Running all tests does not need the server. Its answer is only for the signs.
    pub(crate) fn match_rust_tests(&mut self, cx: &mut Context<Self>) {
        let run = self.debugger.run;
        self.sync_now(cx);
        for editor in self.editors.clone() {
            let document = &editor.read(cx).document;
            let Some(path) = document.path().filter(|path| path.ends_with(".rs") && !document.is_unsaved()) else {
                continue;
            };
            if self
                .debugger
                .tests
                .as_ref()
                .is_some_and(|tests| tests.rust.contains_key(path) || tests.changed.contains(path))
            {
                continue;
            }
            let at = Place { path: path.into(), version: document.version(), point: Point { line: 0, utf16: 0 } };
            let path = path.to_owned();
            let answer = self.request(Request::Language { at, ask: LanguageAsk::RustTests }, cx);
            cx.spawn(async move |workspace, cx| {
                if let Ok(Response::RustTests(cases)) = answer.await {
                    let _ = workspace.update(cx, |workspace, cx| {
                        if workspace.debugger.run == run
                            && let Some(tests) = &mut workspace.debugger.tests
                        {
                            tests.rust.insert(path, cases);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }
}
