//! The panel "Changes", in the place of the files: what is chosen for the next commit, and what else has changed.
//!
//! It shows what Git said last, see `git`. Staging a file only asks Git to do it, and the list follows when Git says that it is so. If
//! the list changes while the user is in it, the same file stays chosen. If that has left its group, the next one there is chosen.
//!
//! Staging a file from here means the file as it is now, because the list shows only its name. The view of differences shows the
//! content, so its buttons stage what was seen there, see `staging`.

use crate::button::{DoubleClick, button, choosable, sign_button, tooltip};
use crate::document::{explain, name_of};
use crate::font::with_keycaps;
use crate::git::{Status, UNTRUSTED, kind_on};
use crate::icon::{MINUS, PLUS, UNDO, icon};
use crate::keys::{
    self, ChangesPanel, HidePanel, LeavePanel, OpenSelected, SelectAbove, SelectBelow, StageSelected, UndoChanges,
};
use crate::panel::name_before_folder;
use crate::staging::moved;
use crate::theme::{Theme, theme};
use crate::workspace::Workspace;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, FocusHandle, FontWeight, MouseButton, Role, ScrollStrategy,
    Stateful, UniformListScrollHandle, Window, div, prelude::*, px, rgb, transparent_black, uniform_list,
};
use protocol::{ChangeKind, Failure, GitRequest, Request, Response, Side, Stamp};
use std::{cell::Cell, ops::Range};

pub(crate) struct Changes {
    pub is_shown: bool,
    pub focus: FocusHandle,
    /// The lines from top to bottom. They follow from what Git said.
    rows: Vec<Row>,
    /// The line that the keyboard works on, as an index into `rows`.
    pub(crate) chosen: Option<usize>,
    scroll: UniformListScrollHandle,
    version: Version,
    /// The one that was drawn when a key or a mouse button went down last.
    pressed: Version,
    double_click: DoubleClick,
    /// Whether the chosen line is at another place since it was brought into view.
    has_moved: Cell<bool>,
}

/// Names a list that Git has given.
#[derive(Clone, Copy, Default)]
pub(crate) struct Version {
    /// How many lists there were before it.
    number: usize,
    /// What a commit would take.
    stamp: Option<Stamp>,
}

struct Row {
    side: Side,
    content: Content,
}

enum Content {
    /// The title of a group, with the number of its files.
    Title(usize),
    File {
        path: String,
        kind: ChangeKind,
    },
}

impl Row {
    fn path(&self) -> Option<&str> {
        match &self.content {
            Content::Title(_) => None,
            Content::File { path, .. } => Some(path),
        }
    }
}

