//! Making a commit: the message at the bottom of the panel "Changes", and what happens while Git makes it and after that.
//!
//! The message is the user's text, so it must not get lost. Each edit is written to a file in the state folder, with one
//! message for each folder. The field is only emptied after a commit with exactly this message was made.
//!
//! Agents stage files and switch branches meanwhile. So a commit takes along the stamp of what the panel shows, and Git makes it only
//! if that is still so. If a view of differences is in front, that must show the same.
//!
//! A commit can take minutes, because Git runs the user's hooks, and signing may ask for a password. The window works on meanwhile,
//! says how long it has been, and lets the user stop it.

use crate::backend::Asked;
use crate::button::{button, tooltip};
use crate::document::{Document, explain, name_of};
use crate::editor::{Edited, Editor};
use crate::git::Status;
use crate::keys::{self, ChangesPanel, LeavePanel, MakeCommit, WriteMessage};
use crate::state_file;
use crate::theme::theme;
use crate::workspace::Workspace;
use futures::channel::oneshot;
use gpui::{App, Context, Div, Entity, Pixels, Task, Window, div, prelude::*, px, rgb};
use protocol::{Failure, GitRequest, Request, Response, Side};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use text::{Edit, Group};

/// The file in the state folder. It holds a message for each folder that has one.
const FILE: &str = "commit-messages.json";

/// How long the status bar names a new commit.
const NAMED: Duration = Duration::from_secs(8);

/// Most commits are over before this. Until then there is no button to stop it: it would only flicker, and a second click on "Commit"
/// could hit it.
const STOPPABLE: Duration = Duration::from_secs(1);

/// After this time, the user may ask themselves what Git is waiting for.
const LONG: Duration = Duration::from_secs(5);

/// While files go from one side to the other.
const MOVING: &str = "Changing what is staged…";

/// The height of a row of the message.
const ROW: Pixels = px(22.0);

pub(crate) struct Commit {
    pub message: Entity<Editor>,
    /// The message as this window has left it in the state folder. Another window may have put its own there since.
    /// The thread that writes it notes this.
    kept: Arc<Mutex<String>>,
    /// How often the message changed. While the disk is slow, only the newest one of those that wait is written.
    changes: Arc<AtomicU64>,
    /// When the commit that is under way was started.
    pub started: Option<Instant>,
    /// Whether the user has stopped it. Its hook gets a moment to end.
    is_stopping: bool,
    /// What the status bar says about the last commit, for a moment.
    made: Option<String>,
    /// Draws the time that a commit takes, and later takes back `made`.
    clock: Task<()>,
}

impl Commit {
    pub fn new(message: &str, cx: &mut Context<Workspace>) -> Self {
        let kept = Arc::new(Mutex::new(message.into()));
        let message = cx.new(|cx| {
            let mut editor = Editor::field("Message", message, cx);
            editor.focus = editor.focus.tab_stop(true);
            editor.wraps = true;
            editor
        });
        cx.subscribe(&message, |workspace, message, _: &Edited, cx| {
            // Input methods write without a key. But the program empties the field too, after a commit.
            if message.read(cx).document.len() > 0 {
                workspace.user_acted();
            }
            workspace.keep_message(cx);
        })
        .detach();
        let (changes, clock) = (Arc::default(), Task::ready(()));
        Self { message, kept, changes, started: None, is_stopping: false, made: None, clock }
    }

    /// What the status bar says.
    pub fn news(&self, cx: &App) -> Option<String> {
        let under_way = |time: Duration| match self.is_stopping {
            true => "Stopping the commit…".into(),
            false => format!("Committing… {} s", time.as_secs()),
        };
        self.time(cx).map(under_way).or(self.made.clone())
    }

    /// How long the commit that is under way has been running.
    fn time(&self, cx: &App) -> Option<Duration> {
        self.started.map(|started| cx.background_executor().now().duration_since(started))
    }
}

