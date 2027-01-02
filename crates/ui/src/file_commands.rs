//! Naming files from the tree, and moving them to the trash. The window keeps editing while the backend does it.

use crate::backend::Asked;
use crate::button::floating;
use crate::debugger::State;
use crate::document::{explain, name_of};
use crate::editor::Editor;
use crate::keys::{self, LeavePanel, OpenSelected, shortcut};
use crate::popup::list_row;
use crate::test_signs::tool_for;
use crate::theme::theme;
use crate::workspace::{LONG_SAVE, Workspace};
use gpui::{
    ClipboardItem, Context, Div, Entity, Focusable, MouseButton, Stateful, Window, anchored, div, prelude::*, px, rgb,
};
use protocol::{Failure, Request, Response, TestScope};
use std::path::{Component, Path};
use std::time::Instant;
use text::Selection;

pub(crate) struct Input {
    pub field: Entity<Editor>,
    pub from: Option<String>,
    parent: String,
    folder: bool,
}

/// A rename or a move to the trash. There is only one at a time.
pub(crate) struct Moving {
    from: String,
    /// The new path and the field it was typed into, or `None` for the trash.
    to: Option<(String, Input)>,
    acts: u64,
    since: Instant,
    request: Option<u64>,
    /// What is moved. For the trash, it is known before the request, and for a rename only after it.
    identity: Option<String>,
}