impl Changes {
    /// Whether the chosen line is that of a file, and not of a whole group.
    pub(crate) fn has_chosen_file(&self) -> bool {
        self.chosen.and_then(|index| self.rows.get(index)).is_some_and(|row| row.path().is_some())
    }

    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            is_shown: false,
            focus: cx.focus_handle().tab_stop(true),
            rows: Vec::new(),
            chosen: None,
            scroll: UniformListScrollHandle::new(),
            version: Version::default(),
            pressed: Version::default(),
            double_click: DoubleClick::default(),
            has_moved: Cell::new(false),
        }
    }

    /// Takes in what Git said.
    pub fn arrange(&mut self, status: &Result<Status, Failure>) {
        let files = status.as_ref().map(|status| status.files.as_slice()).unwrap_or_default();
        let mut rows = Vec::new();
        for side in [Side::Staged, Side::Unstaged] {
            let changes = files.iter().filter_map(|file| {
                let kind = kind_on(file, side)?;
                Some(Row { side, content: Content::File { path: file.path.clone(), kind } })
            });
            let mut changes: Vec<_> = changes.collect();
            changes.sort_by(|one, other| one.path().cmp(&other.path()));
            rows.push(Row { side, content: Content::Title(changes.len()) });
            rows.extend(changes);
        }
        if files.is_empty() {
            rows.clear();
        }
        let old = std::mem::replace(&mut self.rows, rows);
        let chosen = self.chosen.and_then(|chosen| self.find_again(&old, chosen));
        self.has_moved.set(chosen != self.chosen);
        self.chosen = chosen;
        let stamp = status.as_ref().ok().map(|status| status.stamp);
        self.version = Version { number: self.version.number + 1, stamp };
    }

    /// Names the list as it is now.
    pub fn version(&self) -> Version {
        self.version
    }

    /// Must be called when a key or a mouse button goes down, with the version that was drawn.
    pub fn press(&mut self, drawn: Version) {
        self.pressed = drawn;
    }

    /// Whether the list is still what the user saw when they pressed something. Otherwise a button for a whole group would take what they
    /// never saw.
    pub fn is_as_pressed(&self) -> bool {
        self.pressed.number == self.version.number
    }

    /// The same for a commit. It takes only what is staged, and an agent that writes files all the time must not make it impossible.
    pub fn commits_as_pressed(&self) -> bool {
        self.pressed.stamp == self.version.stamp
    }

    /// Where a line of the old list is now. If it has gone, that is the line that took its place in the group, or else the last one.
    fn find_again(&self, old: &[Row], chosen: usize) -> Option<usize> {
        let Row { side, .. } = old[chosen];
        let is_same = |row: &Row| row.side == side && row.path() == old[chosen].path();
        let group = |rows: &[Row]| {
            let start = rows.iter().position(|row| row.side == side)?;
            Some(start..start + rows[start..].iter().take_while(|row| row.side == side).count())
        };
        let (before, now) = (group(old)?, group(&self.rows)?);
        let next = (now.start + chosen - before.start).min(now.end - 1);
        Some(self.rows.iter().position(is_same).unwrap_or(next))
    }

    /// How many files are on a side.
    pub fn count(&self, side: Side) -> usize {
        self.rows.iter().filter(|row| row.side == side && row.path().is_some()).count()
    }

    fn choose(&mut self, index: usize) {
        if index < self.rows.len() {
            self.chosen = Some(index);
            self.scroll_to(index);
        }
    }

    fn scroll_to(&self, index: usize) {
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
    }

    /// The files of a group. One in conflict is only staged by itself, because that tells Git that it is solved.
    fn group(&self, side: Side) -> Vec<String> {
        let is_meant =
            |row: &&Row| row.side == side && !matches!(row.content, Content::File { kind: ChangeKind::Conflicted, .. });
        self.rows.iter().filter(is_meant).filter_map(Row::path).map(String::from).collect()
    }
}

