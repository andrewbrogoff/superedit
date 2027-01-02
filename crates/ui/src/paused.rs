//! A paused program: the functions that it is in, and what their variables hold. `debug_panel` shows all this.
//!
//! The debugger knows frames and variables by numbers, which mean nothing any more once the program has run on. So each stop, each step
//! and each choice of another function raises [`Paused::number`], and an answer that belongs to an older number is dropped.
//!
//! Most steps take a few milliseconds. If the panel was empty until the next stop, it would flicker with each of them. So it goes on
//! showing the last stop for a moment, until everything about the next one is there.

use crate::backend::Asked;
use crate::breakpoints::{first_letter, line_of};
use crate::debugger::{DebugAsk, State};
use crate::document::explain;
use crate::editor::{Editor, LastEdit};
use crate::popup::{Content, Popup};
use crate::workspace::{Goal, Workspace};
use gpui::{App, Context, Entity, ScrollStrategy, Task, Window};
use protocol::{DebugRequest, Failure, Frame, Request, Response, Step, Variable};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use text::Point;

/// How long the last stop is shown after a step.
const FADE: Duration = Duration::from_millis(200);

/// If the user has edited something this lately, a stop does not take the keyboard. What they type next would go into another file.
const TYPING: Duration = Duration::from_secs(2);

pub(crate) struct Paused {
    /// Rises whenever the numbers of the debugger become worthless.
    pub number: u64,
    /// How many answers with this number are still to come.
    waiting: usize,
    /// Why it stopped, in a few words.
    why: String,
    /// What else there is to say about it.
    notes: Vec<String>,
    is_error: bool,
    frames: Vec<Frame>,
    chosen: usize,
    /// The groups of variables of the chosen function.
    groups: Vec<Node>,
    /// What the user has had worked out there last. It stands above the groups.
    answer: Option<Node>,
    /// Why there is no answer, or none yet.
    pub said: Option<Result<&'static str, String>>,
    /// An expression may have changed the variables. These rows of them stay until all of the new ones are there.
    older_rows: Option<Vec<Row>>,
    /// What the user has opened or closed.
    opened: HashMap<Key, bool>,
    /// The variable that the user has chosen. After a step it is chosen again, as soon as it is there.
    wanted: Key,
    before: Before,
    pub shown: Shown,
    /// Ends the time in which the last stop is shown.
    fading: Task<()>,
}

/// The name of a variable and those around it, from the group on. The second `x` in a function is `x 2`, and the first is `x 1`.
type Key = Vec<String>;

struct Node {
    variable: Variable,
    /// `None` until it was opened.
    inside: Option<Inside>,
}

enum Inside {
    Asked,
    Known(Vec<Node>),
    /// It cannot be shown, for this reason.
    Failed(String),
}

/// The name of a function, its file, and how many others were called before it.
type Function = (String, Option<String>, usize);

/// Where [`Paused::answer`] is, in the place of a node. The groups begin at 0.
const ANSWER: usize = usize::MAX;

/// What the last stop has shown, to find out what has changed since.
#[derive(Default)]
struct Before {
    function: Option<Function>,
    values: HashMap<Key, String>,
}

/// What the panel shows.
#[derive(Default)]
pub(crate) struct Shown {
    pub why: String,
    pub notes: Vec<String>,
    pub frames: Vec<Frame>,
    pub chosen_frame: usize,
    pub rows: Vec<Row>,
    pub chosen_row: usize,
    /// The program has run on since. Nothing in it can be used.
    pub is_old: bool,
}

/// A line of the tree of variables.
#[derive(Clone)]
pub(crate) struct Row {
    pub key: Key,
    pub depth: usize,
    pub name: String,
    pub value: String,
    /// Whether it is open, or `None` if there is nothing inside.
    pub is_open: Option<bool>,
    pub is_changed: bool,
    /// Whether it is what an expression has given, and not a variable.
    pub is_answer: bool,
}

impl Paused {
    pub fn new() -> Self {
        Self {
            number: 0,
            waiting: 0,
            why: String::new(),
            notes: Vec::new(),
            is_error: false,
            frames: Vec::new(),
            chosen: 0,
            groups: Vec::new(),
            answer: None,
            said: None,
            older_rows: None,
            opened: HashMap::new(),
            wanted: Key::new(),
            before: Before::default(),
            shown: Shown::default(),
            fading: Task::ready(()),
        }
    }

