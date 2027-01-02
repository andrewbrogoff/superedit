//! The folders that were opened lately, in a list to open one of them again, and how another folder takes the place of the open one.
//!
//! `folders.json` has the list, see `place.rs`. Working copies of one repository stand together under its name, each with its branch.
//! `working_copy.rs` reads that from Git's files, for each folder on a thread of its own: one in the network may never answer, and
//! neither the window nor the other lines wait for it.
//!
//! Another folder in the same window is the end of this one and a new start. The user is asked what a closing window asks. Then this
//! [`Workspace`] writes what a closing one writes, and a new one takes its place at once, which opens the folder when that is on the disk.

use crate::document::name_of;
use crate::go_to::{Picking, Purpose};
use crate::keys::{self, RecentFolders, RemoveSelected};
use crate::new_project::Made;
use crate::notice::withdraw_question;
use crate::picker::Row;
use crate::running::OpenFile;
use crate::working_copy::{WorkingCopy, working_copy};
use crate::workspace::{LAST_WRITES, Workspace};
use crate::{place, real_folder, running};
use futures::channel::oneshot;
use futures::stream::{FuturesUnordered, StreamExt};
use futures::{FutureExt, future};
use gpui::{App, Context, Global, Window, prelude::*};
use std::collections::BTreeMap;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::{fs, mem, thread};

/// Starts another window for a folder. Only the program knows how it is started itself.
pub struct NewWindow(pub fn(&Path) -> io::Result<()>);

impl Global for NewWindow {}

/// How much of the name of a branch a line has, so that there is room for the path too.
const MOST_OF_BRANCH: usize = 30;

/// What comes after the open folder.
pub(crate) enum Next {
    Folder(String),
    /// One that was just made.
    Project(Made),
    Home,
}

/// The keys of the lines "Close project", "New project…" and "Clone…". No path has such a name. That of "Open folder…" is empty.
const CLOSE: &str = "\0";
const NEW: &str = "\0new";
const CLONE: &str = "\0clone";
const STOP_TRUSTING: &str = "\0trust";

fn is_command(key: &str) -> bool {
    key.is_empty() || key.starts_with('\0')
}

/// What Git's files say about a folder, or why the folder cannot be read.
type Looked = Result<Option<WorkingCopy>, ErrorKind>;

/// A folder of the list.
pub(crate) struct Recent {
    pub path: String,
    /// `None` until the folder has answered.
    looked: Option<Looked>,
}

impl Recent {
    fn repository(&self) -> Option<&Path> {
        Some(&self.looked.as_ref()?.as_ref().ok()?.as_ref()?.repository)
    }

    /// The name, and the branch or what is wrong.
    fn name_and_more(&self) -> (String, &str) {
        let name = name_of(Some(&self.path)).to_owned();
        match &self.looked {
            Some(Ok(Some(copy))) => (copy.name(), &copy.branch),
            Some(Err(ErrorKind::NotFound)) => (name, "not found"),
            Some(Err(_)) => (name, "cannot be opened"),
            _ => (name, ""),
        }
    }

    /// Whether the name, the path or the whole branch has this text in small letters.
    fn fits(&self, typed: &str) -> bool {
        let (name, more) = self.name_and_more();
        [&name, &*self.path, more].iter().any(|text| text.to_lowercase().contains(typed))
    }

    /// `delete` is the name of the key that takes a folder off the list.
    fn row(&self, is_open: bool, delete: &str) -> Row {
        let (label, more) = self.name_and_more();
        let about = match is_open {
            true => "This folder is open in this window.".into(),
            false => format!(
                "Enter or a click opens it in this window, with Shift in a new one. {delete} in the empty field takes it \
                 off this list, and deletes nothing on the disk."
            ),
        };
        let detail = |more: &str| format!("{} · {more}", self.path).trim_end_matches(" · ").to_owned();
        let mut short: String = more.chars().take(MOST_OF_BRANCH).collect();
        if short.len() < more.len() {
            short.push('…');
        }
        let about = format!("{}\n{about}", detail(more));
        // The path comes first, because its start is cut when there is too little room.
        let detail = detail(&short);
        let is_faint = matches!(self.looked, Some(Err(_)));
        Row { key: self.path.clone(), label, detail, about, is_faint, end_counts: true }
    }
}

/// Says in plain words why a folder cannot be opened.
pub(crate) fn why(error: &io::Error) -> String {
    match error.kind() {
        ErrorKind::NotFound => "it is not there any more".into(),
        ErrorKind::NotADirectory => "it is not a folder".into(),
        ErrorKind::PermissionDenied => "you may not read it".into(),
        _ => error.to_string(),
    }
}

/// Who waits for each folder that a thread is looking at.
static WAITING: Mutex<BTreeMap<String, Vec<oneshot::Sender<Looked>>>> = Mutex::new(BTreeMap::new());

