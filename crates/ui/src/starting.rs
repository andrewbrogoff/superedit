//! Starting and stopping a program, under the debugger or without it.
//!
//! Both read the files on disk, so unsaved text is saved first, and files with breakpoints are read again. If a save does not
//! work, nothing starts. Then, for a program that somebody has built, its time is compared with that of its source. `debugger` takes over
//! once the backend was asked to start it. The tests of `test_run` start and stop here too.

use crate::button::sign_button;
use crate::debugger::{DebugAsk, Started, State};
use crate::document::{Document, name_of};
use crate::editor::{Editor, LastEdit};
use crate::font::with_keycaps;
use crate::highlight::Language;
use crate::icon::{RUN, START, STOP, icon};
use crate::keys::{RunProgram, StartDebugging, StopDebugging};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{Context, Div, Entity, PathPromptOptions, Pixels, Window, div, prelude::*, px, rgb};
use protocol::{DebugRequest, Dialect, Launch, TestRunner, TestScope};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::SystemTime;

const ICON: Pixels = px(16.0);

/// For what gets narrower long before everything beside it. Very small numbers for the rest would not do: if all of them together are
/// below one, not all that is too wide goes away.
const FIRST: f32 = 1_000_000.0;

/// The names beside it stay readable in a window of usual size.
const WIDEST_RESULT: Pixels = px(360.0);

/// The state of a text that no document ever has, see [`text::Buffer::state`].
const NEVER: u64 = u64::MAX;

/// What happens to the program that the user picks.
#[derive(Clone, Copy, PartialEq)]
enum Then {
    Debug,
    Run,
    /// It only becomes the next one, and the bar names it.
    Wait,
}

/// Whether the file itself can be started. Other programs must be built.
fn is_script(path: &str) -> bool {
    path.ends_with(".py") || Dialect::of(path).is_some_and(Dialect::runs_in_node)
}

fn is_source_of_built(path: &str) -> bool {
    matches!(Language::of(path), Some(Language::Rust | Language::C | Language::Cpp | Language::Zig))
}

/// Choosing the program.
impl Workspace {
    pub(crate) fn front_path(&self, cx: &Context<Self>) -> Option<String> {
        self.editor()?.read(cx).document.path().map(String::from)
    }

    /// The program that starts next, if that is known.
    ///
    /// Unless the user has chosen another one since, it is the one that was started last, also if another file is in front. After a stop
    /// in some other file of it, that file is in front, but the user wants to start the program again. Its name is always in the bar, and
    /// a click there chooses another.
    fn next_program(&self, cx: &Context<Self>) -> Option<String> {
        let known = self.debugger.chosen.as_ref().or(self.debugger.last.as_ref()).cloned();
        known.or_else(|| self.front_path(cx).filter(|path| is_script(path)))
    }

    pub(crate) fn start_debugging(&mut self, _: &StartDebugging, window: &mut Window, cx: &mut Context<Self>) {
        self.start_next(Then::Debug, window, cx);
    }

    pub(crate) fn run_program(&mut self, _: &RunProgram, window: &mut Window, cx: &mut Context<Self>) {
        self.start_next(Then::Run, window, cx);
    }

    fn start_next(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.is_none() {
            return;
        }
        if self.trusted != Some(true) {
            return self.ask_for_trust(window, cx);
        }
        match self.next_program(cx) {
            Some(program) => self.start(program, then, window, cx),
            None if self.front_path(cx).is_some_and(|path| is_source_of_built(&path)) => {
                self.ask_for_built(then, window, cx)
            }
            None => self.ask_for_program(then, window, cx),
        }
    }

    /// The program that the bar names.
    fn named_program(&self, cx: &Context<Self>) -> Option<String> {
        self.next_program(cx).or_else(|| self.debugger.built.clone())
    }