/// Showing and hiding it.
impl Workspace {
    /// Shows the panel and gives it the keyboard, or hides it if it has that already.
    pub(crate) fn changes_panel(&mut self, _: &ChangesPanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.focus.is_focused(window) {
            self.hide_changes(&HidePanel, window, cx);
        } else if self.store.is_some() {
            (self.tree.is_shown, self.history.is_shown) = (false, false);
            self.changes.is_shown = true;
            window.focus(&self.changes.focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn hide_changes(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.is_shown = false;
        self.focus_document(window, cx);
        cx.notify();
    }

    fn leave_changes(&mut self, _: &LeavePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_document(window, cx);
    }
}

/// The keyboard, and staging.
impl Workspace {
    fn change_above(&mut self, _: &SelectAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.changes.choose(self.changes.chosen.map_or(0, |index| index.saturating_sub(1)));
        cx.notify();
    }

    fn change_below(&mut self, _: &SelectBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.changes.choose(self.changes.chosen.map_or(0, |index| index + 1));
        cx.notify();
    }

    fn stage_selected(&mut self, _: &StageSelected, window: &mut Window, cx: &mut Context<Self>) {
        if !self.changes.focus.is_focused(window) {
            return cx.propagate(); // The key is for a button in the panel.
        }
        if let Some(index) = self.changes.chosen {
            let row = &self.changes.rows[index];
            self.move_files(row.side, row.path().map(String::from), window, cx);
        }
    }

    fn open_change(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        if !self.changes.focus.is_focused(window) {
            return cx.propagate();
        }
        let Some(row) = self.changes.chosen.and_then(|index| self.changes.rows.get(index)) else { return };
        if let (side, Some(path)) = (row.side, row.path().map(String::from)) {
            self.open_difference(path, side, window, cx);
        }
    }

    fn undo_selected(&mut self, _: &UndoChanges, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.changes.chosen.and_then(|index| self.changes.rows.get(index)) else { return };
        match (row.side, row.path().map(String::from)) {
            (Side::Unstaged, Some(path)) => self.ask_to_undo(path, window, cx),
            (Side::Staged, Some(path)) => {
                let name = name_of(Some(&path));
                self.tell(format!("Nothing of {name} was undone: these changes are staged. Unstage them first."), cx);
            }
            _ => {}
        }
    }

    /// Moves a file to the other side, or all files of the group, as they are now. Doing it twice is harmless.
    pub(crate) fn move_files(&mut self, side: Side, path: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        match path {
            Some(path) if side == Side::Unstaged && self.git.kind_of(&path, side) == Some(ChangeKind::Conflicted) => {
                self.stage_conflict(path, window, cx);
            }
            Some(path) => self.move_now(side, vec![path], false, cx),
            None => self.move_now(side, self.changes.group(side), false, cx),
        }
    }

    /// Staging a file in conflict tells Git that it is solved. If it still has Git's marks in it, the user has most likely forgotten it.
    /// If it cannot be read, such as a picture, only the user can know.
    fn stage_conflict(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.request(Request::ReadFile { path: path.clone() }, cx);
        cx.spawn_in(window, async move |workspace, cx| {
            let file = file.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                let is_marked = |text: &str| text.lines().any(|line| line.starts_with("<<<<<<< "));
                let found = match file {
                    Ok(Response::File { text, .. }) if is_marked(&text) => {
                        "It still has lines that start with <<<<<<<."
                    }
                    Err(_) | Ok(Response::Start { .. }) => {
                        "superedit cannot read all of it, so nobody has looked for lines that start with <<<<<<<."
                    }
                    Ok(_) => return workspace.move_now(Side::Unstaged, vec![path], true, cx),
                };
                let question = format!("Is the conflict in {} solved?", name_of(Some(&path)));
                let detail = format!("{found} Staging it tells Git that you are done.");
                let answers = &["Do not stage", "Stage"];
                workspace.ask_user(&question, &detail, answers, window, cx, |workspace, answer, _, cx| {
                    if answer == 1 {
                        workspace.move_now(Side::Unstaged, vec![path], true, cx);
                    }
                });
            });
        })
        .detach();
    }

    /// `solved` says that the user knows of a conflict in these files.
    fn move_now(&mut self, side: Side, paths: Vec<String>, solved: bool, cx: &mut Context<Self>) {
        self.git.move_begins();
        let request = GitRequest::ApplyFiles { paths, side, solved };
        let answer = self.request(Request::Git(request), cx);
        cx.spawn(async move |workspace, cx| {
            let news = match answer.await {
                Ok(Response::LeftOut(left)) => not_moved(&left, side),
                Err(failure) => Some(format!("Nothing was {}: {}", moved(side), explain(failure))),
                Ok(_) => return,
            };
            let _ = workspace.update(cx, |workspace, cx| {
                if let Some(news) = news {
                    workspace.tell(news, cx);
                }
                workspace.git_changed(cx);
            });
        })
        .detach();
        cx.notify();
    }
}

/// Says which files are still where they were, and why.
fn not_moved(left: &[(String, String)], side: Side) -> Option<String> {
    let [(path, reason), others @ ..] = left else { return None };
    let text = format!("{} was not {}: {reason}", name_of(Some(path)), moved(side));
    let names: Vec<_> = others.iter().take(3).map(|(path, _)| name_of(Some(path))).collect();
    let were = if others.len() == 1 { "was" } else { "were" };
    Some(match others.len() - names.len() {
        _ if names.is_empty() => text,
        0 => format!("{text}. Nor {were} {}.", names.join(", ")),
        more => format!("{text}. Nor {were} {} and {more} more.", names.join(", ")),
    })
}

/// Drawing it.
impl Workspace {
    pub(crate) fn render_changes(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        // Space works on the chosen line, so the user must see it. If they are elsewhere, the list stays where it is.
        if self.changes.has_moved.take() && self.changes.focus.is_focused(window) {
            self.changes.chosen.iter().for_each(|chosen| self.changes.scroll_to(*chosen));
        }
        let content = match &self.git.status {
            _ if self.trusted != Some(true) => {
                let trust = button("trust Git", "Trust…", cx)
                    .on_click(cx.listener(|workspace, _, window, cx| workspace.ask_for_trust(window, cx)));
                sentence(UNTRUSTED, cx).child(div().pt_2().flex().child(trust)).into_any_element()
            }
            None => sentence("Asking Git…", cx).into_any_element(),
            Some(Err(failure)) => sentence(&explain(failure.clone()), cx).into_any_element(),
            Some(Ok(_)) if self.changes.rows.is_empty() => {
                sentence("Nothing has changed since the last commit.", cx).into_any_element()
            }
            Some(Ok(_)) => self.render_changed_files(cx),
        };
        div()
            .id("changes list")
            .debug_selector(|| "changes".into())
            .role(Role::ListBox)
            .aria_label("Changes")
            .key_context(keys::CHANGES)
            .track_focus(&self.changes.focus)
            .on_action(cx.listener(Self::hide_changes))
            .on_action(cx.listener(Self::leave_changes))
            .on_action(cx.listener(Self::change_above))
            .on_action(cx.listener(Self::change_below))
            .on_action(cx.listener(Self::stage_selected))
            .on_action(cx.listener(Self::open_change))
            .on_action(cx.listener(Self::undo_selected))
            .flex_1()
            .min_h_0()
            .px_2()
            .py_1()
            .child(content)
    }