/// The first line with something on it, cut off if it is long.
fn first_line(message: &str) -> String {
    const MOST: usize = 50;
    let line = message.trim().lines().next().unwrap_or_default();
    let end = line.char_indices().nth(MOST);
    end.map_or(line.into(), |(end, _)| format!("{}…", &line[..end]))
}

/// The message that an earlier window left for this folder.
pub(crate) fn kept_message(state_dir: &Path, folder: &str) -> String {
    state_file::read::<BTreeMap<String, String>>(state_dir, FILE).unwrap_or_default().remove(folder).unwrap_or_default()
}

/// The message.
impl Workspace {
    /// Goes to the message, or to the panel if it cannot be written now.
    pub(crate) fn write_message(&mut self, _: &WriteMessage, window: &mut Window, cx: &mut Context<Self>) {
        if !self.changes.focus.is_focused(window) {
            self.changes_panel(&ChangesPanel, window, cx);
        }
        if self.store.is_some() && self.can_commit(window, cx) {
            let focus = self.commit.message.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
    }

    /// Whether the message is to be seen. It is not taken from under the hand if Git fails while the user writes.
    fn can_commit(&self, window: &Window, cx: &App) -> bool {
        let message = self.commit.message.read(cx);
        let is_in_use = message.focus.is_focused(window) || message.document.len() > 0;
        self.trusted == Some(true) && (is_in_use || !matches!(self.git.status, Some(Err(_))))
    }

    fn keep_message(&mut self, cx: &mut Context<Self>) {
        let (folder, message) = (self.tree.root.clone(), self.commit.message.read(cx).document.text());
        let (kept, changes) = (self.commit.kept.clone(), self.commit.changes.clone());
        let change = changes.fetch_add(1, Ordering::Relaxed) + 1;
        let write = move |state_dir: &Path| {
            if changes.load(Ordering::Relaxed) != change {
                return Ok(());
            }
            let mut kept = kept.lock().unwrap();
            state_file::change(state_dir, FILE, |messages: &mut BTreeMap<String, String>| {
                if !message.is_empty() {
                    messages.insert(folder, message.clone());
                } else if messages.get(&folder) == Some(&*kept) {
                    messages.remove(&folder);
                }
            })?;
            *kept = message;
            Ok(())
        };
        self.keep("The commit message will be lost with this window", write, cx);
        cx.notify();
    }
}

/// Committing.
impl Workspace {
    pub(crate) fn commit(&mut self, _: &MakeCommit, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.commit.message.read(cx);
        let (message, state) = (field.document.text(), field.document.state());
        if message.trim().is_empty() {
            let focus = field.focus.clone();
            return window.focus(&focus, cx);
        }
        let is_busy = self.commit.started.is_some() || self.git.is_moving() || self.backend.outbox.is_none();
        let Some(Ok(Status { stamp: seen, .. })) = self.git.status else { return };
        if is_busy || self.changes.count(Side::Staged) == 0 {
            return; // The window says it.
        }
        if self.shows_older_than(seen) {
            let text =
                "Nothing was committed, because the changes in front were not up to date. Look at them again first.";
            self.tell(text.into(), cx);
            return self.git_changed(cx);
        }
        let name = first_line(&message);
        let (send, receive) = oneshot::channel();
        self.ask(Request::Git(GitRequest::Commit { message, seen }), Asked::Once(send), cx);
        self.output = None;
        self.stop_closing(); // Or the window would close when a text is saved, and stop the commit.
        self.start_clock(cx);
        cx.spawn(async move |workspace, cx| {
            let answer = receive.await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.commit.started = None;
                match answer {
                    Ok(Ok(Response::Done)) => workspace.commit_was_made(&name, state, cx),
                    Ok(Ok(Response::CommitStopped { made, said })) => {
                        if made == Some(true) {
                            workspace.commit_was_made(&name, state, cx);
                        }
                        workspace.commit_was_stopped(made, &said, cx);
                    }
                    Ok(Err(Failure::Stale)) => {
                        let text = "Nothing was committed, because the branch or what is staged has changed in the meantime. \
                            Look at the list again first.";
                        workspace.tell(text.into(), cx);
                    }
                    Ok(Err(failure)) => workspace.show_output("The commit was not made", &explain(failure), cx),
                    Ok(Ok(_)) => {}
                    Err(_) => {
                        let text = "Nobody knows whether the commit was made, because the backend ended meanwhile. \
                            Look at the last commit before you try again.";
                        workspace.tell(text.into(), cx);
                    }
                }
                workspace.git_changed(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_commit(&mut self, cx: &mut Context<Self>) {
        self.commit.is_stopping = true;
        // The answer to the commit itself says how it went.
        drop(self.request(Request::StopCommit, cx));
        cx.notify();
    }

    fn commit_was_stopped(&mut self, made: Option<bool>, said: &str, cx: &mut Context<Self>) {
        let title = match made {
            Some(true) => "The commit was made, and what ran after it was stopped",
            Some(false) => "The commit was stopped, and there is no new one",
            None => "The commit was stopped, but maybe too late",
        };
        self.show_output(title, if said.is_empty() { "Nothing was printed." } else { said }, cx);
        if made.is_none() {
            let text = "Nobody knows whether the commit was made. Look at the last commit before you try again.";
            self.tell(text.into(), cx);
        }
    }

    fn start_clock(&mut self, cx: &mut Context<Self>) {
        self.commit.started = Some(cx.background_executor().now());
        self.commit.is_stopping = false;
        self.commit.made = None;
        self.commit.clock = cx.spawn(async move |workspace, cx| {
            let is_running = |workspace: &mut Self, cx: &mut Context<Self>| {
                cx.notify();
                workspace.commit.started.is_some()
            };
            while let Ok(true) = workspace.update(cx, is_running) {
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        });
        cx.notify();
    }

    /// `name` is what the user knows it by, and `state` names the text that was sent.
    fn commit_was_made(&mut self, name: &str, state: u64, cx: &mut Context<Self>) {
        self.commit.message.update(cx, |field, cx| {
            // What the user wrote meanwhile is for the next one.
            if field.document.state() == state {
                let all = Edit { range: 0..field.document.len(), insert: String::new() };
                let change = field.document.edit(|buffer| buffer.edit(vec![all], Group::New).ok());
                field.follow(change.expect("an empty text is not too large"), cx);
            }
        });
        self.commit.made = Some(format!("Committed: {name}"));
        self.commit.clock = cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(NAMED).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.commit.made = None;
                cx.notify();
            });
        });
    }
}

/// Drawing it.
impl Workspace {
    /// The message, what stands in the way of a commit, and the button for what is to be done next.
    pub(crate) fn render_commit(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.can_commit(window, cx) {
            return None;
        }
        let theme = theme(cx);
        let field = &self.commit.message;
        let is_empty = field.read(cx).document.len() == 0;
        let has_keyboard = field.read(cx).focus.is_focused(window);
        let hint = div().absolute().top_0().left_1().text_color(rgb(theme.faint_text)).child("Message");
        let field = div()
            .debug_selector(|| format!("commit message:{}", self.commit.message.read(cx).document.text()))
            .relative()
            .h(self.message_height(window, cx))
            .p_1()
            .border_1()
            .border_color(rgb(if has_keyboard { theme.accent } else { theme.border }))
            .rounded_md()
            .bg(rgb(theme.background))
            .child(field.clone())
            .when(is_empty, |field| field.child(hint.p_1()));
        let (text, stages) = self.before_commit(cx);
        let says = |text: &str| {
            let name = format!("commit says:{text}");
            div().debug_selector(|| name).text_color(rgb(theme.faint_text)).child(text.to_owned())
        };
        let next = if stages {
            div().flex().child(button("stage all", "Stage all", cx).on_click(cx.listener(
                |workspace, _, window, cx| {
                    if workspace.changes.is_as_pressed() {
                        workspace.move_files(Side::Unstaged, None, window, cx);
                    }
                },
            )))
        } else {
            let hint = format!("Commit ({})", keys::shortcut(&MakeCommit, cx));
            let commit = button("commit", "Commit", cx).tooltip(move |_, cx| tooltip(hint.clone(), cx)).on_click(
                cx.listener(|workspace, _, window, cx| {
                    if workspace.changes.commits_as_pressed() {
                        workspace.commit(&MakeCommit, window, cx);
                    }
                }),
            );
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(commit)
                .when(self.git.is_moving(), |next| next.child(says(MOVING)))
        };
        let time = self.commit.time(cx);
        let part = div().key_context(keys::COMMIT).on_action(cx.listener(Self::leave_message));
        let part = part.on_action(cx.listener(Self::hide_changes));
        let part = part.flex_none().flex().flex_col().gap_2().p_2().border_t_1().border_color(rgb(theme.border));
        let text = text.map(|text| says(&text));
        if let Some(time) = time {
            let can_stop = time >= STOPPABLE && !self.commit.is_stopping;
            let stop = can_stop.then(|| {
                // The debugger has a button "Stop" too, and whoever only hears them must know which is which.
                let name = "Stop the commit";
                let stop =
                    button("stop commit", "Stop", cx).aria_label(name).debug_selector(|| format!("button:{name}"));
                stop.on_click(cx.listener(|workspace, _, _, cx| workspace.stop_commit(cx)))
            });
            // The button is at the right, because the one for the commit was at the left. It has its room from the start, so nothing
            // jumps when it comes.
            let row = div().flex().items_center().gap_2().min_h(px(32.0));
            return Some(
                part.child(field).child(row.children(text.map(|text| text.flex_1().min_w_0())).children(stop)),
            );
        }
        Some(if stages {
            // The button for the commit comes to the bottom as soon as everything is staged. A second click must not hit it, so there is
            // only text in that place now.
            part.child(field).child(next).children(text.map(|text| text.min_h(px(32.0))))
        } else {
            part.child(field).children(text).child(next)
        })
    }