    /// Forgets everything that the debugger said, but not what is shown.
    fn clear(&mut self) {
        self.next_number();
        self.why.clear();
        self.notes.clear();
        self.frames.clear();
        self.chosen = 0;
        self.forget_function();
    }

    fn forget_function(&mut self) {
        self.groups.clear();
        (self.answer, self.said, self.older_rows) = (None, None, None);
    }

    /// Forgets the program. What the user has opened stays open in the next one.
    pub fn end(&mut self) {
        self.clear();
        self.before = Before::default();
        self.shown = Shown::default();
    }

    /// The panel can still show the previous stop, and its values must follow the same function through a rename.
    pub fn source_paths(&mut self) -> impl Iterator<Item = &mut String> {
        let frames = self.frames.iter_mut().chain(&mut self.shown.frames);
        let before = self.before.function.as_mut().and_then(|(_, path, _)| path.as_mut());
        frames.filter_map(|frame| frame.place.as_mut().map(|(path, _)| path)).chain(before)
    }

    fn next_number(&mut self) {
        self.number += 1;
        self.waiting = 0;
    }

    /// Notes what the chosen function shows, before the program runs on. After quick steps, not all of it was told yet. What was told at
    /// an earlier stop then stays, so what has changed since is still marked.
    fn remember_values(&mut self) {
        let function = self.function();
        if function.is_some() && function != self.before.function {
            self.before = Before { function, values: HashMap::new() };
        }
        let values = self.rows().into_iter().map(|row| (row.key, row.value));
        self.before.values.extend(values);
    }

    fn function(&self) -> Option<Function> {
        let frame = self.frames.get(self.chosen)?;
        let file = frame.place.as_ref().map(|(path, _)| path.clone());
        Some((frame.name.clone(), file, self.frames.len() - self.chosen))
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let before = Some(&self.before).filter(|before| before.function == self.function());
        self.visit(&mut |place, key, node, is_open| {
            let Variable { name, value, .. } = &node.variable;
            let row = |key: Key, name: &str, value: &str| Row {
                depth: key.len() - 1,
                name: name.into(),
                value: value.into(),
                is_open: None,
                is_answer: place[0] == ANSWER,
                is_changed: before.and_then(|before| before.values.get(&key)).is_some_and(|old| old != value),
                key,
            };
            let inside = (node.variable.reference > 0).then_some(is_open);
            rows.push(Row { is_open: inside, ..row(key.clone(), name, value) });
            let remark = match &node.inside {
                Some(Inside::Failed(reason)) => reason,
                Some(Inside::Known(inside)) if inside.is_empty() => "Nothing is in here",
                _ => return,
            };
            if is_open {
                rows.push(row([&key[..], &[String::new()]].concat(), "", remark));
            }
        });
        if let Some(older) = &self.older_rows {
            rows.retain(|row| row.is_answer);
            rows.extend_from_slice(older);
        }
        rows
    }

    /// Calls `look` with every node that is not inside a closed one, from top to bottom: with its place, its key, and whether it is open.
    fn visit(&self, look: &mut impl FnMut(&[usize], &Key, &Node, bool)) {
        self.visit_inside(self.answer.as_slice(), &[ANSWER], &[], look);
        self.visit_inside(&self.groups, &[], &[], look);
    }

    fn visit_inside(
        &self,
        nodes: &[Node],
        around: &[usize],
        names_around: &[String],
        look: &mut impl FnMut(&[usize], &Key, &Node, bool),
    ) {
        // What the user most likely wants to see. JavaScript has the variables of the block before those of the function.
        let is_local = |node: &Node| node.variable.name.starts_with("Local");
        let usually_open = if around.is_empty() { nodes.iter().position(is_local).unwrap_or(0) + 1 } else { 0 };
        let mut counts = HashMap::new();
        for (index, node) in nodes.iter().enumerate() {
            let name = &node.variable.name;
            let count: &mut usize = counts.entry(name).or_default();
            *count += 1;
            let key = [names_around, &[format!("{name} {count}")]].concat();
            let place = [around, &[index]].concat();
            let is_open = node.variable.reference > 0 && *self.opened.get(&key).unwrap_or(&(index < usually_open));
            look(&place, &key, node, is_open);
            if let (true, Some(Inside::Known(inside))) = (is_open, &node.inside) {
                self.visit_inside(inside, &place, &key, look);
            }
        }
    }

