//! The files of the open folder, on the left side of the window.
//!
//! A folder is listed only when it is opened, and again whenever something in it was added or removed. So a project of any
//! size opens at once.

use crate::backend::Asked;
use crate::button::{DoubleClick, choosable, line_id};
use crate::document::{explain, name_of};
use crate::file_commands::{Input, Moving};
use crate::font::with_keycaps;
use crate::icon::{ARROW_DOWN, ARROW_RIGHT, icon};
use crate::keys::{
    self, CloseFolder, FilesPanel, HidePanel, LeavePanel, OpenFolder, OpenSelected, SelectAbove, SelectBelow,
};
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{
    ClickEvent, Context, FocusHandle, KeyDownEvent, Keystroke, Modifiers, MouseButton, Pixels, Role, ScrollStrategy,
    Stateful, UniformListScrollHandle, Window, div, prelude::*, px, rgb, transparent_black, uniform_list,
};
use protocol::{Entry, Failure, Request, Response};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

/// How much further to the right the content of a folder is.
const INDENT: f32 = 14.0;

/// Letters that come faster than this one after another are of the same name.
const SAME_NAME: Duration = Duration::from_secs(1);

pub(crate) struct Tree {
    /// The path of the open folder. Empty until there is one.
    pub root: String,
    /// The user can hide it. It is also hidden until a folder is open.
    pub is_shown: bool,
    /// How wide the user wants it. In a small window it is narrower.
    pub width: Pixels,
    /// The entries of each folder that is opened in the tree, or `None` until they have arrived.
    pub open: BTreeMap<String, Option<Vec<Entry>>>,
    /// The names that Git ignores in each folder. They come later than the entries.
    ignored: BTreeMap<String, BTreeSet<String>>,
    /// The visible lines, from top to bottom. They follow from `open`.
    rows: Vec<Row>,
    /// The path of the line that the keyboard works on.
    pub chosen: Option<String>,
    /// The file in front that was chosen last because it came there.
    followed: Option<String>,
    /// The letters that were just typed, and when the last one was.
    typed: (String, Instant),
    pub menu: Option<(gpui::Point<Pixels>, String)>,
    pub input: Option<Input>,
    pub moving: Option<Moving>,
    double_click: DoubleClick,
    pub focus: FocusHandle,
    scroll: UniformListScrollHandle,
}

struct Row {
    path: String,
    is_dir: bool,
    /// How many folders below the open one it is.
    depth: usize,
    /// Whether Git ignores it or a folder around it.
    is_ignored: bool,
}

impl Tree {
    pub fn new(width: Pixels, cx: &mut Context<Workspace>) -> Self {
        Self {
            root: String::new(),
            is_shown: false,
            width,
            open: BTreeMap::new(),
            ignored: BTreeMap::new(),
            rows: Vec::new(),
            chosen: None,
            followed: None,
            typed: (String::new(), cx.background_executor().now()),
            menu: None,
            input: None,
            moving: None,
            double_click: DoubleClick::default(),
            focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
        }
    }

    /// Whether the entries of the open folder have arrived.
    pub fn is_listed(&self) -> bool {
        matches!(self.open.get(&self.root), Some(Some(_)))
    }

    /// The names of what is directly in the open folder, as far as that is known.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.open.get(&self.root).into_iter().flatten().flatten().map(|entry| entry.name.as_str())
    }

    fn arrange(&mut self) {
        self.ignored.retain(|folder, _| self.open.contains_key(folder)); // They can be many.
        self.rows.clear();
        self.add_rows(&self.root.clone(), 0, false);
    }

    fn add_rows(&mut self, folder: &str, depth: usize, is_ignored: bool) {
        let Some(Some(entries)) = self.open.get(folder) else { return };
        for Entry { name, is_dir } in entries.clone() {
            let is_ignored = is_ignored || self.ignored.get(folder).is_some_and(|names| names.contains(&name));
            let path = Path::new(folder).join(name).to_string_lossy().into_owned();
            self.rows.push(Row { path: path.clone(), is_dir, depth, is_ignored });
            if is_dir {
                self.add_rows(&path, depth + 1, is_ignored);
            }
        }
    }

    fn index_of(&self, path: &str) -> Option<usize> {
        self.rows.iter().position(|row| row.path == path)
    }

    fn chosen_index(&self) -> Option<usize> {
        self.index_of(self.chosen.as_ref()?)
    }

    pub fn selected(&self) -> Option<(&str, bool)> {
        let row = &self.rows[self.chosen_index()?];
        Some((&row.path, row.is_dir))
    }

    /// Leaves a row that goes away, for the next one in its folder. After the last one, it is the one before, or the folder.
    pub fn choose_beside(&mut self, path: &str) {
        let Some(index) = self.index_of(path) else { return };
        let depth = self.rows[index].depth;
        let (above, below) = (&self.rows[..index], &self.rows[index + 1..]);
        let next = below.iter().position(|row| row.depth <= depth).filter(|next| below[*next].depth == depth);
        let before = || above.iter().rposition(|row| row.depth <= depth);
        self.choose(next.map(|next| index + 1 + next).or_else(before).unwrap_or(index));
    }

    fn choose(&mut self, index: usize) {
        if let Some(row) = self.rows.get(index) {
            self.chosen = Some(row.path.clone());
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
    }
}

