//! Going to a file by typing a part of its path, and to a line by its number.
//!
//! The backend lists all files once when the folder is opened, and again each time the box opens. Until the new list is there, the old
//! one is shown, so nobody waits for the disk. Which files fit is found on another thread, see `fit`.
//!
//! An empty box lists the files that were in front lately. So its key and Enter switch between two files.

use crate::backend::Asked;
use crate::document::explain;
use crate::find::with_commas;
use crate::fit::best;
use crate::keys::{GoToFile, GoToLine, ShiftTwice};
use crate::picker::{Picked, Picker, Row};
use crate::search::not_read;
use crate::workspace::{Goal, Workspace};
use gpui::{Context, Entity, FocusHandle, Task, Window, prelude::*};
use protocol::{Failure, Request, Response};
use std::path::{MAIN_SEPARATOR, MAIN_SEPARATOR_STR, Path};
use std::sync::Arc;
use std::{iter, mem};
use text::{place, split_place};

/// How many files count as open lately.
const MOST_RECENT: usize = 50;

/// How long the part of a pasted line before the place can be, in bytes, so that a path is looked for at its end. Each word there takes time.
const LONGEST_LINE: usize = 1000;

/// All files of the open folder, by their paths in it with `/` on every system.
#[derive(Default)]
pub(crate) struct Files {
    /// What the last complete list has, or `None` before the first one. A search on another thread holds the parts too.
    listed: Option<Vec<Arc<Vec<String>>>>,
    /// Whether the folder has more than that.
    more: bool,
    /// How many folders were not read.
    left_out: u32,
    /// The number of the request for the next list, and what has come of it.
    coming: Option<(u64, Vec<Arc<Vec<String>>>)>,
    /// Whether the box was opened before the first list was complete. A file that was made meanwhile can be missing there.
    asks_again: bool,
    /// Why the last request failed.
    problem: Option<String>,
    /// The whole paths of the files that were in front, the last one first. At the start, it is the tabs that were open the last time.
    pub recent: Vec<String>,
}

/// What a box is for.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Purpose {
    File,
    Line,
    /// The tools of this language, see `environments.rs`.
    Tools(&'static str),
    /// The branches, see `branches.rs`.
    Branch,
    /// The name of a new one.
    NewBranch,
    /// The folders that were opened lately, see `folders.rs`.
    Folders,
    /// The same in a window without a folder, where the list does not go away. See `home.rs`.
    Home,
    /// Tests that share a line, see `test_signs.rs`.
    Tests,
    /// All commands, see `command_list.rs`.
    Commands,
    /// What a program gets when it starts, see `arguments.rs`.
    Arguments,
}

/// The open box.
pub(crate) struct Picking {
    pub view: Entity<Picker>,
    pub purpose: Purpose,
    /// What had the keyboard before.
    pub before: FocusHandle,
    /// The files, the folders or the commands in the list.
    pub found: Vec<String>,
    pub tests: Vec<crate::test_run::TestSelection>,
    /// Finds what fits the text of the field. `None` if that is on the screen.
    pub search: Option<Task<()>>,
}

/// Knowing the files.
impl Workspace {
    /// Asks for a new list. While the first one is on its way, this waits for it. Otherwise that one would begin again each time.
    pub(crate) fn list_files(&mut self, cx: &mut Context<Self>) {
        if self.files.listed.is_some() || self.files.coming.is_none() {
            self.files.problem = None;
            let id = self.ask(Request::ListFiles { path: self.tree.root.clone() }, Asked::Files, cx);
            self.files.coming = id.map(|id| (id, Vec::new()));
        } else {
            self.files.asks_again = true;
        }
    }

    /// What an older request still brings is dropped.
    pub(crate) fn files_came(&mut self, id: u64, mut paths: Vec<String>) {
        if let Some((_, parts)) = self.files.coming.as_mut().filter(|(newest, _)| *newest == id) {
            paths.retain(|path| !protocol::is_temporary_save(Path::new(path)));
            parts.push(Arc::new(paths));
        }
    }

