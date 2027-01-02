//! The list of all commands, each with its key. On a Mac, the same table fills the menu bar.
//!
//! It is for whoever does not know a key yet, or knows a command only by its name. A command of the list does what its key does where the
//! keyboard was before. So the keyboard goes back there first, and then the action is sent: to the text, to a panel or to the window.
//!
//! What cannot be done now is faint and comes last, and says why. If it was missing, a user would think that there is no such command.

use crate::go_to::Purpose;
use crate::keys::*;
use crate::picker::Row;
use crate::popup::{Content, Popup};
use crate::terminal_panel::NoTerminals;
use crate::workspace::Workspace;
use gpui::{Action, App, Context, FocusHandle, Menu, MenuItem, OsAction, Window};

/// Its name, what it does, and what it needs for that. The names are those on the buttons, or longer if that says too little here.
type Command = (&'static str, &'static dyn Action, Needs);

/// What must be there, so that a command does something.
#[derive(Clone, Copy)]
enum Needs {
    Nothing,
    Folder,
    OpenTab,
    /// A document in front.
    Document,
    /// The same, or a comparison that can be saved.
    Saveable,
    /// The same, or what a program has printed.
    Searchable,
    /// A file in front, or one in the tree that has the keyboard.
    File,
    /// A file in front in a language whose tools can be chosen.
    Language,
    /// The keyboard in the document in front.
    Text,
    TextOrTree,
    Selectable,
    WayBack,
    Program,
    Pause,
    /// A folder, and a system for which there are terminals.
    Terminals,
    /// The keyboard where the key works. The text says where that is.
    Keyboard(&'static str),
}

use Needs::*;

const A_TEXT: Needs = Keyboard("a text");
const A_PANEL: Needs = Keyboard("a panel");
const CHANGED_FILES: Needs = Keyboard("the panel Changes");
// Meanwhile, F7 steps into a function.
const SHOWN_CHANGES: Needs = Keyboard("the changes of a file, and no program is paused");
const A_SEARCH: Needs = Keyboard("the bar that finds, or in the panel Search");
const THE_TERMINAL: Needs = Keyboard("a terminal");

/// All commands, by their menu on a Mac. Whoever gives an action a key gives it a name here. The first menu is that of the program.
const COMMANDS: &[(&str, &[Command])] = &[
    ("superedit", &[("Choose the tools…", &ChooseTools, Language), ("Quit superedit", &Quit, Nothing)]),
    (
        "File",
        &[
            ("New file", &NewFile, Folder),
            ("Open another folder…", &RecentFolders, Nothing),
            ("Save", &Save, Saveable),
            ("Close the tab", &CloseTab, OpenTab),
            ("Copy path", &CopyPath, File),
            ("Copy relative path", &CopyRelativePath, File),
            ("Move to trash", &MoveToTrash, Keyboard("Files")),
            ("Leave out of the history…", &LeaveOut, Keyboard("Files")),
        ],
    ),
    (
        "Edit",
        &[
            ("Undo", &Undo, A_TEXT),
            ("Redo", &Redo, A_TEXT),
            ("Cut", &Cut, A_TEXT),
            ("Copy", &Copy, Selectable),
            ("Paste", &Paste, Keyboard("a text or a terminal")),
            ("Select all", &SelectAll, A_TEXT),
            ("Find…", &FindText, Searchable),
            ("Replace…", &ReplaceText, Searchable),
            ("Next match", &NextMatch, Searchable),
            ("Previous match", &PreviousMatch, Searchable),
            ("Match case", &MatchCase, A_SEARCH),
            ("Whole words", &WholeWords, A_SEARCH),
            ("Regular expression", &RegularExpression, A_SEARCH),
            ("Search in all files…", &SearchFiles, Folder),
            ("Complete", &Complete, Text),
            ("Rename…", &Rename, TextOrTree),
            ("Reformat the file", &Reformat, Text),
            ("Comment the lines", &CommentLines, A_TEXT),
            ("Duplicate the line or selection", &Duplicate, A_TEXT),
            ("Delete the lines", &DeleteLines, A_TEXT),
            ("Move the lines up", &MoveLinesUp, A_TEXT),
            ("Move the lines down", &MoveLinesDown, A_TEXT),
            ("Start a line below", &StartLineBelow, A_TEXT),
            ("Extend the selection", &ExtendSelection, A_TEXT),
            ("Shrink the selection", &ShrinkSelection, A_TEXT),
            ("Add the next occurrence", &AddOccurrence, A_TEXT),
            ("Drop the last occurrence", &DropOccurrence, A_TEXT),
            ("Add a caret above", &AddCaretAbove, A_TEXT),
            ("Add a caret below", &AddCaretBelow, A_TEXT),
        ],
    ),
    (
        "View",
        &[
            ("All commands", &AllCommands, Nothing),
            ("Files", &FilesPanel, Folder),
            ("Changes", &ChangesPanel, Folder),
            ("History", &HistoryPanel, Folder),
            ("Search", &SearchPanel, Folder),
            ("Tests", &TestPanel, Folder),
            ("Debug panel", &DebugPanel, Folder),
            ("Problems", &ProblemsPanel, Folder),
            ("Terminal", &TerminalPanel, Terminals),
            ("New terminal", &NewTerminal, Terminals),
            ("Close the terminal", &CloseTerminal, THE_TERMINAL),
            ("Hide the panel", &HidePanel, A_PANEL),
            ("Larger letters", &LargerText, Nothing),
            ("Smaller letters", &SmallerText, Nothing),
            ("Letters of the normal size", &NormalText, Nothing),
        ],
    ),
    (
        "Go",
        &[
            ("Go to a file…", &GoToFile, Folder),
            ("Go to a line…", &GoToLine, Document),
            ("Go to the definition", &GoToDefinition, Text),
            ("Go back", &GoBack, WayBack),
            ("Next problem", &NextProblem, Document),
            ("Previous problem", &PreviousProblem, Document),
            ("What is wrong at the caret", &ShowProblem, Text),
            ("Documentation at the caret", &ShowDocumentation, Text),
        ],
    ),
    (
        "Git",
        &[
            ("Switch to another branch…", &ChooseBranch, Folder),
            ("Write a commit message", &WriteMessage, Folder),
            ("Commit", &MakeCommit, CHANGED_FILES),
            ("Stage or unstage", &StageSelected, CHANGED_FILES),
            ("Next change", &NextChange, SHOWN_CHANGES),
            ("Previous change", &PreviousChange, SHOWN_CHANGES),
            ("Stage, take or put back the change", &TakeChange, SHOWN_CHANGES),
        ],
    ),
    (
        "Run",
        &[
            ("Debug", &StartDebugging, Folder),
            ("Stop", &StopDebugging, Program),
            ("Run all tests", &RunAllTests, Folder),
            ("Run the test at the caret", &RunTest, Folder),
            ("Debug the test at the caret", &DebugTest, Folder),
            ("Set or remove a breakpoint", &ToggleBreakpoint, Text),
            ("Resume", &Resume, Pause),
            ("Step over", &StepOver, Pause),
            ("Step into", &StepInto, Pause),
            ("Step out", &StepOut, Pause),
        ],
    ),
    // macOS adds the open windows to a menu of this name.
    ("Window", &[("Next tab", &NextTab, OpenTab), ("Previous tab", &PreviousTab, OpenTab)]),
];

fn commands() -> impl Iterator<Item = &'static Command> {
    COMMANDS.iter().flat_map(|(_, commands)| *commands)
}