/// Looks at a folder on a thread of its own, because one in the network may never answer, and nothing else must wait behind it.
/// While it has not answered, no second thread is started for it, however often the list is opened.
fn look_at(path: &str) -> oneshot::Receiver<Looked> {
    let (send, looked) = oneshot::channel();
    let mut waiting = WAITING.lock().unwrap();
    let is_new = !waiting.contains_key(path);
    waiting.entry(path.to_owned()).or_default().push(send);
    if is_new {
        let folder = path.to_owned();
        let looking = thread::Builder::new().spawn(move || {
            let found = working_copy(Path::new(&folder)).map_err(|error| error.kind());
            for send in WAITING.lock().unwrap().remove(&folder).unwrap_or_default() {
                let _ = send.send(found.clone());
            }
        });
        if looking.is_err() {
            waiting.remove(path); // The system has no thread left. The folder stays without an answer, and the next list asks again.
        }
    }
    looked
}

fn lists_folders(open: &Picking) -> bool {
    matches!(open.purpose, Purpose::Folders | Purpose::Home)
}

/// The list.
impl Workspace {
    pub(crate) fn recent_folders(&mut self, _: &RecentFolders, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_home() {
            return self.focus_document(window, cx); // The list is there already.
        }
        self.open_folders(Purpose::Folders, window, cx);
    }