impl Workspace {
    pub(crate) fn file_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (position, target) = self.tree.menu.clone()?;
        let mut choices = vec![
            ("New file", shortcut(&keys::NewFile, cx)),
            ("New folder", "End with /".into()),
            ("Rename", shortcut(&keys::Rename, cx)),
            ("Move to trash", shortcut(&keys::MoveToTrash, cx)),
            ("Leave out of the history…", shortcut(&keys::LeaveOut, cx)),
            ("Copy path", shortcut(&keys::CopyPath, cx)),
            ("Copy relative path", shortcut(&keys::CopyRelativePath, cx)),
        ];
        let tool = tool_for(&self.path_inside(&target));
        if tool.is_some() {
            choices.push(("Run its tests", String::new()));
        }
        let rows = choices.into_iter().map(|(label, key)| {
            let target = target.clone();
            list_row(label.into(), label, &key, false, false, cx)
                .debug_selector(|| format!("command:{label}"))
                .on_click(cx.listener(move |workspace, _, window, cx| {
                    workspace.tree.menu = None;
                    cx.notify();
                    if workspace.tree.chosen.as_ref() != Some(&target) {
                        return;
                    }
                    match label {
                        "New file" => workspace.new_entry(window, cx),
                        "New folder" => workspace.ask_name(None, true, window, cx),
                        "Rename" => workspace.rename_entry(window, cx),
                        "Run its tests" => {
                            let runner = tool.expect("only then this is offered");
                            workspace.run_tests(runner, TestScope::File(target.clone()).into(), window, cx);
                        }
                        "Move to trash" => workspace.ask_to_trash(window, cx),
                        "Leave out of the history…" => workspace.leave_out_entry(window, cx),
                        _ => workspace.copy_path(label == "Copy relative path", window, cx),
                    }
                }))
        });
        let menu = floating(cx)
            .w(px(320.))
            .shadow_md()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_mouse_down_out(cx.listener(|workspace, _, _, cx| {
                workspace.tree.menu = None;
                cx.notify();
            }))
            .children(rows);
        Some(anchored().position(position).snap_to_window().child(menu))
    }

    pub(crate) fn copy_path(&self, relative: bool, window: &Window, cx: &mut Context<Self>) {
        let file = if self.tree.focus.is_focused(window) {
            self.tree.selected().map(|(path, _)| path.to_owned())
        } else {
            self.front_path(cx)
        };
        let Some(mut path) = file else { return };
        if relative {
            let open = self.position(&path, cx);
            path = self.path_inside(&path);
            if let Some(index) = open {
                let editor = self.editors[index].read(cx);
                path.push_str(&format!(":{}", editor.line_of(editor.lead().head) + 1));
            }
        }
        crate::write_to_clipboard(cx, ClipboardItem::new_string(path));
    }

    pub(crate) fn new_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_name(None, false, window, cx);
    }

    pub(crate) fn rename_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, _)) = self.tree.selected() {
            self.ask_name(Some(path.to_owned()), false, window, cx);
        }
    }

    fn ask_name(&mut self, from: Option<String>, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (path, directory) = match self.tree.selected() {
            Some(row) => row,
            None if self.tree.chosen.is_none() => (self.tree.root.as_str(), true),
            None => return self.tell("Choose a folder or file that is still in the list.".into(), cx),
        };
        let parent =
            if directory && from.is_none() { path } else { Path::new(path).parent().unwrap().to_str().unwrap() };
        let name = from.as_deref().map_or("", |path| name_of(Some(path)));
        let label = if from.is_some() {
            "Rename"
        } else if folder {
            "New folder"
        } else {
            "New file or folder/"
        };
        let field = cx.new(|cx| Editor::field(label, name, cx));
        let head = name.rfind('.').filter(|dot| *dot != 0).unwrap_or(name.len());
        field.update(cx, |field, _| field.select(vec![Selection { anchor: 0, head }]));
        window.focus(&field.focus_handle(cx), cx);
        self.tree.input = Some(Input { field, from, parent: parent.into(), folder });
        cx.notify();
    }

    pub(crate) fn name_field(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let input = self.tree.input.as_ref()?;
        let hint = if input.folder { "New folder" } else { "File or folder/" };
        let label = if let Some(path) = &input.from {
            format!("Rename {}", name_of(Some(path)))
        } else {
            let what = if input.folder { "folder" } else { "file" };
            format!("New {what} in {}", name_of(Some(&input.parent)))
        };
        let empty = input.field.read(cx).document.len() == 0;
        Some(
            div()
                .id("name field")
                .key_context(keys::NEW_NAME)
                .on_action(cx.listener(Self::take_name))
                .on_action(cx.listener(|workspace, _: &LeavePanel, window, cx| {
                    workspace.tree.input = None;
                    workspace.show_tree(window, cx);
                }))
                .flex_none()
                .child(div().debug_selector(|| format!("naming:{label}")).truncate().child(label))
                .child(
                    div()
                        .relative()
                        .h(px(26.))
                        .w_full()
                        .flex_none()
                        .border_1()
                        .rounded_md()
                        .border_color(rgb(theme(cx).accent))
                        .child(input.field.clone())
                        .when(empty, |field| {
                            field.child(
                                div()
                                    .debug_selector(|| format!("hint:{hint}"))
                                    .absolute()
                                    .top_0()
                                    .left_1()
                                    .text_color(rgb(theme(cx).faint_text))
                                    .child(hint),
                            )
                        }),
                ),
        )
    }

    pub(crate) fn retry_name(
        &mut self,
        input: Input,
        acts: u64,
        error: Failure,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tell(explain(error), cx);
        if self.acts == acts
            && self.tree.focus.is_focused(window)
            && (input.from.is_none() || self.tree.selected().is_some())
        {
            window.focus(&input.field.focus_handle(cx), cx);
            self.tree.input = Some(input);
            cx.notify();
        }
    }

    fn take_name(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = &self.tree.input else { return };
        let text = input.field.read(cx).document.text();
        let name = Path::new(&text);
        let root = Path::new(&self.tree.root);
        let mut path = Path::new(&input.parent).to_owned();
        for part in name.components() {
            match part {
                Component::Normal(part) => path.push(part),
                Component::CurDir => (),
                Component::ParentDir if path != root => {
                    path.pop();
                }
                _ => return self.tell("Choose a name inside the open folder.".into(), cx),
            }
        }
        if name.file_name().is_none() {
            return self.tell("Enter a file or folder name.".into(), cx);
        }
        if let Err(error) = protocol::tree_path(root, &path) {
            return self.tell(error.to_string(), cx);
        }
        let path = path.to_str().unwrap().to_owned();
        if input.from.as_ref() != Some(&path) {
            if let Some(reason) = self.why_not_move() {
                return self.tell(reason, cx);
            }
            if self.backend.is_opening_inside(&path) {
                return self.tell(format!("{path} is being opened in another tab"), cx);
            }
            for editor in &self.editors {
                if let Some(open) = editor.read(cx).document.path().filter(|open| Path::new(open).starts_with(&path)) {
                    if open == path {
                        return self.tell(format!("{open} is already open in another tab"), cx);
                    }
                    return self.tell(format!("{path} already exists"), cx);
                }
            }
            let input = self.tree.input.take().unwrap();
            if let Some(from) = input.from.clone() {
                self.start_move(from, Some((path, input)), None, cx);
            } else {
                let folder = input.folder || text.ends_with(std::path::is_separator);
                let asked = Asked::Create { path: path.clone(), folder, acts: self.acts, input };
                self.ask(Request::Create { path, folder }, asked, cx);
            }
        }
        self.tree.input = None;
        self.show_tree(window, cx);
    }
}

