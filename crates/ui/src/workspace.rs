//! The open folder and everything that belongs to it: its documents, how they are opened, saved and closed, and what happens when
//! another program changes a file.
//!
//! The other files add to the same [`Workspace`]: `backend` talks to the second process, `tree` shows the files, `tabs` the
//! documents, and `notice` what the user has to know or decide. What language servers know is in `problems`, `completion`,
//! `definition` and `rename`.
//!
//! The rule behind this file: what a file holds is known only from reading it. News of a change just makes the backend read it again.
//! So news may be late, repeated or wrong for a moment, and nothing on the screen flickers.

use crate::backend::{Asked, Backend};
use crate::branches::Branches;
use crate::breakpoints::{BreakpointsChanged, Closed};
use crate::changes::Changes;
use crate::commit::{Commit, kept_message};
use crate::completion::Wishes;
use crate::debug_panel::DebugPanel;
use crate::debugger::Debugger;
use crate::document::{Conflict, Document, Store, explain, name_of};
use crate::documentation::Asking;
use crate::editor::{Edited, Editor, Refused, Typed};
use crate::environments::Environments;
use crate::evaluate::Expressions;
use crate::find::Find;
use crate::folders::{Next, Recent};
use crate::git::{Git, Job, Work};
use crate::go_to::{Files, Picking};
use crate::highlight::Language;
use crate::history::History;
use crate::keys::{CloseTab, NewFile, NewTerminal, Save, ShowFixes};
use crate::new_project::NewProject;
use crate::notice::show_questions;
use crate::output::Output;
use crate::paused::Paused;
use crate::place::Place;
use crate::popup::Popup;
use crate::problems::Problems;
use crate::rename::LastRename;
use crate::search::SearchPanel;
use crate::staging::Difference;
use crate::state_file::StateWriter;
use crate::tabs::TabsInView;
use crate::terminal_panel::{Ending, TerminalPanel};
use crate::test_panel::TestPanel;
use crate::text_size::set_text_size;
use crate::theme::{self, choose, set_appearance};
use crate::tools::Tools;
use crate::tree::Tree;
use crate::trust::{self, Unwritten};
use crate::{Link, real_folder, state_file, wrap};
use futures::channel::oneshot;
use gpui::{
    App, Context, Entity, EntityId, FocusHandle, PathPromptOptions, Pixels, PromptLevel, ScrollHandle, Subscription,
    Task, Window, prelude::*,
};
use protocol::{Failure, Request, Response, Snapshot, Stamp, ToBackend};
use std::time::{Duration, Instant};
use std::{collections::BTreeMap, io, mem, path::Path, path::PathBuf, rc::Rc};
use text::{Buffer, Match, Point, Twins};

/// The backend gets a new text once nothing was typed for this long.
const SYNC_DELAY: Duration = Duration::from_millis(50);

/// How often to look whether a journal has failed, and what has changed that the next start should bring back.
pub(crate) const LOOK_INTERVAL: Duration = Duration::from_secs(2);

/// After this time, the user is told that a save takes long.
pub(crate) const LONG_SAVE: Duration = Duration::from_secs(1);

/// How long the window waits at its end for the journals and the state folder. A sleeping drive is mostly awake by then. The window may
/// stay on the screen that long. Any longer would look like a hang.
pub(crate) const LAST_WRITES: Duration = Duration::from_secs(5);

/// The view that fills the window.
pub struct Workspace {
    pub(crate) backend: Backend,
    /// Has the keyboard while there is neither a document nor a panel, so that all shortcuts of the window still work.
    pub(crate) focus: FocusHandle,
    /// Has the keyboard after something has gone in which the user may be typing, until they choose another place. What is typed goes
    /// nowhere, and all shortcuts work.
    pub(crate) aside: FocusHandle,
    pub(crate) state_dir: PathBuf,
    pub(crate) state_writer: StateWriter,
    pub(crate) place: Place,
    /// `None` until a folder is open. Without one there are no documents.
    pub(crate) store: Option<Rc<Store>>,
    /// Whether the user trusts the open folder, or `None` if they have not said it.
    pub(crate) trusted: Option<bool>,
    pub(crate) unwritten_trust: Unwritten,
    /// Writes a "no" that the disk does not have before the window closes.
    pub(crate) keeping_no: Option<Task<()>>,
    /// Whether the next folder is a project that was just made. Whatever the disk says about trust is then about another folder.
    pub(crate) opens_new: bool,
    pub(crate) tree: Tree,
    /// The view in front and its file, once the backend was asked how to indent that. `None` has it asked again.
    pub(crate) indented: Option<(EntityId, String)>,
    pub(crate) problems: Problems,
    pub(crate) git: Git,
    pub(crate) changes: Changes,
    pub(crate) history: History,
    pub(crate) commit: Commit,
    /// Shown instead of the problems, as long as it is there.
    pub(crate) output: Option<Output>,
    /// The breakpoints of files without a tab, by path.
    pub(crate) closed_breakpoints: BTreeMap<String, Closed>,
    pub(crate) debugger: Debugger,
    pub(crate) paused: Paused,
    pub(crate) debug_panel: DebugPanel,
    pub(crate) expressions: Expressions,
    pub(crate) test_panel: TestPanel,
    pub(crate) search_panel: SearchPanel,
    pub(crate) terminals: TerminalPanel,
    /// How high the user wants the place for panels below the text. In a small window it is lower.
    pub(crate) lower_height: Pixels,
    /// One for each open document, in the order of the tabs.
    pub(crate) editors: Vec<Entity<Editor>>,
    /// The tab in front, as an index into `editors`. One past the end is the view of differences, or nothing if there is none.
    pub(crate) active: usize,
    pub(crate) difference: Option<Difference>,
    /// The file that the user asked for last and where to go in it, as long as they have done nothing else since. See
    /// [`Workspace::open_file`].
    pub(crate) wanted: Option<(String, Option<Goal>)>,
    /// Counts what the user did, see [`Workspace::user_acted`].
    pub(crate) acts: u64,
    pub(crate) tabs_scroll: ScrollHandle,
    pub(crate) notices_scroll: ScrollHandle,
    pub(crate) tabs_in_view: TabsInView,
    /// The small window at the caret.
    pub(crate) popup: Option<Popup>,
    pub(crate) asking: Asking,
    /// Whether the mouse is over this window. The tests have no real mouse, so they say it themselves.
    pub mouse_is_here: fn(&Window) -> bool,
    pub(crate) find: Find,
    pub(crate) wishes: Wishes,
    /// The files and places from which the user went to a definition. The last one is the newest.
    pub(crate) way_back: Vec<(String, usize)>,
    /// What a rename or a fix is doing, such as `Renaming area`, until all texts are changed.
    pub(crate) renaming: Option<String>,
    /// What the last change of several texts was: a rename or a fix.
    pub(crate) last_change: &'static str,
    /// The documents that were closed meanwhile. The server may have known what the user typed there.
    pub(crate) closed_while_renaming: Vec<Entity<Editor>>,
    /// The documents that a rename or a fix changed, until they are saved.
    pub(crate) renamed: Vec<EntityId>,
    /// All documents that the last one changed.
    pub(crate) last_rename: Vec<LastRename>,
    /// How often Shift or a key like it was pressed since the mouse was last used, see [`Workspace::shift_twice`].
    pub(crate) presses: u8,
    pub(crate) files: Files,
    /// The box for going to a file or a line, or for choosing tools or a branch.
    pub(crate) picking: Option<Picking>,
    /// The list of folders on Home, as long as that is shown. A box can be open above it.
    pub(crate) home: Option<Picking>,
    pub(crate) new_project: Option<NewProject>,
    pub(crate) environments: Environments,
    pub(crate) branches: Branches,
    /// What went wrong and was not dismissed yet.
    pub(crate) messages: Vec<String>,
    pub(crate) tools: Tools,
    /// Sends the newest texts to the backend after a short pause.
    sync: Task<()>,
    listening: Task<()>,
    /// The tabs to close as soon as they are saved.
    closing: Vec<EntityId>,
    /// Whether to close the window as soon as everything is saved.
    pub(crate) quitting: bool,
    /// A question about closing the window can be replaced without an answer.
    quit_question: std::rc::Weak<()>,
    /// Starting to close the window revokes even a poll that already started checking a slow path.
    pub(crate) accepting: std::sync::Arc<()>,
    /// What takes the place of the open folder as soon as the user lets go of that, see `folders.rs`. Without it, the window closes then.
    pub(crate) next: Option<Next>,
    /// The folders in the list of those that were opened lately, or `None` until they were read.
    pub(crate) recent: Option<Vec<Recent>>,
    /// Looks at the folder that the user chose last. A new choice takes its place, so an older one that answers late changes nothing.
    pub(crate) looking_at: Task<()>,
    /// The name of that folder in a window without one, so that Home can say what it waits for.
    pub(crate) opening: Option<String>,
    /// Hears of every key, and of the end of this view. One that has left its folder for another one hears no more: see `folders.rs`.
    pub(crate) hears: Vec<Subscription>,
}