/// Listing folders.
impl Workspace {
    /// Lists the open folder and every folder that is opened in the tree.
    pub(crate) fn list_folders(&mut self, cx: &mut Context<Self>) {
        self.tree.open.entry(self.tree.root.clone()).or_default();
        for path in self.tree.open.keys().cloned().collect::<Vec<_>>() {
            self.folder_changed(path, cx);
        }
    }

    /// Lists a folder again if it is opened in the tree.
    pub(crate) fn folder_changed(&mut self, path: String, cx: &mut Context<Self>) {
        if self.tree.open.contains_key(&path) {
            self.ask(Request::ReadDir { path: path.clone() }, Asked::List { path: path.clone() }, cx);
            self.look_for_ignored(path, cx);
        }
    }

    fn look_for_ignored(&mut self, path: String, cx: &mut Context<Self>) {
        let root = self.tree.root.clone();
        self.ask(Request::Ignored { root, path: path.clone() }, Asked::Ignored { path }, cx);
    }

    /// A `.gitignore` counts for all folders below it.
    pub(crate) fn look_at_rules(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(around) = path.strip_suffix(".gitignore").map(Path::new) else { return };
        let below = self.tree.open.keys().filter(|folder| Path::new(folder).starts_with(around));
        for path in below.cloned().collect::<Vec<_>>() {
            self.look_for_ignored(path, cx);
        }
    }

    pub(crate) fn rules_were_read(&mut self, path: String, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        // If the folder is gone, the list says so.
        if let Ok(Response::Ignored(names)) = result
            && self.tree.ignored.get(&path) != Some(&names)
        {
            self.tree.ignored.insert(path, names);
            self.tree.arrange();
            cx.notify();
        }
    }

    pub(crate) fn folder_was_listed(
        &mut self,
        path: String,
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The user may have closed it in the meantime.
        let Some(known) = self.tree.open.get_mut(&path) else { return };
        match result {
            Ok(Response::Entries(mut entries)) => {
                entries.retain(|entry| !is_temporary(&entry.name));
                if known.as_ref() == Some(&entries) {
                    return; // Every open folder is listed again whenever the window gets the keyboard.
                }
                *known = Some(entries);
            }
            Err(failure) => {
                // A folder that could be listed before is gone. The news about the folder around it says so too.
                let is_new = known.is_none();
                self.tree.open.remove(&path);
                // Nobody opened it by hand if it was for the file in front, whose tab already says that it is gone.
                let chosen = self.tree.chosen.as_ref().and_then(|chosen| Path::new(chosen).parent());
                if is_new && !chosen.is_some_and(|around| around.starts_with(&path)) {
                    self.tell(format!("{path} cannot be listed: {}", explain(failure)), cx);
                }
            }
            Ok(_) => {}
        }
        let was_missing = self.tree.chosen_index().is_none();
        self.tree.arrange();
        if self.tree.rows.is_empty() && path == self.tree.root {
            self.tree.chosen = None;
        }
        if let Some(input) = &self.tree.input
            && input.from.as_ref().is_some_and(|path| self.tree.index_of(path).is_none())
        {
            if input.field.read(cx).focus.is_focused(window) {
                window.focus(&self.tree.focus, cx);
            }
            self.tree.input = None;
        }
        if was_missing && let Some(index) = self.tree.chosen_index() {
            self.tree.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
    }
}

/// The file in front.
impl Workspace {
    /// Chooses the file that has come to the front. While the user goes through the tree, this waits until they leave it. This is called
    /// before each drawing.
    pub(crate) fn follow_front(&mut self, window: &Window, cx: &mut Context<Self>) {
        // A question can be about the chosen row.
        let is_used = self.tree.focus.is_focused(window) || self.tree.input.is_some() || window.has_active_prompt();
        let front = self.front_path(cx);
        if is_used || front == self.tree.followed {
            return;
        }
        self.tree.followed.clone_from(&front);
        if let Some(path) = front.filter(|path| Path::new(path).starts_with(&self.tree.root)) {
            self.reveal(&path, cx);
        }
    }