    /// Opens the list as a box, or as a part of Home.
    pub(crate) fn open_folders(&mut self, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) {
        self.open_picker(purpose, "Open a folder", "A part of a name, a branch or a path".into(), window, cx);
        self.recent = None;
        self.show_folders(cx);
        let state_dir = self.state_dir.clone();
        // On Home, the last folder can still have something to write, such as another one that the user took off the list.
        let written = (purpose == Purpose::Home).then(|| self.written(cx));
        let listed = cx.background_spawn(async move {
            if let Some(written) = written {
                written.await;
            }
            place::recent(&state_dir)
        });
        let looking = cx.spawn(async move |workspace, cx| {
            let paths = listed.await;
            let recent = paths.iter().map(|path| Recent { path: path.clone(), looked: None }).collect();
            let looks = paths.into_iter().map(|path| look_at(&path).map(|looked| (path, looked)));
            let mut looks: FuturesUnordered<_> = looks.collect();
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.recent = Some(recent);
                workspace.show_folders(cx);
            });
            while let Some((path, looked)) = looks.next().await {
                let _ = workspace.update(cx, |workspace, cx| {
                    // The user can have taken it off the list meanwhile.
                    if let Some(recent) = workspace.recent.iter_mut().flatten().find(|recent| recent.path == path) {
                        recent.looked = looked.ok();
                    }
                    workspace.show_folders(cx);
                });
            }
        });
        if let Some(open) = self.home.as_mut().or(self.picking.as_mut()) {
            open.search = Some(looking); // It ends with the box.
        }
    }

    /// Shows the folders that fit the text of the field, if their list is open.
    pub(crate) fn show_folders(&mut self, cx: &mut Context<Self>) {
        let open = self.home.as_mut().or(self.picking.as_mut());
        let Some(open) = open.filter(|open| lists_folders(open)) else { return };
        let typed = open.view.read(cx).text(cx).trim().to_lowercase();
        let other = Row {
            label: "Open folder…".into(),
            about: "Any folder of this computer. With Shift, it opens in a new window.".into(),
            ..Row::default()
        };
        let new = Row {
            key: NEW.into(),
            label: "New project…".into(),
            about: "Makes a folder with the first files of a project, and opens it.".into(),
            ..Row::default()
        };
        let clone = Row {
            key: CLONE.into(),
            label: "Clone…".into(),
            about: "Copies a repository from a server into a new folder, and opens it.".into(),
            ..Row::default()
        };
        let close = Row {
            key: CLOSE.into(),
            label: "Close project".into(),
            about: "Closes the open folder and shows the recent ones. Text that is not saved is asked about first."
                .into(),
            ..Row::default()
        };
        let stop_trusting = Row {
            key: STOP_TRUSTING.into(),
            label: "Stop trusting this folder".into(),
            about: "Ends what runs for the open folder, such as terminals and language servers. You are asked first."
                .into(),
            ..Row::default()
        };
        let stop_trusting = (self.trusted == Some(true)).then_some(stop_trusting);
        // Home has buttons for the first three, and nothing to close.
        let other = (open.purpose == Purpose::Folders).then_some([other, new, clone]);
        let close = self.store.is_some().then_some(close);
        let recent = self.recent.as_deref().unwrap_or_default();
        // The working copies of one repository stand together, where the one stands that was opened last.
        let place = |folder: &&Recent| {
            let own = folder.repository();
            recent.iter().position(|other| other.path == folder.path || own.is_some() && other.repository() == own)
        };
        let mut folders: Vec<_> = recent.iter().collect();
        folders.sort_by_key(place);
        let delete = keys::shortcut(&RemoveSelected, cx);
        folders.retain(|recent| recent.fits(&typed));
        let rows = folders.iter().map(|recent| recent.row(recent.path == self.tree.root, &delete));
        let fits = |row: &Row| row.label.to_lowercase().contains(&typed);
        let commands = other.into_iter().flatten().chain(close).filter(fits);
        let mut rows: Vec<_> = commands.chain(rows).chain(stop_trusting.filter(fits)).collect();
        if !typed.is_empty() {
            // Whoever types "old" means a folder of that name first, then one with it in its path, and no command.
            rows.sort_by_key(|row| (is_command(&row.key), !row.label.to_lowercase().contains(&typed)));
        }
        let news = (rows.is_empty() && self.recent.is_some()).then(|| "No folder fits.".into());
        open.found = rows.iter().map(|row| row.key.clone()).collect();
        open.view.update(cx, |view, cx| view.show(rows, news, false, cx));
    }

    /// The list of folders, unless another box is open above it. Then the keys are for that one.
    fn folder_list(&self) -> Option<&Picking> {
        self.picking.as_ref().or(self.home.as_ref()).filter(|open| lists_folders(open))
    }

    /// The place and the key of the chosen line, which is the path of a folder.
    fn chosen_folder(&self, cx: &mut Context<Self>) -> Option<(usize, String)> {
        let open = self.folder_list()?;
        let index = open.view.update(cx, |view, _| view.take(false))?;
        Some((index, open.found.get(index)?.clone()))
    }

    /// Opens the chosen folder: in this window, or `aside` in a new one.
    pub(crate) fn take_folder(&mut self, aside: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, path)) = self.chosen_folder(cx) else { return };
        self.close_picker(window, cx);
        if path.is_empty() {
            self.choose_folder(aside, window, cx);
        } else if path == NEW {
            self.ask_for_project(window, cx);
        } else if path == CLONE {
            self.ask_for_clone(window, cx);
        } else if path == CLOSE {
            self.close_project(window, cx);
        } else if path == STOP_TRUSTING {
            self.ask_to_stop_trusting(window, cx);
        } else if self.is_home()
            || self.recent.iter().flatten().any(|recent| recent.path == path && recent.looked.is_some())
        {
            // Home waits for a slow folder, because there is nothing else to go on with.
            self.go_to_folder(path.into(), aside, window, cx);
        } else {
            self.tell(format!("{path} cannot be opened: it has not answered yet"), cx);
        }
    }

    /// Takes the chosen folder off the list, but not the open one, which would be back with the next change. In other lists, and with
    /// text in the field, the key is for the text: people press it to empty a field.
    pub(crate) fn forget_folder(&mut self, _: &RemoveSelected, _: &mut Window, cx: &mut Context<Self>) {
        let is_empty = self.folder_list().is_some_and(|open| open.view.read(cx).text(cx).is_empty());
        let chosen = if is_empty { self.chosen_folder(cx) } else { None };
        let Some((index, path)) = chosen else { return cx.propagate() };
        if is_command(&path) || path == self.tree.root {
            return;
        }
        self.recent.iter_mut().for_each(|recent| recent.retain(|recent| recent.path != path));
        let lost = "The folder will be in the list again, because that could not be kept";
        self.keep(lost, move |state_dir| place::forget(state_dir, &path), cx);
        self.show_folders(cx);
        if let Some(open) = self.folder_list() {
            open.view.update(cx, |view, cx| view.choose_near(index, cx));
        }
    }
}