/// Fills the menu bar. Only macOS shows it, and there it also takes the keys from the tables of `keys.rs`.
pub(crate) fn fill_menu_bar(cx: &App) {
    let item = |(name, action, _): &Command| {
        let os_action = os_action(*action);
        MenuItem::Action {
            name: (*name).into(),
            action: action.boxed_clone(),
            os_action,
            checked: false,
            disabled: false,
        }
    };
    cx.set_menus(COMMANDS.iter().map(|(name, commands)| Menu::new(*name).items(commands.iter().map(item))));
}

/// macOS sends these to a dialog of its own if one is open. Otherwise Cmd+V there would paste into the text behind it.
fn os_action(action: &dyn Action) -> Option<OsAction> {
    let known: [(&dyn Action, _); 4] =
        [(&Cut, OsAction::Cut), (&Copy, OsAction::Copy), (&Paste, OsAction::Paste), (&SelectAll, OsAction::SelectAll)];
    known.into_iter().find(|(known, _)| known.partial_eq(action)).map(|(_, known)| known)
}

impl Workspace {
    pub(crate) fn all_commands(&mut self, _: &AllCommands, window: &mut Window, cx: &mut Context<Self>) {
        // A field for a name goes away when it loses the keyboard, so nothing could be sent back there.
        if self.tree.input.is_some() || matches!(self.popup, Some(Popup { content: Content::NewName { .. }, .. })) {
            self.focus_document(window, cx);
        }
        self.open_picker(Purpose::Commands, "All commands", "A part of its name".into(), window, cx);
        self.show_commands(window, cx);
    }