/// Where to go in a document. Whoever names the place may know another text, so it may not be there.
#[derive(Clone)]
pub(crate) enum Goal {
    Point(Point),
    /// The same, and then what can be done about the problem there.
    Problem(Point),
    /// A line of the Search panel, wherever it is by now.
    Found(Match, Twins),
    Offset(usize),
    /// As the status bar shows it: both count from one, and a column is a character.
    Shown {
        line: usize,
        column: usize,
    },
}

/// Opening.
impl Workspace {
    /// Makes an empty window. `connect` starts a backend, and `state_dir` is where to keep what must survive a crash.
    pub fn new(
        connect: impl Fn() -> io::Result<Link> + 'static,
        state_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        choose(state_file::read(&state_dir, theme::FILE).unwrap_or_default(), cx);
        cx.set_global::<wrap::Chosen>(state_file::read(&state_dir, wrap::FILE).unwrap_or_default());
        let workspace = Self::with(Rc::new(connect), state_dir, window, cx);
        set_text_size(workspace.place.text_size(), cx);
        workspace
    }

    /// The same, for a window that had another folder before.
    pub(crate) fn with(
        connect: Rc<dyn Fn() -> io::Result<Link>>,
        state_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        show_questions(cx.weak_entity(), cx);
        // Such as after the Enter key on a button that then goes away. GPUI calls this at the end of a drawing, and plans no other
        // one if the focus changes right here. What is typed would then go nowhere, so this asks for another one. The focus itself
        // cannot wait for that, because GPUI may be drawing just now to find out where to send a key.
        cx.on_focus_lost(window, |workspace, window, cx| {
            workspace.focus_document(window, cx);
            cx.defer_in(window, |_, window, _| window.refresh());
        })
        .detach();
        // This comes before the key does anything. So Enter in the tree first ends the old wish, and then makes a new one.
        let workspace = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, _, cx| {
            if event.keystroke.is_modifier_key() {
                return; // Such as Ctrl, held for a click and then let go.
            }
            let _ = workspace.update(cx, |workspace, cx| workspace.user_acted(cx));
        });
        set_appearance(window.appearance(), cx);
        // GPUI also calls this when the system starts or stops drawing the title bar, but does not draw the window again by itself.
        cx.observe_window_appearance(window, |_, window, cx| set_appearance(window.appearance(), cx)).detach();
        Self::keep_looking(window, cx);
        Self::watch_trust(window, cx);
        // Not every change is told by the backend, such as one on a disk in the network, or a commit in a submodule.
        cx.observe_window_activation(window, |workspace, window, cx| {
            if window.is_window_active() && workspace.store.is_some() {
                workspace.look_at_everything(cx);
            }
        })
        .detach();
        let place = Place::new(&state_dir, window);
        let (panel_width, lower_height) = place.panel_sizes();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        window.set_window_title("superedit"); // Until a folder is open.
        let end = cx.on_release(Self::finish);
        let workspace = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            workspace.update(cx, |workspace, cx| workspace.may_close(window, cx)).unwrap_or(true)
        });
        Self {
            backend: Backend::new(connect),
            focus,
            aside: cx.focus_handle(),
            state_writer: StateWriter::new(state_dir.clone()),
            state_dir,
            place,
            store: None,
            trusted: None,
            unwritten_trust: Unwritten::default(),
            keeping_no: None,
            opens_new: false,
            tree: Tree::new(panel_width, cx),
            indented: None,
            problems: Problems::new(cx),
            git: Git::default(),
            changes: Changes::new(cx),
            history: History::new(cx),
            commit: Commit::new("", cx),
            output: None,
            closed_breakpoints: BTreeMap::new(),
            debugger: Debugger::new(),
            paused: Paused::new(),
            debug_panel: DebugPanel::new(cx),
            expressions: Expressions::new(cx),
            test_panel: TestPanel::new(cx),
            search_panel: SearchPanel::new(cx),
            terminals: TerminalPanel::new(cx),
            lower_height,
            editors: Vec::new(),
            active: 0,
            difference: None,
            wanted: None,
            acts: 0,
            tabs_scroll: ScrollHandle::new(),
            notices_scroll: ScrollHandle::new(),
            tabs_in_view: TabsInView::default(),
            popup: None,
            asking: Asking::default(),
            mouse_is_here: Window::is_window_hovered,
            find: Find::new(cx),
            wishes: Wishes::default(),
            way_back: Vec::new(),
            renaming: None,
            last_change: "rename",
            closed_while_renaming: Vec::new(),
            renamed: Vec::new(),
            last_rename: Vec::new(),
            presses: 0,
            files: Files::default(),
            picking: None,
            home: None,
            new_project: None,
            environments: Environments::default(),
            branches: Branches::default(),
            messages: Vec::new(),
            tools: Tools::default(),
            sync: Task::ready(()),
            listening: Task::ready(()),
            closing: Vec::new(),
            quitting: false,
            quit_question: std::rc::Weak::new(),
            accepting: std::sync::Arc::new(()),
            next: None,
            recent: None,
            looking_at: Task::ready(()),
            opening: None,
            hears: vec![keys, end],
        }
    }

    /// Lets the user pick the folder to open, in a new window if `aside`.
    pub fn choose_folder(&mut self, aside: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_folder(window, cx, move |workspace, folder, window, cx| match folder {
            Ok(folder) => workspace.go_to_folder(folder, aside, window, cx),
            Err(problem) => workspace.tell(problem, cx),
        });
    }

    /// Lets the user pick a folder in the dialog of the system. `then` hears of it, or why there is no dialog, unless they pick none.
    pub(crate) fn pick_folder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<PathBuf, String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let options = PathPromptOptions { files: false, directories: true, multiple: false, prompt: None };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |workspace, cx| {
            let Ok(chosen) = chosen.await else { return };
            let picked = match chosen {
                Ok(paths) => paths.into_iter().flatten().next().map(Ok),
                Err(error) => Some(Err(format!("No folder can be chosen here: {error}"))),
            };
            let Some(picked) = picked else { return };
            let _ = workspace.update_in(cx, |workspace, window, cx| then(workspace, picked, window, cx));
        })
        .detach();
    }

    /// Opens a folder, given by its absolute path, as an earlier window left it, also with the text that was not saved there.
    pub fn open_folder(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.open_at(folder, None, window, cx);
    }

    pub(crate) fn open_at(
        &mut self,
        folder: &Path,
        file: Option<crate::running::OpenFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_folder(folder, window, cx);
        if self.store.is_none() {
            return self.go_home(window, cx);
        }
        self.bring_back(window, cx);
        if let Some(open) = &self.picking {
            // The user is choosing another folder meanwhile. What they type must not go into a tab that comes back, and Enter must not
            // answer a question. The button "Trust…" stays for that.
            self.wanted = None;
            window.focus(&open.view.read(cx).field.read(cx).focus.clone(), cx);
        } else if self.new_project.is_some() {
            self.wanted = None;
            self.focus_document(window, cx); // To the box.
        } else if self.trusted.is_none() {
            self.ask_for_trust(window, cx);
        }
        self.listening = self.listen(file, window, cx);
    }

    /// Opens a folder with nothing but unsaved text, and without asking whether the user trusts it.
    pub(crate) fn show_folder(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) {
        // Journals and trust are found by this name too.
        let Some(folder) = self.in_unicode(real_folder(folder), cx) else { return };
        self.leave_home(window, cx);
        self.tree.root = folder.clone();
        self.place.looking_for = None;
        self.commit = Commit::new(&kept_message(&self.state_dir, &folder), cx);
        self.program_is_over("", cx);
        self.debugger = Debugger::new();
        let store = Rc::new(Store::new(&self.state_dir, folder.clone()));
        self.store = Some(store.clone());
        window.set_window_title(&self.window_title());
        self.show_tree(window, cx);
        self.recover(store, window, cx);

        if mem::take(&mut self.opens_new) {
            self.trusted = None;
            let lost = "An answer about an earlier folder at this place could not be taken back";
            self.keep(lost, move |state_dir| state_file::forget_folder(state_dir, trust::FILE, &folder), cx);
        } else {
            self.trusted = self.unwritten_trust.or_remembered(&self.state_dir, &folder);
        }
        self.recall_environments(cx);
        self.recall_arguments(cx);
        self.start_backend(window, cx);
    }

    fn recover(&mut self, store: Rc<Store>, window: &mut Window, cx: &mut Context<Self>) {
        match store.recover() {
            Ok(found) => {
                for (mut document, journal) in found.documents {
                    let path = document.path.take_if(|path| self.position(path, cx).is_some());
                    if let Some(path) = &path {
                        // Two windows had this file open.
                        document.stamp = None;
                        self.tell(format!("{path} was open twice. One of its unsaved texts is now a new document"), cx);
                    }
                    let language = path.as_deref().and_then(Language::of);
                    let mut document = Document::recovered(document, journal, store.clone());
                    if path.is_some() {
                        document.restart_journal(); // The old one still names the file.
                    }
                    self.add(document, language, window, cx);
                }
                for path in found.damaged {
                    let path = path.display();
                    self.tell(
                        format!("Some unsaved text of an earlier crash is damaged. What is left is in {path}"),
                        cx,
                    );
                }
            }
            Err(error) => self.tell(format!("Unsaved text of an earlier crash could not be looked for: {error}"), cx),
        }
    }

    pub(crate) fn ask_for_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = "Do you trust this folder?";
        let detail = format!(
            "If you do, terminals, language servers, Git, debuggers, tests and programs can run code from it. \
            superedit then also keeps private copies of its files for 30 days, except of those that Git ignores. \
            Otherwise all this is off, and you can still read, edit and save files.\n\n{}",
            self.tree.root
        );
        self.ask_user(question, &detail, &["Do not trust", "Trust"], window, cx, |workspace, answer, window, cx| {
            let wants_terminal = mem::take(&mut workspace.terminals.is_wanted);
            let trusted = match answer {
                0 => false,
                1 => true,
                _ => return,
            };
            workspace.set_trust(trusted, cx);
            workspace.tell_folder(cx);
            if trusted && wants_terminal {
                workspace.new_terminal(&NewTerminal, window, cx);
            }
        });
    }

    /// Must be called for every key, click, typed text and question. Whatever the user waited for, they have gone on.
    pub(crate) fn user_acted(&mut self, cx: &mut Context<Self>) {
        self.acts += 1;
        self.wanted = None;
        if self.is_home() && self.place.looking_for.take().is_some() {
            cx.notify(); // The last folder comes too late now, and Home must not say any more that it opens.
        }
    }

    /// Shows the document of a file, and opens it if needed. The caret goes to `place`, or stays where it is.
    ///
    /// The user may go on before the file is there. What they type then must not go into it. So it gets the front and the keyboard
    /// only if there was no key, no click, no typed text, no question and no other call of this function since. Dragging the edge of
    /// the panel or of the window is not a click here. Otherwise the file gets a tab behind the others, and nothing else changes.
    ///
    /// Everything that opens a file for the user must call this, and needs no check of its own for the time after the call. But if
    /// it has to wait before the call, such as for a language server to find a definition, it must check that the user still waits, see
    /// [`Self::is_waiting`].
    pub(crate) fn open_file(&mut self, path: String, place: Option<Goal>, window: &mut Window, cx: &mut Context<Self>) {
        if self.reserved(&path) || self.is_moving(&path) && self.position(&path, cx).is_none() {
            return self.tell(self.wait_for_move(), cx);
        }
        self.place.stop_waiting_for(&path);
        self.wanted = Some((path.clone(), place.clone()));
        let Some(index) = self.position(&path, cx) else {
            return self.read_for_tab(path, cx);
        };
        self.keep_open(index);
        self.activate(index, window, cx);
        if let Some(place) = place {
            let is_problem = matches!(place, Goal::Problem(_));
            self.editors[index].update(cx, |editor, cx| editor.go_to_place(place, cx));
            self.step_arrived(cx);
            if is_problem {
                self.show_fixes(&ShowFixes, window, cx);
            }
        }
    }

    /// The user asked for this file again while a save was about to close its tab.
    pub(crate) fn keep_open(&mut self, index: usize) {
        let id = self.editors[index].entity_id();
        self.closing.retain(|closing| *closing != id);
    }

    /// Opens a tab for a file that was just read, and shows it if the user still waits for it.
    pub(crate) fn show_file(
        &mut self,
        path: String,
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let point = self.backend.requested_carets.remove(&path);
        let (text, stamp, is_whole) = match result {
            Ok(Response::File { text, stamp, .. }) => (text, stamp, true),
            Ok(Response::Start { text, stamp }) => (text, stamp, false),
            Err(failure) => {
                self.forget_recent(&path);
                return self.tell(format!("{path} cannot be opened: {}", explain(failure)), cx);
            }
            Ok(_) => return,
        };
        // A new document that was saved there has a tab already.
        if self.position(&path, cx).is_none() {
            let editor = self.add_file(path.clone(), &text, stamp, is_whole, window, cx);
            if let Some(point) = point {
                editor.update(cx, |editor, cx| editor.go_to_place(Goal::Point(point), cx));
            }
            self.sync_now(cx);
            if path.ends_with(".rs")
                && self
                    .debugger
                    .tests
                    .as_ref()
                    .is_some_and(|run| run.command.is_some() && run.runner == protocol::TestRunner::Cargo)
            {
                self.match_rust_tests(Some(&path), cx);
            }
        }
        if let Some((_, place)) = self.wanted.take_if(|(wanted, _)| *wanted == path) {
            self.open_file(path, place, window, cx);
        }
    }

    /// Adds a tab for a file that was just read, behind the others. If `is_whole` is false, `text` is only its start.
    pub(crate) fn add_file(
        &mut self,
        path: String,
        text: &str,
        stamp: Stamp,
        is_whole: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Editor> {
        let store = self.store.clone().expect("files are read only in an open folder");
        let editor = self.add_behind(Document::opened(path, text, stamp, is_whole, store), None, window, cx);
        // News of a change since then may have come before the tab was there.
        self.look(&editor, cx);
        editor
    }

    pub(crate) fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.add_untitled("", None, window, cx);
    }

    /// Opens a tab for a new document with this text.
    pub(crate) fn add_untitled(
        &mut self,
        text: &str,
        language: Option<Language>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.store.clone() else { return };
        let buffer = Buffer::new(text).expect("no text of the program itself is too large");
        self.add(Document::untitled(buffer, store), language, window, cx);
    }

    /// Adds a tab and shows it. The language is that of the file, unless there is none.
    fn add(&mut self, document: Document, language: Option<Language>, window: &mut Window, cx: &mut Context<Self>) {
        self.add_behind(document, language, window, cx);
        self.activate(self.editors.len() - 1, window, cx);
    }

    /// Adds a tab, and leaves the front and the keyboard as they are. Only the first tab is in front at once.
    pub(crate) fn add_behind(
        &mut self,
        document: Document,
        language: Option<Language>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Editor> {
        let language = document.path().map_or(language, Language::of);
        if let Some(path) = document.path().filter(|_| !document.is_new) {
            self.read_for_tests(path, document.disk_stamp(), cx);
        }
        let breakpoints = self.take_breakpoints(&document);
        let editor = cx.new(|cx| Editor::new(document, language, cx));
        editor.update(cx, |editor, _| editor.breakpoints = breakpoints);
        cx.subscribe(&editor, |workspace, editor, Edited(change), cx| {
            workspace.keep_way_back(editor.read(cx), &change.edits);
            workspace.keep_place_of_uses(&editor, &change.edits);
            workspace.look_for_return(&editor, cx);
            workspace.look_at_edit(&editor, cx);
            workspace.search_saw_edit(&editor, cx);
            // If the document only follows its file, there is still nothing to lose.
            if editor.read(cx).document.is_unsaved() {
                workspace.stop_closing();
                workspace.user_acted(cx); // Input methods write without a key.
            } else {
                workspace.git_changed(cx);
            }
            workspace.look_at_compared(cx);
            workspace.sync_later(cx);
        })
        .detach();
        cx.subscribe_in(&editor, window, |workspace, editor, typed: &Typed, window, cx| {
            workspace.typed(editor, *typed, window, cx);
        })
        .detach();
        cx.subscribe(&editor, |workspace, editor, _: &Refused, cx| {
            let reason =
                editor.read(cx).document.read_only().map(|reason| format!("This cannot be changed: {reason}."));
            if let Some((spot, reason)) = workspace.spot(cx).zip(reason) {
                workspace.note(spot, reason, cx);
            }
        })
        .detach();
        cx.subscribe(&editor, |workspace, editor, _: &BreakpointsChanged, cx| workspace.send_breakpoints(&editor, cx))
            .detach();
        self.mark_problems(&editor, None, cx);
        self.mark_paused_line(&editor, cx);
        self.compare_with_start(&editor, cx);
        if !editor.read(cx).document.is_unsaved() {
            self.look_at_edit(&editor, cx); // The tab can be renamed before its first edit.
        }
        self.active += usize::from(self.difference_in_front().is_some()); // It stays behind all documents.
        self.editors.push(editor.clone());
        cx.notify();
        editor
    }

    /// Returns a path as text, or tells the user why that is not possible.
    pub(crate) fn in_unicode(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Option<String> {
        let shown = path.display().to_string();
        let path = path.into_os_string().into_string();
        if path.is_err() {
            self.tell(format!("{shown}: a name that is not valid Unicode cannot be used"), cx);
        }
        path.ok()
    }

    /// Shows a message until the user dismisses it.
    pub(crate) fn tell(&mut self, message: String, cx: &mut Context<Self>) {
        if !self.messages.contains(&message) {
            self.messages.push(message);
        }
        cx.notify();
    }
}

/// Knowing about the documents.
impl Workspace {
    /// The editor in front, or `None` if no document is open.
    pub fn editor(&self) -> Option<&Entity<Editor>> {
        self.editors.get(self.active)
    }

    /// The editors of all open documents, in the order of the tabs.
    pub fn editors(&self) -> &[Entity<Editor>] {
        &self.editors
    }

    /// The tab of a file, if it is open.
    pub(crate) fn position(&self, path: &str, cx: &App) -> Option<usize> {
        self.editors.iter().position(|editor| editor.read(cx).document.path() == Some(path))
    }

    /// Finds an open document. An answer for one that was closed in the meantime must be dropped.
    pub(crate) fn find(&self, id: EntityId) -> Option<Entity<Editor>> {
        self.editors.iter().find(|editor| editor.entity_id() == id).cloned()
    }

    /// Whether everything that is to be seen has arrived. Without a backend, no files will.
    pub(crate) fn is_complete(&self, cx: &App) -> bool {
        let is_listed = self.tree.is_listed() || self.backend.outbox.is_none();
        is_listed && self.editor().is_none_or(|editor| editor.read(cx).is_coloured())
    }

    fn unsaved(&self, cx: &Context<Self>) -> Vec<Entity<Editor>> {
        self.editors.iter().filter(|editor| editor.read(cx).document.is_unsaved()).cloned().collect()
    }
}

/// Keeping the text safe.
impl Workspace {
    fn sync_later(&mut self, cx: &mut Context<Self>) {
        self.sync = cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(SYNC_DELAY).await;
            let _ = workspace.update(cx, |workspace, cx| workspace.sync_now(cx));
        });
    }

    /// Sends each text that the backend does not have yet. Requests that depend on a text must come after this. The start of a large file is
    /// not sent: where it is cut off, language servers would find problems that the file does not have.
    pub(crate) fn sync_now(&mut self, cx: &mut Context<Self>) {
        let Some(outbox) = &self.backend.outbox else { return };
        for editor in &self.editors {
            editor.update(cx, |editor, _| {
                let document = &mut editor.document;
                let version = document.version();
                if let Some(path) = document.path()
                    && document.read_only().is_none()
                    && document.synced != Some(version)
                {
                    outbox.push(ToBackend::Sync(Snapshot { path: path.into(), version, text: document.text() }));
                    document.synced = Some(version);
                }
            });
        }
    }

    /// Writes to the state folder behind the scenes. If that fails, the user is told what it means for them, `lost`, and the reason.
    pub(crate) fn keep(
        &self,
        lost: &'static str,
        write: impl FnOnce(&Path) -> io::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.tell_if_lost(lost, self.state_writer.run(write), cx);
    }

    pub(crate) fn tell_if_lost(
        &self,
        lost: &'static str,
        written: oneshot::Receiver<io::Result<()>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |workspace, cx| {
            if let Ok(Err(error)) = written.await {
                let _ = workspace.update(cx, |workspace, cx| workspace.tell(format!("{lost}: {error}"), cx));
            }
        })
        .detach();
    }

    /// Looks at the journals from now on, until the window is closed. A thread of its own writes them, so this is how the user hears
    /// of what went wrong. What the next start should bring back is kept at the same times.
    fn keep_looking(window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |workspace, cx| {
            let look = |workspace: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                workspace.look_at_journals(cx);
                workspace.keep_place(window, cx);
            };
            while workspace.update_in(cx, look).is_ok() {
                cx.background_executor().timer(LOOK_INTERVAL).await;
            }
        })
        .detach();
    }

    /// Ends what does not end by itself when the window is closed. GPUI calls this however the program ends, also when macOS then ends
    /// the process at once.
    fn finish(&mut self, cx: &mut App) {
        // First, so that the backend can end while this waits for the disk.
        if let Some(outbox) = self.backend.outbox.take() {
            outbox.close();
        }
        drop(self.hand_over_place(true, cx)); // There is no window left to tell the user of an error.
        let end = Instant::now() + LAST_WRITES;
        let patience = || end.saturating_duration_since(Instant::now());
        if let Some(store) = &self.store {
            for editor in &self.editors {
                // Once nothing waits, there is room for any text, also for one that was left out before.
                store.journals.wait(patience());
                editor.update(cx, |editor, _| editor.document.look_at_journal());
            }
            store.journals.finish(patience());
        }
        self.state_writer.finish(patience());
    }

    fn look_at_journals(&mut self, cx: &mut Context<Self>) {
        for editor in &self.editors {
            if editor.update(cx, |editor, _| editor.document.look_at_journal()) {
                cx.notify();
            }
        }
    }
}