    /// Five rows, or fewer in a low window. With a longer message, the field grows until it has two fifths of the window.
    fn message_height(&self, window: &Window, cx: &App) -> Pixels {
        let height = window.viewport_size().height;
        let border = px(10.0); // With the space inside of it.
        let least = (height * 0.2).min(ROW * 5.0 + border);
        let most = height * 0.4;
        let rows = self.commit.message.read(cx).count_rows((most / ROW) as usize + 1);
        (ROW * rows as f32 + border).clamp(least, most)
    }

    /// What the user should know before the next commit, and whether something must be staged first.
    fn before_commit(&self, cx: &App) -> (Option<String>, bool) {
        if let Some(time) = self.commit.time(cx) {
            let mut text = self.commit.news(cx).unwrap_or_default();
            if time >= LONG && !self.commit.is_stopping {
                text += ". A hook may still be running, or a password is asked for in another window.";
            }
            return (Some(text), false);
        }
        if self.changes.count(Side::Staged) == 0 {
            let has_changes = self.changes.count(Side::Unstaged) > 0;
            let text = if self.git.is_moving() { MOVING } else { "Nothing is staged for a commit yet." };
            return (has_changes.then(|| text.into()), has_changes);
        }
        let paths = self.editors.iter().map(|editor| &editor.read(cx).document);
        let unsaved: Vec<_> = paths.filter(|document| document.is_unsaved()).filter_map(Document::path).collect();
        let text = match unsaved[..] {
            [] => None,
            [path] => Some(format!("{} has changes that are not saved. They will not be in it.", name_of(Some(path)))),
            _ => Some(format!("{} files have changes that are not saved. They will not be in it.", unsaved.len())),
        };
        (text, false)
    }

    fn leave_message(&mut self, _: &LeavePanel, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_document(window, cx);
    }
}