    /// Chooses this path in the open folder, and opens the folders around it.
    pub(crate) fn reveal(&mut self, path: &str, cx: &mut Context<Self>) {
        let root = Path::new(&self.tree.root).to_owned();
        for around in Path::new(path).ancestors().skip(1).take_while(|around| *around != root) {
            let around = around.to_str().unwrap().to_owned();
            if !self.tree.open.contains_key(&around) {
                self.tree.open.insert(around.clone(), None);
                self.folder_changed(around, cx);
            }
        }
        self.tree.chosen = Some(path.into());
        if let Some(index) = self.tree.chosen_index() {
            self.tree.choose(index);
        }
    }
}

/// Showing and hiding it.
impl Workspace {
    /// Shows the tree and gives it the keyboard.
    pub(crate) fn show_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.changes.is_shown, self.history.is_shown) = (false, false);
        self.tree.is_shown = true;
        window.focus(&self.tree.focus, cx);
        cx.notify();
    }

    /// Shows the tree, or hides it if it has the keyboard.
    pub(crate) fn files_panel(&mut self, _: &FilesPanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree.focus.is_focused(window) {
            self.hide_tree(&HidePanel, window, cx);
        } else if self.store.is_some() {
            self.show_tree(window, cx);
        }
    }

    fn hide_tree(&mut self, _: &HidePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.tree.is_shown = false;
        self.focus_document(window, cx);
        cx.notify();
    }

    fn leave_tree(&mut self, _: &LeavePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_document(window, cx);
    }
}

/// Whether this is a file that exists only while a save is under way. Showing it would make the tree flicker.
pub(crate) fn is_temporary(name: &str) -> bool {
    let number = name.starts_with('.').then(|| name.rsplit_once(".superedit-")).flatten().map(|(_, number)| number);
    number.is_some_and(|number| number.parse::<u32>().is_ok())
}

/// The keyboard and the mouse.
impl Workspace {
    fn select_above(&mut self, _: &SelectAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.tree.choose(self.tree.chosen_index().map_or(0, |index| index.saturating_sub(1)));
        cx.notify();
    }

    fn select_below(&mut self, _: &SelectBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.tree.choose(self.tree.chosen_index().map_or(0, |index| index + 1));
        cx.notify();
    }

    /// Goes to the next name that begins with what was just typed. If there is none, the letter is the first one of another name.
    fn type_letter(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Keystroke { modifiers, key_char: Some(letter), .. } = &event.keystroke else { return };
        // The field for a name is inside the tree, and what is typed there comes by here too.
        if !modifiers.is_subset_of(&Modifiers::shift()) || !self.tree.focus.is_focused(window) {
            return;
        }
        let now = cx.background_executor().now();
        let (before, since) = &self.tree.typed;
        let before = if now.duration_since(*since) < SAME_NAME { before.as_str() } else { "" };
        let rows = &self.tree.rows;
        for (typed, step) in [(format!("{before}{letter}"), usize::from(before.is_empty())), (letter.clone(), 1)] {
            let first = self.tree.chosen_index().map_or(0, |index| index + step);
            let begins = |row: &Row| name_of(Some(&row.path)).to_lowercase().starts_with(&typed.to_lowercase());
            let mut around = (first..first + rows.len()).map(|index| index % rows.len());
            if let Some(index) = around.find(|index| begins(&rows[*index])) {
                self.tree.typed = (typed, now);
                self.tree.choose(index);
                return cx.notify();
            }
        }
    }

    fn open_selected(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tree.chosen_index() {
            self.use_row(index, window, cx);
        }
    }

    fn open_folder_row(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tree.chosen_index() else { return };
        let row = &self.tree.rows[index];
        if !row.is_dir {
            return;
        }
        if self.tree.open.contains_key(&row.path) {
            self.select_below(&SelectBelow, window, cx);
        } else {
            self.use_row(index, window, cx);
        }
    }

    /// Closes the folder, or goes to the folder around what is chosen.
    fn close_folder_row(&mut self, _: &CloseFolder, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tree.chosen_index() else { return };
        let row = &self.tree.rows[index];
        if self.tree.open.contains_key(&row.path) {
            return self.use_row(index, window, cx);
        }
        let around = self.tree.rows[..index].iter().rposition(|other| other.depth < row.depth);
        self.tree.choose(around.unwrap_or(index));
        cx.notify();
    }

    /// Opens a file, or opens or closes a folder.
    fn use_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tree.choose(index);
        let Some(Row { path, is_dir, .. }) = self.tree.rows.get(index) else { return };
        let path = path.clone();
        if !is_dir {
            self.open_file(path, None, window, cx);
        } else if self.tree.open.remove(&path).is_none() {
            self.tree.open.insert(path.clone(), None);
            self.folder_changed(path, cx);
        }
        self.tree.arrange();
        cx.notify();
    }
}