/// Where a path leads once `from` has become `to`, if it is in there.
pub(crate) fn destination(path: &str, from: &str, to: &str) -> Option<String> {
    let rest = Path::new(path).strip_prefix(from).ok()?;
    if rest.as_os_str().is_empty() {
        return Some(to.into());
    }
    Some(Path::new(to).join(rest).to_str().unwrap().into())
}

/// Moving to the trash.
impl Workspace {
    pub(crate) fn ask_to_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, _)) = self.tree.selected() else { return };
        let path = path.to_owned();
        if let Some(reason) = self.why_not_move() {
            return self.tell(reason, cx);
        }
        // The question comes after the answer to this. Otherwise it could stand there for one thing, and the answer be about another.
        let identity = self.request(Request::Identity { path: path.clone() }, cx);
        let acts = self.acts;
        cx.spawn_in(window, async move |workspace, cx| {
            let identity = identity.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                // The next key of a user who has gone on could be the one that says yes.
                if workspace.acts == acts {
                    workspace.ask_about_trash(path, identity, window, cx);
                }
            });
        })
        .detach();
    }

    fn ask_about_trash(
        &mut self,
        path: String,
        identity: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = name_of(Some(&path));
        let identity = match identity {
            Ok(Response::Identity(Some(identity))) => identity,
            Ok(_) => return self.tell(format!("{name} is not there any more"), cx),
            Err(failure) => return self.tell(format!("{name} cannot go to the trash: {}", explain(failure)), cx),
        };
        let question = format!("Move {name} to the trash?");
        let detail = path.clone();
        self.ask_user(&question, &detail, &["Move to trash", "Cancel"], window, cx, |workspace, answer, _, cx| {
            if answer == 0 {
                workspace.tree.choose_beside(&path);
                workspace.start_move(path, None, Some(identity), cx);
                cx.notify();
            }
        });
    }

    /// The name of what has been on its way to the trash for long.
    pub(crate) fn slow_trash(&self, cx: &Context<Self>) -> Option<&str> {
        let pending = self.tree.moving.as_ref().filter(|pending| pending.to.is_none())?;
        let is_slow = cx.background_executor().now().duration_since(pending.since) >= LONG_SAVE;
        is_slow.then(|| name_of(Some(&pending.from)))
    }

    /// The backend has answered. If the last one ended before that, `checking` is set, and this one says what is at the path now.
    fn trashed(
        &mut self,
        pending: Moving,
        result: Result<Response, Failure>,
        checking: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Moving { from, acts, .. } = pending;
        let is_inside = |path: &str| Path::new(path).starts_with(&from);
        let name = name_of(Some(&from));
        let still_there = match result {
            Ok(Response::Done | Response::Identity(None)) => None,
            Ok(_) => Some(format!("Moving {from} to the trash did not finish. Look there and in the trash.")),
            Err(failure) if checking => {
                Some(format!("It is not known whether {name} is in the trash. Look there. {}", explain(failure)))
            }
            Err(failure) => Some(format!("{name} was not moved to the trash: {}", explain(failure))),
        };
        // Only then do tabs close.
        let is_gone = still_there.is_none();
        if let Some(notice) = still_there {
            if self.acts == acts {
                self.tree.chosen = Some(from.clone());
            }
            self.tell(notice, cx);
        } else {
            self.search_saw_change(&from, None, cx);
            // Drop the checking task even if its file has already been read and the answer is waiting.
            if self.pending_rust_test_file().is_some_and(is_inside) {
                self.not_started(": the Rust test file was moved to the trash.", cx);
            }
            self.files.recent.retain(|path| !is_inside(path));
            self.way_back.retain(|(path, _)| !is_inside(path));
        }
        self.list_folders(cx);
        self.git_changed(cx);
        for editor in self.editors.clone() {
            let document = &editor.read(cx).document;
            if document.path().is_some_and(is_inside) {
                if is_gone && !document.is_unsaved() {
                    self.close(&editor, window, cx);
                } else {
                    self.go_on_after_move(&editor, cx);
                }
            }
        }
        // The backend reads beside the move, so the text of a slow disk could still come and open a tab.
        let opening = if is_gone { self.backend.take_opening_inside(&from) } else { Vec::new() };
        for (id, asked) in opening {
            self.answered(id, asked, Err(Failure::Failed("it is not there any more".into())), window, cx);
        }
        self.go_on_starting(window, cx);
    }
}