/// Saving.
impl Workspace {
    pub(crate) fn save_active(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor().cloned().or_else(|| self.compared_to_save(cx)) {
            self.save(&editor, window, cx);
        }
    }

    /// Saves a document, after asking the user for whatever is missing.
    pub(crate) fn save(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let document = &editor.read(cx).document;
        if document.choosing_place {
            return; // The answer to the dialog saves it.
        }
        if let Some(conflict) = document.conflict() {
            return self.ask_about_conflict(editor, conflict.clone(), window, cx);
        }
        if document.path().is_none() {
            return self.ask_for_path(editor, window, cx);
        }
        if !document.is_unsaved() {
            return self.go_on_closing(editor, window, cx);
        }
        self.sync_now(cx);
        let now = cx.background_executor().now();
        if let Some(request) = editor.update(cx, |editor, _| editor.document.start_save(now)) {
            self.send_save(editor, request, cx);
        }
    }

    pub(crate) fn send_save(&mut self, editor: &Entity<Editor>, request: Request, cx: &mut Context<Self>) {
        let path = editor.read(cx).document.path().expect("only documents with a path are saved");
        if self.is_moving(path) {
            return;
        }
        self.ask(request, Asked::Save { id: editor.entity_id(), path: path.into() }, cx);
        cx.notify(); // What was said about the last save is over.
        cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(LONG_SAVE).await;
            let _ = workspace.update(cx, |_, cx| cx.notify()); // If it is still under way, a line says so from now on.
        })
        .detach();
    }

    pub(crate) fn save_was_answered(
        &mut self,
        editor: &Entity<Editor>,
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_new = editor.read(cx).document.is_new;
        let before = editor.read(cx).document.disk_stamp();
        let now = cx.background_executor().now();
        let next = editor.update(cx, |editor, cx| {
            cx.notify();
            let saved = match result {
                Ok(Response::Saved { version, stamp }) => Some((version, stamp)),
                _ => None,
            };
            editor.document.end_save(saved, now)
        });
        // After a conflict, the user will be asked about what is there now.
        if editor.read(cx).document.outdated || result == Err(Failure::Conflict) {
            self.look(editor, cx);
        }
        match result {
            Err(failure) => {
                self.stop_closing();
                if failure != Failure::Conflict {
                    editor.update(cx, |editor, _| editor.document.save_error = Some(explain(failure)));
                }
                let name = name_of(editor.read(cx).document.path()).to_owned();
                self.give_up_starting(&name, cx);
            }
            Ok(_) => {
                self.git_changed(cx);
                self.look_at_compared(cx);
                let document = &editor.read(cx).document;
                if let Some(path) = document.path().map(String::from) {
                    // Saving identical bytes does not write the file, so there will be no echo of our own.
                    if before != document.disk_stamp() {
                        self.look_at_tests(&path, document.disk_stamp(), cx);
                    }
                    if was_new {
                        self.closed_breakpoints.remove(&path); // This text has replaced the one that had them.
                        self.send_breakpoints(editor, cx);
                    }
                }
                // A save that began before a rename has not written the new name.
                if !editor.read(cx).document.is_unsaved() {
                    self.renamed.retain(|id| *id != editor.entity_id());
                }
                match next {
                    Some(request) => self.send_save(editor, request, cx),
                    None => self.go_on_closing(editor, window, cx),
                }
                self.go_on_starting(window, cx);
            }
        }
    }

    /// Makes a document a new one, which belongs to no file. What is known about its file stays with the file, as when a tab closes.
    fn forget_place(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        // Save As keeps the old file, but this editor's history now belongs to another path.
        if let Some(path) = editor.read(cx).document.path() {
            self.forget_test_line(path);
            if let Some(tests) = &mut self.debugger.tests {
                tests.node_states.remove(&editor.entity_id());
            }
        }
        self.keep_breakpoints(editor, cx);
        self.leave_file(editor, window, cx);
        editor.update(cx, |editor, _| {
            editor.forget_problems();
            editor.document.forget_place();
        });
        self.mark_paused_line(editor, cx);
        cx.notify();
    }

    /// Lets the user choose where a document goes, and saves it there. If there is a file already, that is a conflict. Until the user
    /// has chosen, the document stays as it is.
    pub(crate) fn ask_for_path(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        if editor.read(cx).document.saving.is_some() {
            return; // Its answer must not be taken for one about another place.
        }
        if editor.update(cx, |editor, _| mem::replace(&mut editor.document.choosing_place, true)) {
            return; // The answer to the dialog that is open will do.
        }
        cx.notify(); // The line about a failed save says that the dialog is open.
        let name = editor.read(cx).document.path().map(|path| name_of(Some(path)));
        let chosen = cx.prompt_for_new_path(Path::new(&self.tree.root), name);
        let editor = editor.clone();
        cx.spawn_in(window, async move |workspace, cx| {
            let chosen = chosen.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                editor.update(cx, |editor, _| editor.document.choosing_place = false);
                cx.notify();
                let path = match chosen {
                    Ok(Ok(Some(path))) => {
                        let place =
                            path.parent().zip(path.file_name()).map(|(folder, name)| real_folder(folder).join(name));
                        workspace.in_unicode(place.unwrap_or(path), cx)
                    }
                    Ok(Err(error)) => {
                        workspace.tell(format!("No place for the file can be chosen here: {error}"), cx);
                        None
                    }
                    _ => None,
                };
                if workspace.find(editor.entity_id()).is_none() {
                    return; // The tab was closed in the meantime.
                }
                if editor.read(cx).document.read_only().is_some() {
                    return; // It has only the start of its file by now, and a save would pass that off as all of it.
                }
                match path {
                    Some(path) if editor.read(cx).document.path() == Some(&path) => workspace.save(&editor, window, cx),
                    Some(path) if workspace.reserved(&path) || workspace.is_moving(&path) => {
                        workspace.stop_closing();
                        workspace.tell(workspace.wait_for_move(), cx);
                    }
                    Some(path) if workspace.position(&path, cx).is_some() => {
                        workspace.stop_closing();
                        workspace.tell(format!("{path} is already open in another tab"), cx);
                    }
                    Some(path) => {
                        workspace.forget_place(&editor, window, cx);
                        workspace.place.stop_waiting_for(&path);
                        editor.update(cx, |editor, cx| editor.set_path(path, cx));
                        workspace.save(&editor, window, cx);
                    }
                    None => workspace.stop_closing(),
                }
            });
        })
        .detach();
    }

    pub(crate) fn ask_about_conflict(
        &mut self,
        editor: &Entity<Editor>,
        conflict: Conflict,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let question = editor.read(cx).document.describe(&conflict);
        let place = editor.read(cx).document.path().map(String::from);
        let editor = editor.clone();
        // While the window is closing, this can appear at any moment. So the harmless answer comes first.
        let (detail, answers) = match &conflict {
            Conflict::Changed(_) => (
                "Yours replaces the file. Theirs replaces your text here, and Undo brings it back.".into(),
                &["Cancel", "Compare", "Use theirs", "Save mine"][..],
            ),
            Conflict::Unreadable(Failure::Failed(reason)) => (
                format!("It may be gone. If you close the tab, its text is lost. {reason}"),
                &["Cancel", "Close the tab", "Save mine"][..],
            ),
            // The file is there, and a save would be refused.
            Conflict::Unreadable(failure) => (
                format!(
                    "Your text cannot be saved there, because {}. To keep your text, copy it into a new file. \
                    If you close the tab, it is lost.",
                    explain(failure.clone())
                ),
                &["Cancel", "Close the tab"][..],
            ),
        };
        self.ask_user(&question, &detail, answers, window, cx, move |workspace, answer, window, cx| {
            if editor.read(cx).document.path() != place.as_deref() {
                return workspace.stop_closing(); // The user has chosen another place meanwhile. It may have a file of its own.
            }
            let answer = answers.get(answer).copied();
            if answer == Some("Save mine") {
                return workspace.save_mine(&editor, &conflict, window, cx);
            }
            workspace.stop_closing();
            match answer {
                Some("Compare") => workspace.compare(&editor, window, cx),
                Some("Use theirs") => workspace.use_theirs(&editor, cx),
                Some("Close the tab") => workspace.close(&editor, window, cx),
                // It may be the wrong place, so the next save asks for another one.
                _ if editor.read(cx).document.is_new => workspace.forget_place(&editor, window, cx),
                _ => {}
            }
        });
    }

    /// Replaces the file with the text of its document, if it is still the one that the user has seen.
    pub(crate) fn save_mine(
        &mut self,
        editor: &Entity<Editor>,
        seen: &Conflict,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        editor.update(cx, |editor, _| editor.document.keep_mine(seen));
        cx.notify(); // It is not saved now if the user is choosing another place.
        self.save(editor, window, cx);
    }

    /// Replaces the text of a document with what is in its file.
    pub(crate) fn use_theirs(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        editor.update(cx, |editor, _| editor.document.give_up());
        self.look(editor, cx);
    }
}