/// Another folder, in this window or in a new one.
impl Workspace {
    /// Opens a folder, in a new window if `aside`, once another thread has found that it can be read and where it really is: the list
    /// can be old, and a link can lead to the open folder. If another window has it, that one comes to the front instead, because two
    /// windows do not see each other's unsaved text.
    pub(crate) fn go_to_folder(&mut self, folder: PathBuf, aside: bool, window: &mut Window, cx: &mut Context<Self>) {
        let acts = self.acts;
        self.opening = self.store.is_none().then(|| folder.display().to_string());
        cx.notify();
        let (open, state_dir) = (PathBuf::from(&self.tree.root), self.state_dir.clone());
        let found = cx.background_spawn(async move {
            let there = fs::read_dir(&folder);
            there.map_err(|error| format!("{} cannot be opened: {}", folder.display(), why(&error)))?;
            let folder = real_folder(&folder);
            // If nobody can be asked, this window opens it.
            match folder != open && running::send(&state_dir, Some(&folder), None).unwrap_or(false) {
                true => Err(format!("{} is open in another window already.", folder.display())),
                false => Ok(folder),
            }
        });
        self.looking_at = cx.spawn_in(window, async move |workspace, cx| {
            let found = found.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.opening = None;
                cx.notify();
                match found {
                    // It took its time, and the user has gone on. Without a folder they only wait, so there it stays what they want.
                    _ if workspace.store.is_some() && workspace.acts != acts => {}
                    Ok(folder) => workspace.take_found(folder, aside, window, cx),
                    Err(problem) => workspace.tell(problem, cx),
                }
            });
        });
    }

    /// The same, for a folder that is there. The open one stays as it is.
    fn take_found(&mut self, folder: PathBuf, aside: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A name that cannot be used is said now, and not after the questions and the end of the open folder.
        let Some(folder) = self.in_unicode(folder, cx).filter(|folder| *folder != self.tree.root) else { return };
        if aside {
            if let Err(error) = cx.global::<NewWindow>().0(Path::new(&folder)) {
                self.tell(format!("superedit cannot be started once more: {}", why(&error)), cx);
            }
        } else if self.store.is_none() {
            self.open_after_writes(folder, None, window, cx);
        } else {
            self.end_for(Next::Folder(folder), window, cx);
        }
    }

    /// Lets the open folder go, after the questions that closing the window asks.
    pub(crate) fn end_for(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        self.next = Some(next);
        if self.may_leave(window, cx) {
            self.leave(window, cx);
        }
    }

    /// The user has let go of the open folder. The window closes, or the folder that they chose or Home takes its place.
    ///
    /// For those, this view ends as `finish` ends one whose window closes, but nothing waits for the disk on the window's
    /// thread: keys pressed meanwhile would answer the first question of the next folder before anyone has seen it. No text needs that
    /// wait. The questions before this have saved or discarded each one, and the journals are let go when this view is gone. The
    /// place of this folder and its other answers are still to be written. The next folder waits for them, see
    /// [`Self::open_after_writes`], and so does a window that closes before that, because the next view gets the thread that
    /// writes. It also gets the sizes of the window and its panels, which may not be on the disk yet.
    pub(crate) fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(after) = self.next.take() else {
            return window.remove_window();
        };
        withdraw_question(cx); // It was about this folder, and nobody is left to hear the answer.
        self.hears.clear(); // Otherwise `finish` would run when this view goes, and wait.
        if let Some(outbox) = self.backend.outbox.take() {
            outbox.close();
        }
        drop(self.hand_over_place(true, cx)); // Nobody is left to hear of an error.
        let (connect, state_dir, old) = (self.backend.connect.clone(), self.state_dir.clone(), cx.entity());
        // Not at once, because this view is still at work.
        window.defer(cx, move |window, cx| {
            let next = window.replace_root(cx, |window, cx| Self::with(connect, state_dir, window, cx));
            next.update(cx, |next, cx| {
                old.update(cx, |old, _| {
                    // The thread that writes still has work for the old folder. Whichever view is the last waits for it.
                    mem::swap(&mut old.state_writer, &mut next.state_writer);
                    next.unwritten_trust = old.unwritten_trust.clone();
                    next.keep_frame_of(old);
                });
                match after {
                    Next::Folder(folder) => next.open_after_writes(folder, None, window, cx),
                    Next::Project(made) => next.open_made(made, window, cx),
                    Next::Home => {
                        let lost = "The next start will open the closed folder again, because this could not be kept";
                        next.keep(lost, |state_dir| place::note_closed(state_dir, true), cx);
                        next.go_home(window, cx);
                    }
                }
            });
        });
    }

    /// Waits until everything so far is on the disk, but like a window that closes, not longer than `LAST_WRITES`.
    fn written(&self, cx: &App) -> impl Future<Output = ()> + use<> {
        let written = self.state_writer.run(|_| ()); // It does one thing after the other.
        future::select(written, cx.background_executor().timer(LAST_WRITES)).map(drop)
    }

    /// Opens a folder in a window without one, once everything about the folder before is on the disk: then the list has that one,
    /// and it comes back as it was left, also with the answer about trust. Until then the window says what it is doing, and hears the user.
    /// `file` comes to the front after that.
    pub(crate) fn open_after_writes(
        &mut self,
        folder: String,
        file: Option<OpenFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_home(window, cx);
        self.opens_new = false;
        self.place.looking_for = Some(folder.clone());
        cx.notify();
        let written = self.written(cx);
        cx.spawn_in(window, async move |workspace, cx| {
            written.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                // Otherwise the user has chosen another one meanwhile.
                if workspace.place.looking_for.take_if(|wanted| *wanted == folder).is_some() {
                    workspace.open_at(Path::new(&folder), file, window, cx);
                }
            });
        })
        .detach();
    }
}