    pub fn choose_row(&mut self, index: usize) {
        self.shown.chosen_row = index.min(self.shown.rows.len().saturating_sub(1));
        self.wanted = self.shown.rows.get(self.shown.chosen_row).map(|row| row.key.clone()).unwrap_or_default();
    }

    /// Copies all that the panel needs.
    fn show(&mut self) {
        let rows = self.rows();
        let chosen = rows.iter().position(|row| row.key == self.wanted);
        self.shown = Shown {
            why: self.why.clone(),
            notes: self.notes.clone(),
            frames: self.frames.clone(),
            chosen_frame: self.chosen,
            chosen_row: chosen.unwrap_or(self.shown.chosen_row.min(rows.len().saturating_sub(1))),
            rows,
            is_old: false,
        };
    }

    fn node(&mut self, place: &[usize]) -> Option<&mut Node> {
        let (mut nodes, place) = match place {
            [ANSWER, place @ ..] => (self.answer.as_mut_slice(), place),
            _ => (&mut self.groups[..], place),
        };
        let (last, around) = place.split_last()?;
        for index in around {
            let Some(Inside::Known(inside)) = &mut nodes.get_mut(*index)?.inside else { return None };
            nodes = inside;
        }
        nodes.get_mut(*last)
    }
}

/// The debugger's answers, from the stop to the variables. Each brings the next question.
impl Workspace {
    pub(crate) fn has_stopped(&mut self, thread: i64, reason: &str, cx: &mut Context<Self>) {
        self.paused.clear();
        let (why, error) = in_words(reason);
        self.paused.why = why.into();
        self.paused.notes.extend(error.map(String::from));
        if reason.starts_with("EOFError") {
            self.paused.notes.push("A program cannot ask for input here yet.".into());
        }
        self.paused.is_error = error.is_some();
        self.mark_paused_lines(cx);
        self.look_at_stop(thread, cx);
    }

    fn look_at_stop(&mut self, thread: i64, cx: &mut Context<Self>) {
        self.debugger.state = State::Paused { thread };
        let asked = DebugAsk::Stack { number: self.paused.number };
        self.ask_about_stop(Request::Debug(DebugRequest::Stack { thread }), asked, cx);
    }

    /// Asks something that has an answer only until the program runs on.
    fn ask_about_stop(&mut self, request: Request, asked: DebugAsk, cx: &mut Context<Self>) {
        self.paused.waiting += 1;
        self.ask(request, Asked::Debug(asked), cx);
    }

    /// Must be called with every such answer. Returns whether it still counts.
    pub(crate) fn is_about_this_stop(&mut self, number: u64) -> bool {
        let is_now = number == self.paused.number;
        if is_now {
            self.paused.waiting -= 1;
        }
        is_now
    }