/// Following changes by other programs.
impl Workspace {
    /// Something happened to a file, or to the folder that holds it.
    pub(crate) fn file_changed(&mut self, path: &str, stamp: Option<Stamp>, cx: &mut Context<Self>) {
        self.git_changed(cx);
        self.environment_file_changed(path, cx);
        self.folder_changed(path.into(), cx); // It may be another folder now, and nobody says so if that is empty.
        self.look_at_closed(path, cx);
        self.search_saw_change(path, stamp, cx);
        for editor in self.editors.clone() {
            let document = &editor.read(cx).document;
            let Some(own) = document.path() else { continue };
            let is_news = if own == path { !document.knows(stamp) } else { Path::new(own).starts_with(path) };
            if is_news {
                self.look(&editor, cx);
            }
        }
    }

    /// Has the file of a document read again, unless that must wait for another answer. Then it happens right after that.
    pub(crate) fn look(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let must_wait = editor.update(cx, |editor, _| {
            let document = &mut editor.document;
            document.outdated = document.saving.is_some()
                || document.reading
                || document.path().is_some_and(|path| self.is_moving(path));
            document.outdated
        });
        let path = editor.read(cx).document.path().map(String::from);
        if let Some(path) = path.filter(|_| !must_wait) {
            editor.update(cx, |editor, _| editor.document.reading = true);
            let saves = editor.read(cx).document.saves;
            let asked = Asked::Look { id: editor.entity_id(), path: path.clone(), saves };
            self.ask(Request::ReadFile { path }, asked, cx);
        }
    }