impl Workspace {
    pub(crate) fn render_tree(&self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let rows = cx.processor(|workspace, range: std::ops::Range<usize>, window, cx| {
            range.map(|index| workspace.render_row(index, window, cx)).collect()
        });
        div()
            .id("tree")
            .debug_selector(|| "tree".into())
            .role(Role::Tree)
            .aria_label("Files")
            .key_context(keys::TREE)
            .track_focus(&self.tree.focus)
            .on_action(cx.listener(|workspace, _: &keys::NewFile, window, cx| workspace.new_entry(window, cx)))
            .on_action(cx.listener(|workspace, _: &keys::Rename, window, cx| workspace.rename_entry(window, cx)))
            .on_action(cx.listener(|workspace, _: &keys::MoveToTrash, window, cx| workspace.ask_to_trash(window, cx)))
            .on_action(cx.listener(Self::hide_tree))
            .on_action(cx.listener(Self::leave_tree))
            .on_action(cx.listener(Self::select_above))
            .on_action(cx.listener(Self::select_below))
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(Self::open_folder_row))
            .on_action(cx.listener(Self::close_folder_row))
            .on_key_down(cx.listener(Self::type_letter))
            .flex_1()
            .min_h_0()
            .px_2()
            .py_1()
            .flex()
            .flex_col()
            .children(self.name_field(cx))
            .when(self.tree.rows.is_empty() && self.tree.is_listed() && self.tree.input.is_none(), |tree| {
                tree.child(div().debug_selector(|| "empty folder".into()).child("This folder is empty.")).child(
                    crate::button::button("first file", "New file", cx)
                        .on_click(cx.listener(|workspace, _, window, cx| workspace.new_entry(window, cx))),
                )
            })
            .child(uniform_list("rows", self.tree.rows.len(), rows).flex_1().min_h_0().track_scroll(&self.tree.scroll))
    }

    fn render_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let theme = theme(cx);
        let Row { path, is_dir, depth, is_ignored } = &self.tree.rows[index];
        let menu = path.clone();
        let name = name_of(Some(path)).to_owned();
        let is_open = self.tree.open.contains_key(path);
        let is_chosen = self.tree.chosen.as_ref() == Some(path);
        let has_keyboard = is_chosen && self.tree.focus.is_focused(window);
        let (pressed, clicked, turned) = (path.clone(), path.clone(), path.clone());
        let arrow = div().id("arrow").debug_selector(|| format!("arrow:{name}"));
        let arrow = arrow.w(px(18.0)).h_full().flex_none().flex().items_center();
        let arrow = arrow.when(*is_dir, |arrow| {
            let sign = if is_open { ARROW_DOWN } else { ARROW_RIGHT };
            arrow.child(icon(sign, px(12.0), theme.faint_text)).on_click(cx.listener(
                move |workspace, _, window, cx| {
                    cx.stop_propagation(); // Or the second of two quick clicks would also count as one on the name.
                    window.focus(&workspace.tree.focus, cx);
                    if let Some(index) = workspace.tree.index_of(&turned) {
                        workspace.use_row(index, window, cx);
                    }
                },
            ))
        });
        choosable(div().id(line_id(index, path)), is_chosen, cx)
            .debug_selector(|| format!("tree:{name}"))
            .role(Role::TreeItem)
            .aria_label(name.clone())
            .aria_selected(is_chosen)
            .when(*is_dir, |row| row.aria_expanded(is_open))
            .w_full()
            .h(px(26.0))
            .flex()
            .items_center()
            .pl(px(5.0 + INDENT * *depth as f32))
            .rounded_md()
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .when(has_keyboard, |row| row.border_color(rgb(theme.accent)))
            .child(arrow)
            .child(
                div()
                    .debug_selector(|| format!("{}:{name}", if has_keyboard { "keyboard" } else { "name" }))
                    .truncate()
                    .when(*is_ignored, |name| name.text_color(rgb(theme.faint_text)))
                    .child(with_keycaps(name.clone())),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |workspace, event: &gpui::MouseDownEvent, window, cx| {
                    if let Some(index) = workspace.tree.index_of(&menu) {
                        window.focus(&workspace.tree.focus, cx);
                        workspace.tree.choose(index);
                        workspace.tree.menu = Some((event.position, menu.clone()));
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event, _, _| workspace.tree.double_click.press(&pressed, event)),
            )
            .on_click(cx.listener(move |workspace, event: &ClickEvent, window, cx| {
                window.focus(&workspace.tree.focus, cx);
                // The list can have changed since it was drawn.
                let Some(index) = workspace.tree.index_of(&clicked) else { return };
                workspace.tree.choose(index);
                if workspace.tree.double_click.is_over(&clicked, event) {
                    workspace.use_row(index, window, cx);
                }
                cx.notify();
            }))
    }
}