    pub(crate) fn stack_was_told(
        &mut self,
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(Response::Frames(mut frames)) => {
                for (path, _) in frames.iter_mut().filter_map(|frame| frame.place.as_mut()) {
                    *path = self.debugger.started.current_path(own_name(path, &self.tree.root));
                }
                // An error is often found by code of the language itself, or of a library. The user wants to see their own.
                let is_own = |frame: &Frame| frame.place.as_ref().is_some_and(|(path, _)| self.is_own_file(path));
                let own = frames.iter().position(is_own).filter(|_| self.paused.is_error);
                self.paused.frames = frames;
                self.look_for_source(own.unwrap_or(0), window, cx);
            }
            Err(failure) => self.paused.notes.push(format!("The debugger cannot say where: {}", explain(failure))),
            Ok(_) => {}
        }
    }

    /// Whether a file is in the open folder, and not one of the libraries that npm or Python puts there.
    fn is_own_file(&self, path: &str) -> bool {
        let inside = Path::new(path).strip_prefix(&self.tree.root);
        inside.is_ok_and(|inside| !inside.iter().any(|name| name == "node_modules" || name == "site-packages"))
    }

    /// Chooses the first function whose source can be shown, from this one on.
    fn look_for_source(&mut self, start: usize, window: &mut Window, cx: &mut Context<Self>) {
        let frames = &self.paused.frames;
        let Some(first) = frames.first() else { return };
        let Some(index) = (start..frames.len()).find(|index| frames[*index].place.is_some()) else {
            self.paused.notes.push("There is no source code for this place.".into());
            return self.choose_frame(0, cx);
        };
        if first.place.is_none() {
            let note = format!("There is no source code for {}. The line shown is the one that led there.", first.name);
            if !self.paused.notes.contains(&note) {
                self.paused.notes.push(note);
            }
        }
        self.show_frame(index, false, window, cx);
    }

    /// Shows the line of a function, and asks for its variables. If its file cannot be read, the user wants to know that only if it was
    /// them who chose it. Otherwise the next function is tried.
    fn show_frame(&mut self, index: usize, by_user: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, _)) = self.paused.frames[index].place.clone() else { return self.choose_frame(index, cx) };
        if self.position(&path, cx).is_some() {
            self.choose_frame(index, cx);
            return self.go_to_paused_line(window, cx);
        }
        if self.is_moving(&path) || self.reserved(&path) {
            self.paused.notes.push(self.wait_for_move());
            return self.choose_frame(index, cx);
        }
        self.paused.next_number();
        let asked = DebugAsk::Source {
            path: path.clone(),
            also_open: false,
            number: self.paused.number,
            frame: index,
            by_user,
            acts: self.acts,
        };
        self.ask_about_stop(Request::ReadFile { path }, asked, cx);
    }

    /// `acts` counts what the user had done when the file was asked for.
    pub(crate) fn source_was_read(
        &mut self,
        path: String,
        (frame, by_user, acts): (usize, bool, u64),
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if result.is_err() && !by_user {
            // Such as a file of the language itself, on the computer that has built it.
            for frame in &mut self.paused.frames {
                frame.place.take_if(|(other, _)| *other == path);
            }
            return self.look_for_source(frame, window, cx);
        }
        // An explicit command-line position can arrive while this same read is still pending.
        let go_to_line = result.is_ok() && self.acts == acts && !self.backend.requested_carets.contains_key(&path);
        self.show_file(path, result, window, cx);
        self.choose_frame(frame, cx);
        if go_to_line {
            self.go_to_paused_line(window, cx);
        }
    }

    /// Marks the line of a function, and asks for its variables.
    fn choose_frame(&mut self, index: usize, cx: &mut Context<Self>) {
        self.paused.next_number();
        self.paused.chosen = index;
        self.paused.forget_function();
        self.mark_paused_lines(cx);
        self.ask_for_groups(cx);
    }

    fn ask_for_groups(&mut self, cx: &mut Context<Self>) {
        let Some(frame) = self.paused_frame() else { return };
        let asked = DebugAsk::Inside { number: self.paused.number, place: Vec::new() };
        self.ask_about_stop(Request::Debug(DebugRequest::Scopes { frame }), asked, cx);
    }

    /// The debugger's number for the chosen function, while the program is paused.
    pub(crate) fn paused_frame(&self) -> Option<i64> {
        self.paused.frames.get(self.paused.chosen).map(|frame| frame.id)
    }

    /// Shows what an expression has given. It may have changed any variable, so all of them are asked for again.
    pub(crate) fn show_answer(&mut self, result: Result<Option<Variable>, String>, cx: &mut Context<Self>) {
        let (answer, refusal) = result.map_or_else(|reason| (None, Some(Err(reason))), |answer| (answer, None));
        if let Some(Variable { name, .. }) = &answer {
            self.paused.wanted = vec![format!("{name} 1")];
        }
        let variables = self.paused.rows().into_iter().filter(|row| !row.is_answer);
        self.paused.older_rows = Some(variables.collect());
        self.paused.groups.clear();
        self.paused.answer = answer.map(|variable| Node { variable, inside: None });
        self.paused.said = refusal;
        self.paused.show();
        let row = self.paused.shown.chosen_row;
        self.debug_panel.variables.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        self.paused.next_number();
        self.ask_for_groups(cx);
        self.ask_for_opened(cx);
    }

    /// Takes in the groups of a function, or what is inside a variable.
    pub(crate) fn inside_was_told(
        &mut self,
        place: &[usize],
        result: Result<Response, Failure>,
        cx: &mut Context<Self>,
    ) {
        let node = |variable| Node { variable, inside: None };
        let inside = match result {
            Ok(Response::Variables(mut variables)) => {
                // Python's debugger puts groups such as "special variables" before the user's own variables.
                if !place.is_empty() {
                    variables.sort_by_key(|variable| variable.reference > 0 && variable.value.is_empty());
                }
                Inside::Known(variables.into_iter().map(node).collect())
            }
            Err(failure) => Inside::Failed(explain(failure)),
            Ok(_) => return,
        };
        match (self.paused.node(place), inside) {
            (Some(node), inside) => node.inside = Some(inside),
            (None, Inside::Known(groups)) => self.paused.groups = groups,
            (None, Inside::Failed(reason)) => {
                self.paused.notes.push(format!("There are no variables to see: {reason}"))
            }
            (None, Inside::Asked) => {}
        }
        self.ask_for_opened(cx);
    }

    /// Asks for the inside of everything that is open.
    fn ask_for_opened(&mut self, cx: &mut Context<Self>) {
        let mut unasked = Vec::new();
        self.paused.visit(&mut |place, _, node, is_open| {
            if is_open && node.inside.is_none() {
                unasked.push((place.to_vec(), node.variable.reference));
            }
        });
        for (place, reference) in unasked {
            if let Some(node) = self.paused.node(&place) {
                node.inside = Some(Inside::Asked);
            }
            let asked = DebugAsk::Inside { number: self.paused.number, place };
            self.ask_about_stop(Request::Debug(DebugRequest::Variables { reference }), asked, cx);
        }
    }

    /// Puts what is known on the screen. This must follow everything that changes it. Right after a step, it waits until all is there.
    pub(crate) fn show_stop(&mut self, cx: &mut Context<Self>) {
        let is_complete = self.debugger.is_paused() && self.paused.waiting == 0;
        if is_complete {
            self.paused.older_rows = None;
        }
        if is_complete || !self.paused.shown.is_old {
            let before = self.paused.shown.chosen_frame;
            self.paused.show();
            if self.paused.chosen != before {
                // In the middle it stays in view when another note makes the list lower.
                self.debug_panel.stack.scroll.scroll_to_item(self.paused.chosen, ScrollStrategy::Center);
            }
            cx.notify();
        }
    }
}