    pub(crate) fn files_are_complete(
        &mut self,
        id: u64,
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, parts)) = self.files.coming.take_if(|(newest, _)| *newest == id) else { return };
        match result {
            Ok(Response::Paths { more, left_out }) => {
                (self.files.listed, self.files.more, self.files.left_out) = (Some(parts), more, left_out);
            }
            Err(failure) => self.files.problem = Some(format!("The files cannot be listed: {}", explain(failure))),
            Ok(_) => {}
        }
        if mem::take(&mut self.files.asks_again) {
            self.list_files(cx);
        }
        self.search_files(window, cx);
    }

    /// The backend has ended, and the next one is asked again.
    pub(crate) fn no_files_come(&mut self) {
        self.files.coming = None;
        self.files.problem = Some("The files cannot be listed, because the backend ended.".into());
    }

    /// Notes which file is in front. This is called before each drawing.
    pub(crate) fn note_front(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.front_path(cx).filter(|path| self.files.recent.first() != Some(path)) {
            self.files.recent.retain(|recent| *recent != path);
            self.files.recent.insert(0, path);
            self.files.recent.truncate(MOST_RECENT);
        }
    }

    /// Takes a file out that could not be opened. Otherwise it would be the first one each time.
    pub(crate) fn forget_recent(&mut self, path: &str) {
        self.files.recent.retain(|recent| recent != path);
    }
}

/// The box.
impl Workspace {
    pub(crate) fn go_to_file(&mut self, _: &GoToFile, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.is_some() {
            self.open_picker(Purpose::File, "Go to a file", "A part of the path".into(), window, cx);
            self.list_files(cx);
            self.search_files(window, cx);
        }
    }

    /// Two clicks or turns of the wheel with Shift are none of this. In an open box, it would empty the field.
    pub(crate) fn shift_twice(&mut self, _: &ShiftTwice, window: &mut Window, cx: &mut Context<Self>) {
        if self.presses >= 2 && self.picking.is_none() {
            self.go_to_file(&GoToFile, window, cx);
        }
    }

    pub(crate) fn go_to_line(&mut self, _: &GoToLine, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor() {
            let hint = format!("1 to {}", with_commas(editor.read(cx).document.line_count()));
            self.open_picker(Purpose::Line, "Go to a line", hint, window, cx);
        }
    }

    pub(crate) fn open_picker(
        &mut self,
        purpose: Purpose,
        name: &'static str,
        hint: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.picking.take().map(|open| open.before).or_else(|| window.focused(cx));
        let before = before.unwrap_or(self.focus.clone());
        let view = cx.new(|cx| Picker::new(name, hint, purpose != Purpose::Home, cx));
        cx.subscribe_in(&view, window, move |workspace, _, picked, window, cx| match picked {
            Picked::Typed => {
                workspace.user_acted(cx); // Input methods write without a key.
                workspace.search_files(window, cx);
                workspace.show_offers(window, cx);
                workspace.show_branches(None, window, cx);
                workspace.show_folders(cx);
                workspace.show_tests(cx);
                workspace.show_commands(window, cx);
                workspace.show_arguments(None, cx);
            }
            Picked::Taken | Picked::Aside => match purpose {
                Purpose::Branch => workspace.take_branch(window, cx),
                Purpose::NewBranch => workspace.make_branch(window, cx),
                Purpose::Tools(language) => workspace.take_offer(language, window, cx),
                Purpose::Folders | Purpose::Home => {
                    if purpose == Purpose::Home {
                        workspace.close_picker(window, cx); // A click can hit the list on Home while that of the commands is open.
                    }
                    workspace.take_folder(matches!(picked, Picked::Aside), window, cx);
                }
                Purpose::Tests => workspace.take_test(window, cx),
                Purpose::Commands => workspace.take_command(window, cx),
                Purpose::Arguments => workspace.take_arguments(window, cx),
                Purpose::File | Purpose::Line => workspace.take_picked(window, cx),
            },
            Picked::Left if purpose == Purpose::Home => {}
            Picked::Left => workspace.close_picker(window, cx),
        })
        .detach();
        window.focus(&view.read(cx).field.read(cx).focus.clone(), cx);
        let found = Vec::new();
        let open = Some(Picking { view, purpose, before, found, tests: Vec::new(), search: None });
        *(if purpose == Purpose::Home { &mut self.home } else { &mut self.picking }) = open;
        cx.notify();
    }

    /// Closes the box if the keyboard has gone elsewhere, such as after a click. This is called before each drawing.
    pub(crate) fn close_old_picker(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.picking.take_if(|open| !open.view.read(cx).field.read(cx).focus.is_focused(window));
    }