/// What a rename and a move to the trash share.
impl Workspace {
    fn why_not_move(&self) -> Option<String> {
        if self.backend.outbox.is_none() {
            return Some("Restart the backend first.".into());
        }
        (self.tree.moving.is_some() || self.renaming.is_some()).then(|| self.wait_for_move())
    }

    /// What to tell the user who wants something that has to wait.
    pub(crate) fn wait_for_move(&self) -> String {
        match &self.tree.moving {
            Some(Moving { from, to: None, .. }) => {
                format!("Wait until {} is in the trash.", name_of(Some(from)))
            }
            _ => "Wait for the last rename to finish.".into(),
        }
    }

    fn start_move(
        &mut self,
        from: String,
        to: Option<(String, Input)>,
        identity: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let since = cx.background_executor().now();
        // Repeat the timestamp or Rust test check after the move, with the new paths.
        if matches!(self.debugger.state, State::Checking(_)) {
            self.debugger.state = State::Saving;
        }
        self.tree.moving = Some(Moving { from, to, acts: self.acts, since, request: None, identity });
        self.try_move(cx);
        cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(LONG_SAVE).await;
            let _ = workspace.update(cx, |_, cx| cx.notify()); // The status bar says if it is still under way.
        })
        .detach();
    }

    /// Sends the save that had to wait, and reads the file again.
    fn go_on_after_move(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        if let Some(save) = editor.read(cx).document.saving.as_ref() {
            self.send_save(editor, save.request(), cx);
        }
        self.look(editor, cx);
    }

    pub(crate) fn is_moving(&self, path: &str) -> bool {
        self.tree
            .moving
            .as_ref()
            .is_some_and(|pending| pending.request.is_some() && Path::new(path).starts_with(&pending.from))
    }

    pub(crate) fn reserved(&self, path: &str) -> bool {
        self.tree
            .moving
            .as_ref()
            .is_some_and(|pending| pending.to.as_ref().is_some_and(|(to, _)| Path::new(path).starts_with(to)))
    }

    /// Finish earlier saves and let newly created files ask for their tabs before taking the list.
    pub(crate) fn try_move(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.tree.moving.as_ref().filter(|pending| pending.request.is_none()) else { return };
        if self.backend.is_writing_inside(&pending.from) {
            return;
        }
        let from = pending.from.clone();
        let request = if let Some((to, _)) = &pending.to {
            let tabs = self.editors.iter().filter_map(|editor| editor.read(cx).document.path());
            let open = tabs
                .chain(self.backend.opening_paths())
                .filter(|path| Path::new(path).parent().is_some_and(|parent| parent.starts_with(&from)))
                .map(str::to_owned)
                .collect();
            Request::Move { from, to: to.clone(), open }
        } else {
            Request::Trash { path: from, identity: pending.identity.clone().unwrap() }
        };
        let id = self.ask(request, Asked::Move, cx);
        self.tree.moving.as_mut().unwrap().request = id;
    }

    pub(crate) fn moving(&mut self, id: u64, identity: String) {
        if let Some(pending) = self.tree.moving.as_mut().filter(|pending| pending.request == Some(id)) {
            pending.identity = Some(identity);
        }
    }

    /// The backend ended. Repeating the request could move someone else's file.
    pub(crate) fn check_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.tree.moving.as_ref() else { return };
        if pending.request.is_none() {
            return self.try_move(cx);
        }
        let request = match &pending.to {
            None => Request::Identity { path: pending.from.clone() },
            Some((to, _)) if pending.identity.is_some() => {
                Request::CheckMove { from: pending.from.clone(), to: to.clone() }
            }
            Some(_) => return self.moved(Err(Failure::Stale), true, window, cx),
        };
        self.ask(request, Asked::CheckMove, cx);
    }

    /// A move succeeded, was refused, or lost its answer and has to be judged by the file identity.
    pub(crate) fn moved(
        &mut self,
        result: Result<Response, Failure>,
        checking: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut pending) = self.tree.moving.take() else { return };
        let Some((to, input)) = pending.to.take() else { return self.trashed(pending, result, checking, window, cx) };
        let destination = |path: &str| destination(path, &pending.from, &to);
        let worked = if checking {
            result == Ok(Response::Identity(pending.identity.clone()))
        } else {
            result == Ok(Response::Done)
        };
        if worked {
            if self.debugger.has_debugger() {
                self.debugger.started.moves.push((pending.from.clone(), to.clone()));
            }
            let inside = self.path_inside(&to);
            if let Some(tests) = &mut self.debugger.tests {
                tests.remember_name(&inside);
                tests.follow_move(&pending.from, &to);
            }
            if let Some(moves) = &mut self.test_panel.moves {
                moves.push((pending.from.clone(), to.clone()));
            }
            self.files.recent.retain(|path| !Path::new(path).starts_with(&to));
            self.way_back.retain(|(path, _)| !Path::new(path).starts_with(&to));
            let way_back = self.way_back.iter_mut().map(|(path, _)| path);
            let debugger = &mut self.debugger;
            let programs = [&mut debugger.chosen, &mut debugger.last, &mut debugger.built].into_iter().flatten();
            let programs = programs.chain(&mut debugger.choices);
            for path in self
                .files
                .recent
                .iter_mut()
                .chain(way_back)
                .chain(self.place.paths())
                .chain(programs)
                .chain(self.paused.source_paths())
            {
                if let Some(new) = destination(path) {
                    *path = new;
                }
            }
            self.arguments_follow(&to, destination, cx);
            self.closed_breakpoints.retain(|path, _| !Path::new(path).starts_with(&to));
            for (path, points) in std::mem::take(&mut self.closed_breakpoints) {
                self.closed_breakpoints.insert(destination(&path).unwrap_or(path), points);
            }
            for path in self.tree.open.keys().cloned().collect::<Vec<_>>() {
                if let Some(new) = destination(&path) {
                    self.tree.open.remove(&path);
                    self.tree.open.insert(new, None);
                }
            }
            if self.tree.chosen.as_ref() == Some(&pending.from) {
                self.show_entry(&to, cx);
            } else {
                self.list_folders(cx);
                self.git_changed(cx);
            }
            if self.picking.is_some() {
                self.list_files(cx);
            }
        } else if checking {
            self.tell(format!("The rename of {} did not finish. Look at {to}.", pending.from), cx);
        }
        for editor in self.editors.clone() {
            let Some(path) = editor.read(cx).document.path().and_then(destination) else { continue };
            if worked {
                self.leave_file(&editor, window, cx);
                editor.update(cx, |editor, cx| {
                    editor.forget_problems();
                    editor.set_path(path, cx);
                });
            }
            if checking && !worked && editor.read(cx).document.saving.is_some() {
                self.save_was_answered(&editor, Err(Failure::Stale), window, cx);
            }
            self.go_on_after_move(&editor, cx);
        }
        if !checking && let Err(error) = result {
            self.retry_name(input, pending.acts, error, window, cx);
        }
        self.sync_now(cx);
        self.go_on_starting(window, cx); // Even a closed script may have been waiting for its name.
    }

    pub(crate) fn show_entry(&mut self, path: &str, cx: &mut Context<Self>) {
        self.reveal(path, cx);
        self.list_folders(cx);
        self.git_changed(cx);
    }
}