    /// Reads everything on the screen again, because changes may have been missed.
    pub(crate) fn look_at_everything(&mut self, cx: &mut Context<Self>) {
        self.git_changed(cx);
        self.list_folders(cx);
        self.forget_indentation(cx);
        for editor in self.editors.clone() {
            self.look(&editor, cx);
        }
    }
}

/// Closing.
impl Workspace {
    pub(crate) fn close_active(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor().cloned() {
            self.close_tab(&editor, window, cx);
        } else {
            self.close_difference(window, cx);
        }
    }

    /// Closes a tab, after asking what to do with unsaved text.
    pub(crate) fn close_tab(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let document = &editor.read(cx).document;
        let id = editor.entity_id();
        if !document.is_unsaved() {
            return self.close(editor, window, cx);
        }
        // Someone who saves and closes right away must not be asked. If it takes long, closing a second time asks.
        if self.is_being_saved(editor, cx) && !self.closing.contains(&id) {
            return self.closing.push(id);
        }
        self.stop_closing(); // A save that ends now must not close the tab under the question.
        let question = format!("Save the changes in {}?", name_of(document.path()));
        let is_saving = document.saving.is_some();
        let editor = editor.clone();
        self.ask_user(
            &question,
            what_is_lost(is_saving),
            SAVE_OR_DISCARD,
            window,
            cx,
            move |workspace, answer, window, cx| match answer {
                0 => {
                    workspace.closing.push(id);
                    workspace.save(&editor, window, cx);
                }
                1 => {
                    workspace.stop_closing();
                    workspace.close(&editor, window, cx);
                }
                _ => workspace.stop_closing(),
            },
        );
    }