    pub(crate) fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.picking.take() {
            if open.before.is_rendered(window) {
                window.focus(&open.before, cx);
            } else {
                self.focus_document(window, cx); // Such as after a save that has closed its tab.
            }
        }
        cx.notify();
    }

    /// Shows what fits the text of the field, if the box for files is open.
    pub(crate) fn search_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.picking.as_ref().filter(|open| open.purpose == Purpose::File) else { return };
        let text = open.view.read(cx).text(cx);
        let typed = self.typed_paths(&text);
        let front = self.front_path(cx);
        let recent = self.files.recent.iter().filter(|path| Some(*path) != front.as_ref());
        let recent: Vec<_> = recent.map(|path| self.path_inside(path).replace(MAIN_SEPARATOR, "/")).collect();
        if typed[0].is_empty() {
            let offered = if line_alone(&text).is_some() { Vec::new() } else { recent };
            return self.show_found(offered, true, window, cx);
        }
        let listed = self.files.listed.clone().unwrap_or_default();
        let found = cx.background_spawn(async move { best(&typed, &recent, &listed) });
        let search = cx.spawn_in(window, async move |workspace, cx| {
            let found = found.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| workspace.show_found(found, false, window, cx));
        });
        if let Some(open) = &mut self.picking {
            open.search = Some(search);
        }
    }

    /// The path to look for. Compilers write a place as `./src/main.rs:12:5` or with the whole path, and there can be words before it,
    /// such as `panicked at src/main.rs:12:5` or `at run (src/main.rs:12:5)`. So all ends of the text follow that can be the path.
    fn typed_paths(&self, text: &str) -> Vec<String> {
        let (path, place) = split_place(text);
        let path = path.trim().trim_end_matches(':');
        let starts = path.match_indices(|sign: char| sign.is_whitespace() || "([\"'`".contains(sign));
        let starts = starts.filter(|_| place.is_some() && path.len() <= LONGEST_LINE);
        let ends = starts.map(|(start, sign)| path[start + sign.len()..].trim_start());
        iter::once(path).chain(ends).map(|end| self.path_inside(end).trim_start_matches("./").into()).collect()
    }

    fn show_found(&mut self, found: Vec<String>, are_recent: bool, window: &mut Window, cx: &mut Context<Self>) {
        let news = self.news_of_files(are_recent || !found.is_empty());
        let more_come = !are_recent && self.first_list_comes();
        let Some(open) = &mut self.picking else { return };
        open.search = None;
        let row = |path: &String| {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            Row { key: path.clone(), label: name.into(), detail: folder.into(), ..Row::default() }
        };
        let rows = found.iter().map(row).collect();
        open.found = found;
        if open.view.update(cx, |view, cx| view.show(rows, news, more_come, cx)) {
            self.take_picked(window, cx);
        }
    }

    fn first_list_comes(&self) -> bool {
        self.files.listed.is_none() && self.files.coming.is_some()
    }

    /// What the user has to know about the list.
    fn news_of_files(&self, has_found: bool) -> Option<String> {
        let files = &self.files;
        if let Some(problem) = &files.problem {
            return Some(problem.clone());
        }
        let Some(listed) = &files.listed else {
            return Some("Still reading the folder…".into());
        };
        let count = || listed.iter().map(|part| part.len()).sum::<usize>();
        let limit = || format!("Only the first {} files of this folder are listed.", with_commas(count()));
        let nothing = || (!has_found).then(|| "No file fits. Those that Git ignores are not listed.".to_string());
        let unread = (files.left_out > 0).then(|| format!("{}.", not_read(files.left_out)));
        let first = files.more.then(limit).or_else(nothing);
        let news = first.into_iter().chain(unread).collect::<Vec<_>>().join(" ");
        (!news.is_empty()).then_some(news)
    }

    /// Goes to the chosen file or the typed line.
    fn take_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first_comes = self.first_list_comes();
        let Some(open) = &self.picking else { return };
        let text = open.view.read(cx).text(cx);
        let is_for_file = open.purpose == Purpose::File;
        let goal = if is_for_file { line_alone(&text) } else { place(&text).map(shown) };
        if let Some((goal, editor)) = goal.zip(self.editor().cloned()) {
            self.way_back.extend(self.here(cx));
            self.close_picker(window, cx);
            self.focus_document(window, cx); // The box can have been opened from a panel.
            editor.update(cx, |editor, cx| editor.go_to_place(goal, cx));
        } else if is_for_file {
            let one_comes = first_comes || open.search.is_some();
            let taken = open.view.update(cx, |view, _| view.take(one_comes));
            let Some(path) = taken.map(|index| &open.found[index]) else { return };
            // A file in another folder has its whole path, which takes the place of the open one.
            let path = Path::new(&self.tree.root).join(path.replace('/', MAIN_SEPARATOR_STR));
            self.close_picker(window, cx);
            self.leave_for(path.display().to_string(), split_place(&text).1.map(shown), window, cx);
        }
    }
}

/// Reads a place without a file, such as `:12`. It is one in the document in front.
fn line_alone(text: &str) -> Option<Goal> {
    let (path, place) = split_place(text);
    place.filter(|_| path.trim().is_empty()).map(shown)
}

fn shown((line, column): (usize, usize)) -> Goal {
    Goal::Shown { line, column }
}
