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
    Trust,
    /// Not from a terminal: there the key goes to the program, and nobody thinks of the tab behind it.
    OpenTab,
    /// In a terminal, another one of those.
    OtherTab,
    Document,
    /// A document in front, or a comparison that can be saved.
    Saveable,
    /// A document in front, or what a program has printed.
    Searchable,
    /// A file in front, or something chosen in the tree that has the keyboard.
    File,
    /// Something chosen in the tree that has the keyboard.
    Entry,
    /// A file in front in a language whose tools can be chosen.
    Language,
    /// The keyboard in the document in front.
    Text,
    /// The same, and that the language servers know the document.
    Servers,
    /// The same, or something chosen in the tree.
    Name,
    /// The same, or a problem that is chosen in the panel Problems.
    Problem,
    Copied,
    WayBack,
    /// A line in the panel Search, which need not be shown.
    FoundLine,
    Program,
    Pause,
    /// A folder, and a system for which there are terminals.
    Terminals,
    /// The keyboard in the panel Changes, and a field for the message there.
    Message,
    /// A file or a group that is chosen in the panel Changes, which has the keyboard.
    ChangedFile,
    /// The keyboard in a text that Git may know, or a file that is chosen in the panel Changes.
    SinceCommit,
    /// The keyboard where the key works. The text says where that is.
    Keyboard(&'static str),
}

use Needs::*;

const IN_A_TEXT: &str = "This works while the keyboard is in the text of a tab.";
const ASKS_A_SERVER: &str = "This needs a file that can be edited, in a folder that you trust.";
const A_TEXT: Needs = Keyboard("a text");
// Meanwhile, F7 steps into a function.
const SHOWN_CHANGES: Needs = Keyboard("the changes of a file, and no program is paused");
const A_SEARCH: Needs = Keyboard("the bar that finds, or in the panel Search");