    /// Closes a tab for good.
    ///
    /// This can happen long after the user has asked for it, when a save has ended. So the keyboard moves only if it was in the tab.
    /// Then it moves at once, because the next key can come before the next drawing.
    pub(crate) fn close(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.editors.iter().position(|open| open == editor) else { return };
        // The last save of the original tab still counts. A replacement tab or an unfinished reload breaks the trace.
        let document = &editor.read(cx).document;
        if let Some((original, _)) = self.debugger.tests.as_ref().and_then(|tests| tests.origin.as_ref())
            && (editor != original || document.reading || document.outdated)
            && let Some(path) = document.path()
        {
            self.forget_test_line(path);
        }
        self.leave_file(editor, window, cx);
        self.editors.remove(index);
        if self.renaming.is_some() {
            self.closed_while_renaming.push(editor.clone());
        }
        let had_keyboard =
            [&editor.read(cx).focus, &editor.read(cx).close_focus].iter().any(|focus| focus.is_focused(window));
        self.keep_breakpoints(editor, cx);
        editor.update(cx, |editor, _| {
            editor.document.discard();
            editor.reformatting = None;
        });
        if index < self.active || self.active == self.editors.len() {
            self.active = self.active.saturating_sub(1);
        }
        if had_keyboard {
            self.focus_document(window, cx);
        }
        self.go_on_starting(window, cx); // Nobody waits for its save any more.
        self.git_changed(cx); // About the one that is in front now.
        cx.notify();
    }