    /// Lets the user choose a program among those at hand, or type the arguments of the one that the bar names.
    fn ask_for_program(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        if self.trusted != Some(true) {
            return self.ask_for_trust(window, cx);
        }
        let front = self.front_path(cx).filter(|path| is_script(path));
        let mut programs = Vec::new();
        let named = self.named_program(cx);
        let known = [named.clone(), self.debugger.last.clone(), front, self.debugger.built.clone()];
        for program in known.into_iter().flatten() {
            if !programs.contains(&program) {
                programs.push(program);
            }
        }
        let mut answers = vec!["Cancel".to_owned()];
        let (question, verb) = match then {
            Then::Debug => ("What do you want to debug?", "Debug "),
            Then::Run => ("What do you want to run?", "Run "),
            Then::Wait => ("Which program do you want to start next?", ""),
        };
        answers.extend(programs.iter().map(|program| format!("{verb}{}", self.path_inside(program))));
        answers.push("Choose a file…".into());
        answers.extend(named.iter().map(|program| format!("Arguments of {}…", name_of(Some(program)))));
        let answers: Vec<_> = answers.iter().map(String::as_str).collect();
        let detail = "A Python, JavaScript or TypeScript file, or a program that you have built. \
            superedit does not build programs yet, and Node runs no .jsx or .tsx files.";
        let choose_file = programs.len() + 1;
        self.debugger.choices = programs;
        self.ask_user(question, detail, &answers, window, cx, move |workspace, answer, window, cx| {
            let mut programs = std::mem::take(&mut workspace.debugger.choices);
            if (1..choose_file).contains(&answer) && answer <= programs.len() {
                workspace.picked(programs.swap_remove(answer - 1), then, window, cx);
            } else if answer == choose_file {
                workspace.ask_for_built(then, window, cx);
            } else if answer == choose_file + 1 && !programs.is_empty() {
                // The one that the bar names is the first of them.
                workspace.ask_for_arguments(programs.swap_remove(0), window, cx);
            }
        });
    }

    fn picked(&mut self, program: String, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        if then == Then::Wait {
            self.debugger.chosen = Some(program);
            return cx.notify();
        }
        self.start(program, then, window, cx);
    }

    /// Lets the user pick the file of a program.
    fn ask_for_built(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = match then {
            Then::Debug => "Debug",
            Then::Run => "Run",
            Then::Wait => "Choose",
        };
        let prompt = Some(prompt.into());
        let chosen =
            cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt });
        cx.spawn_in(window, async move |workspace, cx| {
            let Ok(chosen) = chosen.await else { return };
            let _ = workspace.update_in(cx, |workspace, window, cx| match chosen {
                Ok(paths) => {
                    let path = paths.into_iter().flatten().next();
                    if let Some(program) = path.and_then(|path| workspace.in_unicode(path, cx)) {
                        if !is_script(&program) {
                            workspace.debugger.built = Some(program.clone());
                        }
                        workspace.picked(program, then, window, cx);
                    }
                }
                Err(error) => workspace.tell(format!("No program can be chosen here: {error}"), cx),
            });
        })
        .detach();
    }
}

/// Starting and stopping.
impl Workspace {
    fn start(&mut self, program: String, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        // A file dialog can start a program behind another question. Only a new question replaces the old choices.
        let immediate = if self.debugger.is_active() {
            self.debugger.choices = vec![program];
            None
        } else {
            Some(program)
        };
        let choose = move |workspace: &mut Self| {
            workspace.debugger.last = immediate.or_else(|| workspace.debugger.choices.pop());
            workspace.debugger.chosen = None;
            workspace.debugger.is_plain = then == Then::Run;
            workspace.debugger.is_testing = false;
        };
        self.start_chosen(choose, window, cx);
    }

    /// Starts what `choose` puts into `debugger`, a program or the tests. If there is one already, the user is asked first.
    pub(crate) fn start_chosen(
        &mut self,
        choose: impl FnOnce(&mut Self) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.debugger.is_active() {
            choose(self);
            return self.save_and_start(window, cx);
        }
        let question = match (self.debugger.current_tests(), &self.debugger.last) {
            (None, Some(program)) => {
                let what = if self.debugger.is_plain { "running" } else { "being debugged" };
                format!("{} is still {what}.", self.path_inside(program))
            }
            _ => "The tests are still running.".into(),
        };
        let answers = ["Cancel", "Stop and start again"];
        let detail = "Only one program, or the tests, can run at a time.";
        self.ask_user(&question, detail, &answers, window, cx, move |workspace, answer, window, cx| {
            if answer == 1 {
                workspace.stop_debugging(&StopDebugging, window, cx);
                choose(workspace);
                workspace.save_and_start(window, cx);
            }
        });
    }