/// What the user does.
impl Workspace {
    /// Whether the panel and the keys are those of a paused program. This does not change for the short time of a step.
    pub(crate) fn looks_paused(&self) -> bool {
        self.debugger.is_paused() || self.paused.shown.is_old
    }

    /// Lets the program run on.
    pub(crate) fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        let State::Paused { thread } = self.debugger.state else { return };
        self.paused.remember_values();
        self.paused.clear();
        cx.set_global(LastEdit(None));
        self.paused.shown.is_old = true;
        self.paused.fading = cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(FADE).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.paused.shown.is_old = false;
                workspace.show_stop(cx);
            });
        });
        self.debugger.state = State::Running;
        self.mark_paused_lines(cx);
        let asked = DebugAsk::Step { number: self.paused.number, thread };
        self.ask_debugger(DebugRequest::Step { thread, step }, asked, cx);
        cx.notify();
    }

    /// The debugger could not do the step. If nothing else came since, the program is still where it was.
    pub(crate) fn step_failed(&mut self, number: u64, thread: i64, failure: Failure, cx: &mut Context<Self>) {
        if number == self.paused.number {
            self.tell(format!("The program could not go on: {}", explain(failure)), cx);
            self.paused.why = "Paused".into();
            self.look_at_stop(thread, cx);
        }
    }

    /// The user has chosen a function on the stack.
    pub(crate) fn use_frame(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // What is shown may be from before the last step.
        if self.debugger.is_paused() && !self.paused.shown.is_old && index < self.paused.frames.len() {
            cx.set_global(LastEdit(None));
            self.show_frame(index, true, window, cx);
            self.show_stop(cx);
        }
    }

    /// Opens or closes a variable.
    pub(crate) fn turn_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let shown = &self.paused.shown;
        if let Some(Row { key, is_open: Some(is_open), .. }) = shown.rows.get(index).filter(|_| !shown.is_old) {
            self.paused.opened.insert(key.clone(), !is_open);
            if self.paused.older_rows.is_none() {
                self.ask_for_opened(cx); // Otherwise that happens when the new variable has taken the place of this one.
            }
            self.show_stop(cx);
        }
    }

    /// Whether a text that the user is just writing would suffer if another document came to the front. This is so for whatever they
    /// type in, and also if they have stopped to think in the box for a new name or for a file, or before a word that an input method has not finished.
    pub(crate) fn is_typing(&self, window: &Window, cx: &App) -> bool {
        let has_box = self.tree.input.is_some()
            || self.picking.is_some()
            || self.new_project.is_some()
            || matches!(&self.popup, Some(Popup { content: Content::NewName { .. }, .. }));
        let is_composing = !self.terminals.composing.is_empty()
            || self.editor().is_some_and(|editor| !editor.read(cx).composing.is_empty());
        let has_edited = cx.try_global::<LastEdit>().and_then(|last| last.0.as_ref()).is_some_and(|(focus, time)| {
            let is_recent = cx.background_executor().now().duration_since(*time) < TYPING;
            is_recent && window.focused(cx).is_some_and(|focused| *focus == focused)
        });
        has_box || is_composing || has_edited
    }

    /// Goes to the chosen line, unless the user is typing. The keyboard goes along only from a document. In a panel the user can be about
    /// to press Enter, or to go on with the message of a commit.
    fn go_to_paused_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_typing(window, cx) {
            return;
        }
        let keyboard = window.focused(cx).filter(|focus| *focus != self.focus);
        self.open_paused_line(window, cx);
        if let Some(focus) = keyboard {
            window.focus(&focus, cx); // If that was in a document which is hidden now, `on_focus_lost` gives it to the one in front.
        }
    }

    pub(crate) fn open_paused_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, line)) = self.paused_place() {
            self.open_file(path, Some(Goal::Point(Point { line, utf16: 0 })), window, cx);
        }
    }

    /// The file and the line of the chosen function, while the program is paused.
    fn paused_place(&self) -> Option<(String, u32)> {
        let frame = self.paused.frames.get(self.paused.chosen).filter(|_| self.debugger.is_paused())?;
        frame.place.clone()
    }

    /// Must be called whenever another line, or none, is to be marked.
    pub(crate) fn mark_paused_lines(&self, cx: &mut Context<Self>) {
        for editor in &self.editors {
            self.mark_paused_line(editor, cx);
        }
    }

    pub(crate) fn mark_paused_line(&self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let place = self.paused_place();
        editor.update(cx, |editor, cx| {
            let document = &editor.document;
            let is_here = |(path, line): &(String, u32)| {
                document.path() == Some(path) && (*line as usize) < document.line_count()
            };
            editor.paused_at = place.filter(is_here).map(|(_, line)| first_letter(line, document));
            cx.notify();
        });
    }
}

impl Editor {
    /// The line at which the debugged program is paused, counted from zero.
    pub fn paused_line(&self) -> Option<u32> {
        self.paused_at.map(|place| line_of(place, &self.document))
    }
}

/// On Windows, a debugger may write `c:\Project` for the folder that is `C:\project` here.
fn own_name(path: &str, root: &str) -> String {
    let start = path.get(..root.len()).filter(|start| cfg!(windows) && start.eq_ignore_ascii_case(root));
    start.map_or(path.into(), |start| format!("{root}{}", &path[start.len()..]))
}

/// Why a program has stopped, and the error if it is one. The debugger has a word for each usual reason, and tells an error as it is.
fn in_words(reason: &str) -> (&'static str, Option<&str>) {
    match reason {
        "breakpoint" => ("Stopped at a breakpoint", None),
        "step" => ("Stopped after a step", None),
        "" | "pause" => ("Paused", None), // Such as at `debugger;` in JavaScript.
        error => ("Stopped because of an error", Some(error)),
    }
}