    /// Must be called before a document closes or loses its place. The backend forgets the file, and nothing is left to compare it with.
    pub(crate) fn leave_file(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        if editor.read(cx).document.is_unsaved() {
            self.search_saw_edit(editor, cx); // The list may have lines of this text, which nobody has any more.
        }
        let path = editor.read(cx).document.path().map(String::from);
        if path.as_ref().is_some_and(|path| self.is_compared(path)) {
            self.close_difference(window, cx);
        }
        self.tell_closed(path);
    }

    /// Lets the backend forget a document, if it has a path.
    pub(crate) fn tell_closed(&self, path: Option<String>) {
        if let (Some(path), Some(outbox)) = (path, &self.backend.outbox) {
            outbox.push(ToBackend::Close { path });
        }
    }

    /// Whether the text will soon be on disk without any more questions.
    pub(crate) fn is_being_saved(&self, editor: &Entity<Editor>, cx: &App) -> bool {
        self.backend.outbox.is_some() && editor.read(cx).document.is_being_saved()
    }

    /// The sender can still open another window until this one takes its request.
    pub(crate) fn may_take_requests(&self) -> bool {
        !self.quitting
            && self.keeping_no.is_none()
            && self.quit_question.upgrade().is_none()
            && !matches!(self.terminals.check, Some((Ending::Window, _)))
    }

    /// Keep this in the answer, so cancelling or replacing the question lets requests through again.
    pub(crate) fn hold_requests(&mut self) -> Rc<()> {
        let question = Rc::new(());
        self.quit_question = Rc::downgrade(&question);
        question
    }