    fn save_and_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Even if nothing starts, or what the last one printed would look like the output of this one.
        self.current_outputs().for_each(|output| output.update(cx, |printout, cx| printout.clear(cx)));
        self.new_tests_keep_focus(window, cx);
        if self.backend.outbox.is_none() {
            return self.not_started(": the backend ended", cx);
        }
        self.debugger.run += 1;
        self.debugger.state = State::Saving;
        self.look_at_closed("", cx);
        if self.leaves_out_some() {
            return self.go_on_starting(window, cx);
        }
        cx.set_global(LastEdit(None)); // Not later, because the user can go on typing while the files are saved.
        for editor in self.editors.clone() {
            let document = &editor.read(cx).document;
            // A new document without a place is no part of the program.
            if document.path().is_some() && document.conflict().is_none() {
                self.save(&editor, window, cx);
            }
        }
        self.go_on_starting(window, cx);
    }

    /// Whether the user wants to run the tests without some of the unsaved texts.
    fn leaves_out_some(&self) -> bool {
        self.debugger.current_tests().is_some_and(|tests| !tests.left_out.is_empty())
    }

    /// Must be called after each save, and after each file that was read. Goes on once all are done.
    pub(crate) fn go_on_starting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if !matches!(self.debugger.state, State::Saving) {
            return;
        }
        let documents = || self.editors.iter().map(|editor| &editor.read(cx).document);
        // While the user chooses another place for a text, it is not saved, and the program would run the old one.
        let is_kept_back = |document: &&Document| {
            document.conflict().is_some() || document.path().is_some() && document.choosing_place
        };
        if let Some(document) = documents().find(is_kept_back).filter(|_| !self.leaves_out_some()) {
            let name = name_of(document.path()).to_owned();
            return self.give_up_starting(&name, cx);
        }
        // A file that is being read may have other lines than we know, and then its breakpoints are elsewhere.
        let must_wait = documents().any(|document| document.saving.is_some() || document.reading);
        if must_wait || self.backend.is_reading_closed() || self.tree.moving.is_some() {
            return;
        }
        // The user can have typed on while the files were being saved, and then the breakpoints are at other lines in the file.
        let has_changed = |document: &&Document| document.path().is_some() && document.is_unsaved();
        let is_debugged_test = self.debugger.current_tests().is_some_and(|tests| tests.selected.is_debugged);
        if let Some(document) = documents().find(has_changed).filter(|_| is_debugged_test) {
            let name = name_of(document.path()).to_owned();
            return self.give_up_starting(&name, cx);
        }
        // Renames may finish during a question or a save. The tool will report the new names from the start.
        if self.debugger.is_testing
            && let Some(mut tests) = self.debugger.tests.take()
        {
            if let TestScope::File(path) | TestScope::Named { path, .. } = &mut tests.selected.scope {
                self.test_panel.follow_moves(path);
                tests.what = self.name_of_tests(&tests.selected.scope);
            }
            if tests.selected.replaced.take().is_some_and(|replaced| replaced.get()) {
                tests.lose_line();
            }
            if let Some((path, line)) = &mut tests.selected.place {
                if !self.test_panel.follow_moves(path) {
                    *line = None;
                    tests.origin = None;
                } else if let Some((editor, state)) = tests.origin.take() {
                    // A save may have closed its tab. A different tab under the same name has its own history.
                    let same = match self.position(path, cx) {
                        Some(index) => self.editors[index] == editor,
                        None => !tests.missed_changes && self.find(editor.entity_id()).is_none(),
                    };
                    let text = &editor.read(cx).document;
                    if same {
                        tests.files.files.insert(path.clone(), text.disk_stamp());
                    }
                    *line = line
                        .filter(|_| same && text.conflict().is_none())
                        .and_then(|line| text.line_between(line, state, text.saved_state()));
                } else if tests.missed_changes || tests.changed.contains(path) {
                    // The rerun began with the file closed. No editor can trace this change for us.
                    *line = None;
                }
            }
            for name in &mut tests.left_out {
                let mut path = Path::new(&self.tree.root).join(&*name).display().to_string();
                self.test_panel.follow_moves(&mut path);
                *name = self.path_inside(&path);
            }
            self.test_panel.at_launch = self.test_panel.moves.get_or_insert_default().len();
            self.debugger.tests = Some(tests);
        }
        let program = self.debugger.last.clone().unwrap_or_default();
        if self.check_rust_tests(window, cx) {
            return;
        }
        let is_built = !self.debugger.is_testing && !is_script(&program);
        let source = self.front_path(cx).filter(|path| is_built && is_source_of_built(path));
        let Some(source) = source else { return self.launch(window, cx, None) };
        let paths = (program.clone(), source.clone());
        let is_older = cx.background_spawn(async move {
            let time = |path: &str| fs::metadata(path).and_then(|file| file.modified()).ok();
            // If it is not there, the debugger says so.
            time(&paths.0).zip(time(&paths.1)).is_some_and(|(program, source)| program < source)
        });
        self.debugger.state = State::Checking(cx.spawn_in(window, async move |workspace, cx| {
            let is_older = is_older.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                if is_older { workspace.ask_about_old(&source, window, cx) } else { workspace.launch(window, cx, None) }
            });
        }));
    }

    /// The program is older than its source, so breakpoints would be at wrong lines.
    fn ask_about_old(&mut self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.program_is_over("Not started", cx);
        let program = self.debugger.last.clone().unwrap_or_default();
        let question = format!("{} is older than {}.", self.path_inside(&program), self.path_inside(source));
        let is_plain = self.debugger.is_plain;
        let detail = if is_plain {
            "It does not do yet what the source says. Build it again first."
        } else {
            "It may stop at wrong lines. Build it again first."
        };
        let answers = ["Cancel", "Start anyway"];
        self.ask_user(&question, detail, &answers, window, cx, move |workspace, answer, window, cx| {
            // The dialog of the system or a shortcut may have started another one in the meantime.
            if answer == 1 && !workspace.debugger.is_active() {
                (workspace.debugger.last, workspace.debugger.is_plain) = (Some(program), is_plain);
                workspace.launch(window, cx, None);
            }
        });
    }

    /// Asks the backend to start the program or the tests.
    pub(crate) fn launch(&mut self, window: &Window, cx: &mut Context<Self>, selection: Option<protocol::TestScope>) {
        let needs_python = match self.debugger.current_tests() {
            Some(tests) => tests.runner == TestRunner::Pytest,
            None => self.debugger.last.as_ref().is_some_and(|program| program.ends_with(".py")),
        };
        if needs_python && let Some(reason) = self.unusable_python(cx) {
            return self.not_started(&format!(": {reason}\nIt is asked again now."), cx);
        }
        let program = self.debugger.last.clone().unwrap_or_default();
        let args = if self.debugger.is_testing { Ok(Vec::new()) } else { self.arguments_of(&program) };
        let args = match args {
            Ok(args) => args,
            Err(reason) => return self.not_started(&format!(". {reason}"), cx),
        };
        self.debugger.state = State::Starting;
        let is_debugged = self.debugger.uses_debugger();
        if self.debugger.is_in_debug_panel() {
            self.show_debug_panel(window, cx)
        } else {
            self.show_test_panel(window, cx)
        }
        let mut files = HashMap::new();
        for editor in &self.editors {
            editor.update(cx, |editor, _| {
                let document = &editor.document;
                files.extend(document.path().map(|path| (path.to_owned(), document.disk_stamp())));
                // What was typed since the save is not in the file.
                editor.started_with = is_debugged.then(|| document.saved_state());
            });
        }
        let mut started = Started { files, at: SystemTime::now(), moves: Vec::new() };
        let breakpoints = if is_debugged { self.all_breakpoints(cx) } else { Vec::new() };
        if is_debugged {
            self.debugger.started = started.clone();
            let closed = self.closed_breakpoints.iter().map(|(path, closed)| (path.clone(), closed.stamp));
            self.debugger.started.files.extend(closed);
        }
        let request = if let Some(tests) = self.debugger.tests.as_mut().filter(|_| self.debugger.is_testing) {
            for (path, stamp) in tests.files.files.drain() {
                started.files.entry(path).or_insert(stamp);
            }
            tests.files = started;
            tests.first_reads.clear();
            tests.changed.clear();
            tests.missed_changes = false;
            tests.node_states.clear();
            let scope = selection.unwrap_or_else(|| tests.selected.for_runner());
            if let protocol::TestScope::Cargo { features, .. } | protocol::TestScope::CargoTarget { features, .. } =
                &scope
            {
                tests.features.clone_from(features);
            }
            if is_debugged {
                DebugRequest::DebugTest { runner: tests.runner, scope, breakpoints }
            } else {
                DebugRequest::RunTests(tests.runner, scope)
            }
        } else if is_debugged {
            DebugRequest::Launch(Launch { program, args, cwd: self.tree.root.clone(), breakpoints })
        } else {
            DebugRequest::Run { program, args }
        };
        self.ask_debugger(request, DebugAsk::Launch { run: self.debugger.run }, cx);
        self.look_at_new_tests(cx);
        cx.notify();
    }

    /// Finds out whether a document that was just opened has the text with which the program was started.
    pub(crate) fn compare_with_start(&self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        if !self.debugger.has_debugger() {
            return;
        }
        let document = &editor.read(cx).document;
        // A new document is no part of the program.
        let mut state = NEVER;
        if let Some(file) = document.path()
            && let Some(original) = self.debugger.started.original_path(file)
        {
            let same = self.debugger.started.matches_original(&original, document.stamp());
            if same != Some(false) {
                state = document.state();
            }
            if same.is_none() {
                self.compare_time_with_start(editor, file.into(), original.into_owned(), cx);
            }
        }
        editor.update(cx, |editor, _| editor.started_with = Some(state));
    }

    /// Nobody knows what this file held when the program was started. But its time tells whether it was written since.
    fn compare_time_with_start(&self, editor: &Entity<Editor>, file: String, original: String, cx: &mut Context<Self>) {
        let (start, stamp) = (self.debugger.started.at, editor.read(cx).document.stamp());
        let time = cx.background_spawn(async move { fs::metadata(file).and_then(|file| file.modified()) });
        let editor = editor.clone();
        cx.spawn(async move |workspace, cx| {
            let is_same = time.await.is_ok_and(|time| time <= start);
            let _ = workspace.update(cx, |workspace, cx| {
                if workspace.debugger.started.at != start {
                    return; // This was about an older program.
                }
                if is_same {
                    workspace.debugger.started.files.insert(original, stamp);
                } else {
                    editor.update(cx, |editor, cx| {
                        editor.started_with = editor.started_with.map(|_| NEVER); // Unless the program is over by now.
                        cx.notify();
                    });
                }
            });
        })
        .detach();
    }

    /// Nothing starts, because the debugger would read an old text of this document.
    pub(crate) fn give_up_starting(&mut self, name: &str, cx: &mut Context<Self>) {
        if matches!(self.debugger.state, State::Saving) {
            self.not_started(&format!(", because {name} is not saved"), cx);
        }
    }

    pub(crate) fn not_started(&mut self, why: &str, cx: &mut Context<Self>) {
        let what = match (self.debugger.current_tests(), &self.debugger.last) {
            (None, Some(program)) => format!("{} was", self.path_inside(program)),
            _ => "The tests were".into(),
        };
        self.forget_failure();
        let failure = format!("{what} not started{why}");
        self.debugger.failure = Some(failure.clone());
        self.tell(failure, cx);
        self.program_is_over("Not started", cx);
    }

    /// Must be called when a newer start has worked, or has failed too.
    pub(crate) fn forget_failure(&mut self) {
        if let Some(failure) = self.debugger.failure.take() {
            self.messages.retain(|message| *message != failure);
        }
    }

    /// Ends the program or the tests, or their start. What the backend still says about it is dropped.
    pub(crate) fn stop_debugging(&mut self, _: &StopDebugging, _: &mut Window, cx: &mut Context<Self>) {
        if self.debugger.is_active() {
            let was_sent = self.debugger.was_sent();
            self.debugger.run += 1;
            let how = self.debugger.current_tests().map_or("Stopped".into(), |tests| tests.progress("Stopped"));
            self.program_is_over(&how, cx);
            if was_sent {
                self.ask_debugger(DebugRequest::Stop, DebugAsk::Stop, cx);
            }
        }
    }
}