/// All commands, by their menu on a Mac. Whoever gives an action a key gives it a name here. The first menu is that of the program.
const COMMANDS: &[(&str, &[Command])] = &[
    (
        "superedit",
        &[
            ("Choose the tools…", &ChooseTools, Language),
            ("Hide superedit", &Hide, Nothing),
            ("Quit superedit", &Quit, Nothing),
        ],
    ),
    (
        "File",
        &[
            ("New file", &NewFile, Folder),
            ("Open another folder…", &RecentFolders, Nothing),
            ("Save", &Save, Saveable),
            ("Close the tab", &CloseTab, OpenTab),
            ("Copy path", &CopyPath, File),
            ("Copy relative path", &CopyRelativePath, File),
            ("Move to trash", &MoveToTrash, Entry),
            ("Leave out of the history…", &LeaveOut, Entry),
        ],
    ),
    (
        "Edit",
        &[
            ("Undo", &Undo, A_TEXT),
            ("Redo", &Redo, A_TEXT),
            ("Cut", &Cut, A_TEXT),
            ("Copy", &Copy, Copied),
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
            ("Complete", &Complete, Servers),
            ("Rename…", &Rename, Name),
            ("Fix the problem…", &ShowFixes, Problem),
            ("Reformat the file", &Reformat, Servers),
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
            ("Close the terminal", &CloseTerminal, Keyboard("a terminal")),
            ("Hide the panel", &HidePanel, Keyboard("a panel")),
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
            ("Go to the definition", &GoToDefinition, Servers),
            ("Uses of the name at the caret", &ShowUses, Text),
            ("Next found line", &NextFound, FoundLine),
            ("Previous found line", &PreviousFound, FoundLine),
            ("Go back", &GoBack, WayBack),
            ("Next problem", &NextProblem, Document),
            ("Previous problem", &PreviousProblem, Document),
            ("What is wrong at the caret", &ShowProblem, Text),
            ("Documentation at the caret", &ShowDocumentation, Servers),
        ],
    ),
    (
        "Git",
        &[
            ("Switch to another branch…", &ChooseBranch, Folder),
            ("Write a commit message", &WriteMessage, Folder),
            ("Pull", &Pull, Trust),
            ("Push", &Push, Trust),
            ("Commit", &MakeCommit, Message),
            ("Stage or unstage", &StageSelected, ChangedFile),
            ("Undo changes since the last commit…", &UndoChanges { line: None }, SinceCommit),
            ("Next change", &NextChange, SHOWN_CHANGES),
            ("Previous change", &PreviousChange, SHOWN_CHANGES),
            ("Stage, take or put back the change", &TakeChange, SHOWN_CHANGES),
        ],
    ),
    (
        "Run",
        &[
            ("Run", &RunProgram, Folder),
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
    ("Window", &[("Next tab", &NextTab, OtherTab), ("Previous tab", &PreviousTab, OtherTab)]),
];

fn commands() -> impl Iterator<Item = &'static Command> {
    COMMANDS.iter().flat_map(|(_, commands)| *commands)
}

/// Fills the menu bar. Only macOS shows it, and there it also takes the keys that are in the tables of `keys.rs` by now.
pub(crate) fn fill_menu_bar(cx: &App) {
    let item = |(name, action, _): &Command| MenuItem::Action {
        name: (*name).into(),
        action: action.boxed_clone(),
        os_action: os_action(*action),
        checked: false,
        disabled: false,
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
        if self.picking.is_some() {
            return; // Its field would be gone afterwards, and "Undo" would change the text behind it.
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
                let any = any_shortcut(*action, cx)?; // Some systems have no key for it, and no such command.
                // A key that does something else here would mislead, unless the line says where it works.
                let here = shortcut_at(*action, &before, window, cx).or(why_not.is_some().then_some(any));
                Some(Row {
                    key: (*name).into(),
                    label: (*name).into(),
                    detail: here.unwrap_or_default(),
                    is_faint: why_not.is_some(),
                    about: why_not.unwrap_or_default(),
                    ..Row::default()
                })
            })
            .collect();
        rows.sort_by_key(|row| {
            let name = row.label.to_lowercase();
            (
                name.trim_end_matches('…') != typed.trim(),
                row.is_faint,
                !typed.split_whitespace().all(|word| begins(&name, word)),
            )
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

    /// What has the keyboard, or gets it back from the list of commands. Meanwhile everything there stays as it is, such as a field for a
    /// name or what is marked in the documentation. Otherwise a command could do its work in another text than its key.
    pub(crate) fn keyboard(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        let list = self.picking.as_ref().filter(|open| open.purpose == Purpose::Commands);
        list.map(|open| open.before.clone()).or_else(|| window.focused(cx))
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
        let has_chosen = in_tree && self.tree.selected().is_some();
        let in_text = self.editor().is_some_and(|editor| editor.read(cx).focus == *before);
        let has_key = |action: &dyn Action| !window.bindings_for_action_in(action, before).is_empty();
        let can_copy = || {
            let marked = matches!(&self.popup, Some(Popup { content: Content::Known(known), .. }) if known.selected(cx).is_some());
            let others = [&self.terminals.focus, &self.debug_panel.variables.focus];
            marked || has_key(&SelectAll) || others.contains(&before)
        };
        let (is_met, reason) = match needs {
            Nothing => return None,
            Terminals if cx.has_global::<NoTerminals>() => (false, "There is no terminal on Windows yet."),
            Folder | Terminals => (self.store.is_some(), "No folder is open."),
            Trust => (self.trusted == Some(true), "This needs a folder that you trust."),
            OpenTab if self.tab_count() == 0 => (false, "No tab is open."),
            // Otherwise it would close the one that took its place.
            OpenTab if !before.is_rendered(window) => (false, "The tab that was in front has closed."),
            OpenTab => (
                self.terminals.tabs_around(before, window).is_none(),
                "This does not work while the keyboard is in a terminal.",
            ),
            OtherTab => {
                let count = self.terminals.tabs_around(before, window).unwrap_or(self.tab_count());
                (count > 1, "There is no other tab.")
            }
            Document => (self.editor().is_some(), "No text is in front."),
            Saveable => (self.editor().or(self.compared_to_save(cx).as_ref()).is_some(), "No text is in front."),
            Searchable => (self.can_search(before, window, cx), "No text is in front."),
            File if in_tree => (has_chosen, "Nothing is chosen in Files."),
            File => (self.front_path(cx).is_some(), "No file is in front."),
            Entry => (has_chosen, "This works on what is chosen in Files."),
            Language => (self.tools_language(cx).is_some(), "No file is in front whose tools can be chosen."),
            Text => (in_text, IN_A_TEXT),
            Servers if !in_text => (false, IN_A_TEXT),
            Servers => (self.can_ask(cx), ASKS_A_SERVER),
            Name if in_text => (self.can_ask(cx), ASKS_A_SERVER),
            Name => (has_chosen, "This works on a name in the text of a tab, and on what is chosen in Files."),
            Problem if in_text => (self.can_ask(cx), ASKS_A_SERVER),
            Problem => (
                self.is_at_problem(before, cx),
                "This works in the text of a tab, and on a problem that is chosen in the panel Problems.",
            ),
            Copied => (can_copy(), "This works where something is selected."),
            WayBack => (!self.way_back.is_empty(), "There is no place to go back to."),
            FoundLine => (self.search_panel.has_rows(), "There is no found line to go to."),
            Program => (self.debugger.is_active(), "Nothing is running."),
            Pause => (self.debugger.is_paused(), "No program is paused."),
            Message if has_key(*action) => (self.can_commit(window, cx), "Nothing can be committed here."),
            Message => (false, "This works while the keyboard is in the panel Changes."),
            ChangedFile => {
                let is_chosen = self.changes.focus == *before && self.changes.chosen.is_some();
                (is_chosen, "This works on what is chosen in the panel Changes.")
            }
            SinceCommit if in_text => (self.can_ask(cx), ASKS_A_SERVER),
            SinceCommit => {
                let is_chosen = self.changes.focus == *before && self.changes.has_chosen_file();
                (is_chosen, "This works in the text of a tab, and on a file that is chosen in the panel Changes.")
            }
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