    fn render_changed_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = cx.processor(|workspace, range: Range<usize>, window, cx| {
            range.map(|index| workspace.render_change(index, window, cx)).collect()
        });
        let list = uniform_list("changed files", self.changes.rows.len(), rows).size_full();
        list.track_scroll(&self.changes.scroll).into_any_element()
    }

    fn render_change(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = theme(cx);
        let Row { side, content } = &self.changes.rows[index];
        let is_chosen = self.changes.chosen == Some(index);
        let has_keyboard = is_chosen && self.changes.focus.is_focused(window);
        let group = if *side == Side::Staged { "Staged" } else { "Changes" };
        let faint = |text| div().text_color(rgb(theme.faint_text)).child(with_keycaps(text));
        let (name, label, parts) = match content {
            Content::Title(count) => {
                let title = div().flex_none().font_weight(FontWeight::SEMIBOLD).child(group);
                let parts = vec![title, faint(count.to_string()).flex_1()];
                (format!("group:{group}:{count}"), format!("{group}, {count}"), parts)
            }
            Content::File { path, kind } => {
                let inside = self.path_inside(path);
                let (letter, word, colour) = letter(*kind, theme);
                let names = (format!("change:{group}:{inside}:{letter}"), format!("{inside}, {word}, {group}"));
                let place =
                    name_before_folder(&inside, cx).id("place").tooltip(move |_, cx| tooltip(inside.clone(), cx));
                let place =
                    div().flex().items_center().gap_2().flex_1().min_w_0().child(div().flex_1().min_w_0().child(place));
                let parts = vec![
                    place.when(is_chosen, |place| place.children(self.render_undo_button(index, cx))),
                    div().w(px(12.0)).flex_none().text_color(rgb(colour)).child(letter),
                ];
                (names.0, names.1, parts)
            }
        };
        let is_empty = matches!(content, Content::Title(0));
        let pressed = name.clone();
        // GPUI takes a press and a release for a click if both hit the same id. The name says which file it is, and the place does not.
        choosable(div().id(ElementId::Name(name.clone().into())), is_chosen, cx)
            .debug_selector(|| if has_keyboard { format!("keyboard:{name}") } else { name.clone() })
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(is_chosen)
            .w_full()
            .h(px(26.0))
            .flex()
            .items_center()
            .gap_2()
            .pl(px(if matches!(content, Content::Title(_)) { 5.0 } else { 14.0 }))
            .pr(px(2.0))
            .rounded_md()
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .when(has_keyboard, |row| row.border_color(rgb(theme.accent)))
            .children(parts)
            .when(!is_empty, |row| row.child(self.render_stage_button(index, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event, _, _| workspace.changes.double_click.press(&pressed, event)),
            )
            .on_click(cx.listener(move |workspace, event: &ClickEvent, window, cx| {
                window.focus(&workspace.changes.focus, cx);
                workspace.changes.choose(index);
                if workspace.changes.double_click.is_over(&name, event) {
                    workspace.open_change(&OpenSelected, window, cx);
                }
                cx.notify();
            }))
    }

    /// The button that undoes the changes of a file. Git must have a version of it, and the list of what is staged has other changes.
    /// Only the chosen line has it, because in each line it would take the room of a short name.
    fn render_undo_button(&self, index: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let Row { side: Side::Unstaged, content } = &self.changes.rows[index] else { return None };
        let Content::File { path, kind: ChangeKind::Modified | ChangeKind::Deleted } = content else { return None };
        let (name, path) = (format!("Undo the changes in {}…", name_of(Some(path))), path.clone());
        let shortcut = UndoChanges { line: None };
        let button = sign_button("undo", name, Some(&shortcut), icon(UNDO, px(14.0), theme(cx).faint_text), false, cx);
        Some(button.tab_stop(false).size(px(22.0)).rounded_md().on_click(cx.listener(
            move |workspace, _, window, cx| {
                cx.stop_propagation(); // Or the click would also choose the line.
                workspace.ask_to_undo(path.clone(), window, cx);
            },
        )))
    }

    /// The button at the end of a line. The keyboard has Space for it, so Tab does not stop here.
    fn render_stage_button(&self, index: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = &self.changes.rows[index];
        let (word, sign) = if row.side == Side::Staged { ("Unstage", MINUS) } else { ("Stage", PLUS) };
        let name = row.path().map_or(format!("{word} all"), |path| format!("{word} {}", name_of(Some(path))));
        let (side, path) = (row.side, row.path().map(String::from));
        sign_button("stage", name, Some(&StageSelected), icon(sign, px(14.0), theme(cx).faint_text), false, cx)
            .tab_stop(false)
            .size(px(22.0))
            .rounded_md()
            .on_click(cx.listener(move |workspace, _, window, cx| {
                cx.stop_propagation(); // Or the click would also choose the line.
                if path.is_some() || workspace.changes.is_as_pressed() {
                    workspace.move_files(side, path.clone(), window, cx);
                }
            }))
    }
}

/// What there is to say instead of a list.
fn sentence(text: &str, cx: &App) -> Stateful<Div> {
    let name = format!("changes say:{text}");
    let text = div().debug_selector(|| name).text_color(rgb(theme(cx).faint_text)).child(text.to_owned());
    div().id("sentence").size_full().px_2().py_1().overflow_y_scroll().child(text)
}

/// How the end of a line says what happened to the file, in a letter, a word and a colour.
fn letter(kind: ChangeKind, theme: &Theme) -> (&'static str, &'static str, u32) {
    match kind {
        ChangeKind::Added | ChangeKind::Untracked => ("A", "new", theme.added),
        ChangeKind::Modified => ("M", "changed", theme.modified),
        ChangeKind::Deleted => ("D", "gone", theme.removed),
        ChangeKind::Conflicted => ("!", "in conflict", theme.warning),
    }
}