    /// Shows the commands that have all typed words in their names, if their list is open.
    pub(crate) fn show_commands(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(open) = self.picking.as_ref().filter(|open| open.purpose == Purpose::Commands) else { return };
        let (view, before) = (open.view.clone(), open.before.clone());
        let typed = view.read(cx).text(cx).to_lowercase();
        let fits = |name: &str| typed.split_whitespace().all(|word| name.to_lowercase().contains(word));
        let begins = |name: &str, word: &str| name.split(' ').any(|part| part.starts_with(word));
        let mut rows: Vec<_> = commands()
            .filter(|(name, ..)| fits(name))
            .filter_map(|command @ (name, action, _)| {
                let why_not = self.why_not(command, &before, window, cx);
                Some(Row {
                    key: (*name).into(),
                    label: (*name).into(),
                    detail: shortcut_at(*action, &before, window, cx)?,
                    is_faint: why_not.is_some(),
                    about: why_not.unwrap_or_default(),
                    ..Row::default()
                })
            })
            .collect();
        rows.sort_by_key(|row| {
            let name = row.label.to_lowercase();
            (row.is_faint, !typed.split_whitespace().all(|word| begins(&name, word)))
        });
        let news = rows.is_empty().then(|| "No command has this in its name.".into());
        let names = rows.iter().map(|row| row.key.clone()).collect();
        view.update(cx, |view, cx| view.show(rows, news, false, cx));
        if let Some(open) = &mut self.picking {
            open.found = names;
        }
    }

    /// Does what the key of the chosen command does.
    pub(crate) fn take_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.picking else { return };
        let taken = open.view.update(cx, |view, _| view.take(false));
        let Some(name) = taken.and_then(|index| open.found.get(index)) else { return };
        let Some(command) = commands().find(|(known, ..)| known == name) else { return };
        if self.why_not(command, &open.before, window, cx).is_some() {
            return self.show_commands(window, cx); // It may have been possible when the list was made.
        }
        self.close_picker(window, cx);
        window.dispatch_action(command.1.boxed_clone(), cx);
    }

    /// Why a command would do nothing, if `before` had the keyboard.
    fn why_not(
        &self,
        (_, action, needs): &Command,
        before: &FocusHandle,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<String> {
        let in_tree = self.tree.focus == *before;
        let in_text = self.editor().is_some_and(|editor| editor.read(cx).focus == *before);
        let has_key = |action: &dyn Action| !window.bindings_for_action_in(action, before).is_empty();
        let (is_met, reason) = match needs {
            Nothing => return None,
            Terminals if cx.has_global::<NoTerminals>() => (false, "There is no terminal on Windows yet."),
            Folder | Terminals => (self.store.is_some(), "No folder is open."),
            OpenTab => (self.editor().is_some() || self.difference_in_front().is_some(), "No tab is open."),
            Document => (self.editor().is_some(), "No text is in front."),
            Saveable => (self.editor().or(self.compared_to_save(cx).as_ref()).is_some(), "No text is in front."),
            Searchable => (self.editor().is_some() || self.drawn_printout().is_some(), "No text is in front."),
            File => (in_tree || self.front_path(cx).is_some(), "No file is in front."),
            Language => (self.tools_language(cx).is_some(), "No file is in front whose tools can be chosen."),
            Text => (in_text, "This works while the keyboard is in the text of a tab."),
            TextOrTree => (in_text || in_tree, "This works while the keyboard is in the text of a tab or in Files."),
            // The window always has a key for `Copy`, for what is selected in the documentation.
            Selectable => (
                has_key(&SelectAll) || [&self.terminals.focus, &self.debug_panel.variables.focus].contains(&before),
                "This works where something is selected.",
            ),
            WayBack => (!self.way_back.is_empty(), "There is no place to go back to."),
            Program => (self.debugger.is_active(), "Nothing is running."),
            Pause => (self.debugger.is_paused(), "No program is paused."),
            Keyboard(place) => {
                return (!has_key(*action)).then(|| format!("This works while the keyboard is in {place}."));
            }
        };
        (!is_met).then(|| reason.into())
    }

    /// As if the user had closed the window.
    pub(crate) fn quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(window, cx) {
            window.remove_window();
        }
    }
}