    /// Says whether the window may close now. If not, the user is asked, and it closes later.
    pub(crate) fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.next = None; // An earlier wish for another folder, which the user gave up at one of the questions.
        self.may_leave(window, cx)
    }

    /// Says whether the open folder may go now, with the window or for another folder. If not, the user is asked, and it goes later:
    /// see [`Self::leave`].
    pub(crate) fn may_leave(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.accepting = std::sync::Arc::new(());
        self.note_window(window, cx);
        // A fetch may be lost: it can be done again.
        let remote = self.git.remote.as_ref().filter(|work| !matches!(work.job, Job::Fetch));
        let work = self.git.work.as_ref().or(remote);
        let removes_clone = work.is_some() && self.is_cloning();
        let (question, may_be) = match work.map(|work| &work.job) {
            Some(Job::Commit) => ("A commit is still running", "there may be no commit"),
            Some(Job::Switch(_)) => {
                ("Git is still switching to another branch", "only some files may be those of that branch")
            }
            Some(Job::Push) => ("A push is still running", "the remote may not have your commits"),
            Some(_) => ("A pull is still running", "only some files may be the new ones"),
            None if self.is_cloning() => ("A repository is still being cloned", "what was downloaded is removed"),
            None => {
                return self.keeps_no(window, cx)
                    && self.may_end(Ending::Window, window, cx)
                    && self.may_lose_texts(window, cx);
            }
        };
        let what = if self.next.is_some() { "folder" } else { "window" };
        self.stop_closing();
        let mut detail = format!("If the {what} closes now, Git and its hooks are stopped, and {may_be}.");
        if removes_clone {
            detail += " The repository that is being cloned is removed too.";
        }
        let keep = format!("Keep the {what} open");
        let hold = self.hold_requests();
        self.ask_user(question, &detail, &[&keep, "Close"], window, cx, move |workspace, answer, window, cx| {
            drop(hold);
            match answer {
                1 if !workspace.keeps_no(window, cx) => {}
                1 => workspace.end(Ending::Window, window, cx),
                _ => workspace.stop_closing(), // The user may have closed the window again meanwhile.
            }
        });
        false
    }

    /// The same, when nothing else is in the way than texts that are not saved. This question is the last one. So nobody can lose a text that
    /// changes while something else is asked.
    pub(crate) fn may_lose_texts(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let unsaved = self.unsaved(cx);
        if unsaved.is_empty() {
            return true;
        }
        // As for a single tab.
        if unsaved.iter().all(|editor| self.is_being_saved(editor, cx)) && !self.quitting {
            self.quitting = true;
            self.stop_switch(cx);
            return false;
        }
        self.stop_closing();
        let question = match unsaved.as_slice() {
            [only] => format!("Save the changes in {}?", name_of(only.read(cx).document.path())),
            _ => format!("Save the changes in {} files?", unsaved.len()),
        };
        let detail = what_is_lost(unsaved.iter().any(|editor| editor.read(cx).document.saving.is_some()));
        let checked = self.shells_in(Ending::Window);
        let hold = self.hold_requests();
        self.ask_user(&question, detail, SAVE_OR_DISCARD, window, cx, move |workspace, answer, window, cx| {
            drop(hold);
            match answer {
                0 | 1 if workspace.has_new_shell(Ending::Window, &checked) => {
                    workspace.end(Ending::Window, window, cx);
                }
                0 => {
                    workspace.quitting = true;
                    workspace.save_and_quit(window, cx);
                }
                // The user has tried to close again. Ask about the texts last, once it is known what runs.
                1 if workspace.terminals.check.is_some() => {}
                1 if workspace.unsaved(cx).iter().all(|editor| unsaved.contains(editor)) => {
                    for editor in unsaved {
                        editor.update(cx, |editor, _| editor.document.discard());
                    }
                    workspace.leave(window, cx);
                }
                // Another text is only here by now, because its file has gone. The question was not about that one.
                1 => {
                    workspace.quitting = true;
                    workspace.may_lose_texts(window, cx);
                }
                _ => workspace.stop_closing(),
            }
        });
        false
    }

    /// Saves one document after the other, because each may have a question for the user. Then it closes the window.
    fn save_and_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.unsaved(cx).first() {
            self.stop_switch(cx);
            self.save(editor, window, cx);
        } else if self.terminals.check.is_none() {
            self.leave(window, cx);
        }
    }

    /// What is saved before the window closes waits for a switch or a pull, and it may hang. The user has just said that it can be stopped.
    fn stop_switch(&mut self, cx: &mut Context<Self>) {
        if matches!(self.git.work, Some(Work { job: Job::Switch(_), .. })) {
            self.stop_git(false, cx);
        }
        if matches!(self.git.remote, Some(Work { job: Job::Pull, .. })) {
            self.stop_git(true, cx);
        }
    }

    /// Closes what was waiting for a document to be saved, which it is now.
    fn go_on_closing(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing.contains(&editor.entity_id()) {
            self.close(editor, window, cx);
        }
        if self.quitting {
            self.save_and_quit(window, cx);
        }
    }

    /// Any edit, any failure, a commit, any other answer and a new question about closing end a pending close. Otherwise a later save
    /// would close something, or would save a text that was not meant to be saved.
    pub(crate) fn stop_closing(&mut self) {
        self.closing.clear();
        self.quitting = false;
        self.keeping_no = None;
        self.terminals.check = None;
    }

    /// Starting a shell or sending it input can start a program that the backend was not asked about. This terminal and
    /// the window stay open then, also while the window waits for a save.
    pub(crate) fn keep_terminal(&mut self, id: u64) {
        self.quitting = false;
        self.terminals.check.take_if(|(ending, _)| [Ending::Window, Ending::Tab(id)].contains(ending));
    }
}

const SAVE_OR_DISCARD: &[&str] = &["Save", "Discard", "Cancel"];

/// What happens if the user discards the changes. After that, nobody looks at the answer to a save, or sends the next one.
fn what_is_lost(is_saving: bool) -> &'static str {
    if is_saving {
        "Otherwise they are lost. A save is still under way, and its text may be lost too."
    } else {
        "Otherwise they are lost."
    }
}

/// Asking the user.
impl Workspace {
    /// Whether the window goes on with another folder. This view still lives until the next drawing, and an answer can come until then.
    /// It must change no text, because nobody would see that and the journal would bring it back.
    pub(crate) fn has_left(&self) -> bool {
        self.hears.is_empty()
    }

    /// Shows a question above everything else, and returns the position of the answer. A view that has left its folder shows none: it
    /// would stand above the next one.
    pub(crate) fn show_question(
        &self,
        question: &str,
        detail: &str,
        answers: &[&str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<oneshot::Receiver<usize>> {
        (!self.has_left()).then(|| window.prompt(PromptLevel::Info, question, Some(detail), answers, cx))
    }

    /// Shows a question above everything else. `then` gets the position of the chosen answer, or a position that no answer has if the
    /// user chose none. If another question takes its place, `then` is never called, because the user has not decided anything.
    /// What stands after an empty line in `detail` is shown letter by letter, such as commands.
    pub(crate) fn ask_user(
        &mut self,
        question: &str,
        detail: &str,
        answers: &[&str],
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(answer) = self.show_question(question, detail, answers, window, cx) else { return };
        cx.spawn_in(window, async move |workspace, cx| {
            // It fails if another question has taken its place.
            if let Ok(answer) = answer.await {
                let _ = workspace.update_in(cx, |workspace, window, cx| then(workspace, answer, window, cx));
            }
        })
        .detach();
    }
}