/// The right end of the bar on top.
impl Workspace {
    pub(crate) fn render_starting(&self, cx: &mut Context<Self>) -> Div {
        let theme = theme(cx);
        let program = self.named_program(cx);
        let name = program.as_deref().map_or("Choose a program", |path| name_of(Some(path))).to_owned();
        // Only how many, because one of them can be a password.
        let count = program.and_then(|program| self.arguments_of(&program).ok()).map_or(0, |args| args.len());
        let count = match count {
            0 => None,
            1 => Some("1 argument".to_owned()),
            _ => Some(format!("{count} arguments")),
        };
        let hint = match &count {
            None => format!("Program: {name}"),
            Some(count) => format!("Program: {name} with {count}"),
        };
        let label = div().debug_selector(|| format!("program:{name}")).max_w(px(200.0)).truncate();
        let label = label.child(with_keycaps(name.clone()));
        let count = count.map(|count| div().debug_selector(|| count.clone()).flex_none().child(format!("· {count}")));
        let label = div().min_w_0().flex().gap_1().child(label.min_w_0()).children(count);
        let choose = sign_button("program", hint, None, label, false, cx)
            .h(px(24.0))
            .px_2()
            .min_w_0()
            .flex_shrink(self.shrink_of_names())
            .rounded_md()
            .on_click(cx.listener(|workspace, _, window, cx| workspace.ask_for_program(Then::Wait, window, cx)));
        let run = sign_button("run", "Run", Some(&RunProgram), icon(RUN, ICON, theme.accent), false, cx)
            .size(px(24.0))
            .rounded_md()
            .on_click(cx.listener(|workspace, _, window, cx| workspace.run_program(&RunProgram, window, cx)));
        let start = sign_button("debug", "Debug", Some(&StartDebugging), icon(START, ICON, theme.accent), false, cx)
            .size(px(24.0))
            .rounded_md()
            .on_click(cx.listener(|workspace, _, window, cx| workspace.start_debugging(&StartDebugging, window, cx)));
        // For the short time of a step, this would only flicker.
        let doing = if self.looks_paused() { "Paused".into() } else { self.debugger.doing() };
        let doing = div().debug_selector(|| format!("program is:{doing}")).min_w_0().truncate().child(doing);
        // If there is little room, this gives way before the name of the program.
        let doing = if self.debugger.is_testing {
            doing.flex_shrink(1.0).max_w(WIDEST_RESULT)
        } else {
            doing.flex_shrink(FIRST)
        };
        let row = div().flex_auto().min_w(px(120.0)).flex().justify_end().items_center().gap_1();
        row.text_color(rgb(theme.faint_text))
            .children(self.render_environment(cx))
            .child(doing)
            .child(choose)
            .child(run)
            .child(start)
            .child(self.stop_button("stop", cx))
    }

    /// How much the names in the bar give way if there is little room. The result of tests needs it more than they do.
    pub(crate) fn shrink_of_names(&self) -> f32 {
        if self.debugger.is_testing { FIRST } else { 1.0 }
    }

    pub(crate) fn stop_button(&self, id: &'static str, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let is_active = self.debugger.is_active();
        let colour = theme(cx).error;
        sign_button(id, "Stop", Some(&StopDebugging), icon(STOP, ICON, colour), false, cx)
            .size(px(24.0))
            .rounded_md()
            .when(!is_active, |button| button.opacity(0.4))
            .on_click(cx.listener(|workspace, _, window, cx| workspace.stop_debugging(&StopDebugging, window, cx)))
    }
}
