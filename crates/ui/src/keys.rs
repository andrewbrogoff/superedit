//! The keyboard: which key does what.
//!
//! GPUI looks up a pressed key in these tables and sends the action to the editor that has the focus. A key that is not here
//! types its character, see `input.rs`.
//!
//! An element inside another one comes first. So Tab indents in the editor, and moves to the next button everywhere else.
//!
//! An action with a key also needs a name in `command_list.rs`. A test says which one has none.

use crate::command_list::fill_menu_bar;
use crate::text_size::listen_for_keys;
use gpui::{
    Action, App, FocusHandle, Global, KeyBinding, Modifiers, ModifiersChangedEvent, OperatingSystem, Window, actions,
};
use text::Motion;

// Where keys work: an element with this name must have the focus, or something inside it.
pub(crate) const EDITOR: &str = "Editor";
// The editor has this name too while the user holds the key that adds carets.
pub(crate) const ADDING_CARETS: &str = "AddingCarets";
pub(crate) const TREE: &str = "Tree";
pub(crate) const PROBLEMS: &str = "Problems";
pub(crate) const CHANGES: &str = "Changes";
pub(crate) const HISTORY: &str = "History";
pub(crate) const COMMIT: &str = "Commit";
pub(crate) const OUTPUT: &str = "Output";
pub(crate) const DIFFERENCES: &str = "Differences";
// Around the document while there is a small window at the caret. The document still has the focus then.
pub(crate) const POPUP: &str = "Popup";
// Around the field for a new name.
pub(crate) const NEW_NAME: &str = "NewName";
// The box at the top with a field and a list.
pub(crate) const PICKER: &str = "Picker";
pub(crate) const HOME: &str = "Home";
// The whole window has this name instead while the box for a new project is open. So no other shortcut of the window works meanwhile.
pub(crate) const NEW_PROJECT: &str = "NewProject";
// Around the bar that finds and replaces.
pub(crate) const FIND: &str = "Find";
pub(crate) const DEBUG: &str = "Debug";
// Around the field for an expression, in that panel.
pub(crate) const EXPRESSION: &str = "Expression";
pub(crate) const TESTS: &str = "Tests";
pub(crate) const SEARCH: &str = "Search";
// What a program has printed. It cannot be changed, so it has only some of the keys of the editor.
pub(crate) const PRINTOUT: &str = "Printout";
// The whole window has this name too while a program is paused.
pub(crate) const PAUSED: &str = "Paused";
pub(crate) const WORKSPACE: &str = "Workspace";
// The whole window has this name instead while the keys go to a program in a terminal. The panel around it always has it.
pub(crate) const TERMINAL: &str = "Terminal";
pub(crate) const QUESTION: &str = "Question";

actions!(editor, [Enter, Tab, Undo, Redo, SelectAll, Copy, Cut, Paste, AddCaretAbove, AddCaretBelow, KeepOneCaret]);
actions!(editor, [Duplicate, DeleteLines, MoveLinesUp, MoveLinesDown, CommentLines, StartLineBelow, Unindent]);
actions!(editor, [AddOccurrence, DropOccurrence, ExtendSelection, ShrinkSelection]);
actions!(
    debugger,
    [
        ToggleBreakpoint,
        StartDebugging,
        RunProgram,
        StopDebugging,
        RunAllTests,
        RunTest,
        DebugTest,
        DebugPanel,
        TestPanel
    ]
);
actions!(debugger, [Resume, StepOver, StepInto, StepOut]);
actions!(moving, [GoToFile, GoToLine, ShiftTwice, ChooseTools, RecentFolders]);
actions!(language, [Complete, GoToDefinition, ShowUses, GoBack, Rename, Reformat]);
actions!(panel, [SelectAbove, SelectBelow, OpenSelected, OpenAside, RemoveSelected, LeavePanel, HidePanel]);
actions!(tree, [OpenFolder, CloseFolder, CopyPath, CopyRelativePath, MoveToTrash, LeaveOut]);
actions!(workspace, [Save, NewFile, CloseTab, NextTab, PreviousTab, FilesPanel, HistoryPanel]);
actions!(workspace, [NextButton, PreviousButton, AllCommands, Hide, Quit]);
actions!(differences, [NextChange, PreviousChange, TakeChange, PageAbove, PageBelow, ScrollLeft, ScrollRight]);
actions!(differences, [MarkAbove, MarkBelow]);
actions!(git, [ChangesPanel, StageSelected, WriteMessage, MakeCommit, ChooseBranch, Pull, Push]);
actions!(problems, [ProblemsPanel, NextProblem, PreviousProblem, ShowProblem, ShowFixes]);
actions!(problems, [ShowDocumentation, CopyDocumentation]);
actions!(terminal, [TerminalPanel, NewTerminal, CloseTerminal]);
actions!(find, [FindText, ReplaceText, NextMatch, PreviousMatch, MatchCase, WholeWords, RegularExpression]);
actions!(find, [SearchFiles, SearchPanel, NextFound, PreviousFound]);
actions!(text_size, [LargerText, SmallerText, NormalText]);
actions!(question, [NextAnswer, PreviousAnswer, NoAnswer]);

/// Moves every caret.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = editor, no_json)]
pub(crate) struct Move {
    /// The number of lines in a page is not known here, so the editor fills it in.
    pub motion: Motion,
    /// Whether Shift is held.
    pub extend: bool,
}

/// Deletes what is selected, or what the motion would move over.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = editor, no_json)]
pub(crate) struct Delete(pub Motion);

/// In a text: compare it with the last commit, to undo single changes. In the list of changed files: undo all changes of a file.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = git, no_json)]
pub(crate) struct UndoChanges {
    /// The line to start at. `None` is that of the caret.
    pub line: Option<u32>,
}

const MOTIONS: &[(&str, Motion)] = &[
    ("left", Motion::Left),
    ("right", Motion::Right),
    ("up", Motion::Up),
    ("down", Motion::Down),
    ("home", Motion::LineStart),
    ("end", Motion::LineEnd),
    ("pageup", Motion::PageUp(0)),
    ("pagedown", Motion::PageDown(0)),
];

const MAC_MOTIONS: &[(&str, Motion)] = &[
    ("alt-left", Motion::WordLeft),
    ("alt-right", Motion::WordRight),
    ("cmd-left", Motion::LineStart),
    ("cmd-right", Motion::LineEnd),
    ("cmd-up", Motion::Start),
    ("cmd-down", Motion::End),
];

const OTHER_MOTIONS: &[(&str, Motion)] = &[
    ("ctrl-left", Motion::WordLeft),
    ("ctrl-right", Motion::WordRight),
    ("ctrl-home", Motion::Start),
    ("ctrl-end", Motion::End),
];

/// The shortcut of an action as people write it, such as `Ctrl+F4`, or `Cmd+W` on a Mac. If it has several, this is the first.
pub(crate) fn shortcut(action: &dyn Action, cx: &App) -> String {
    any_shortcut(action, cx).expect("only actions with a key are asked for")
}

/// The same for where `place` has the keyboard. `None` if no key does it from there.
pub(crate) fn shortcut_at(action: &dyn Action, place: &FocusHandle, window: &Window, cx: &App) -> Option<String> {
    window.bindings_for_action_in(action, place).first().map(|binding| written(binding, cx))
}

/// `None` if this system has no key for the action.
pub(crate) fn any_shortcut(action: &dyn Action, cx: &App) -> Option<String> {
    let keys = cx.key_bindings();
    let keys = keys.borrow();
    keys.bindings_for_action(action).next().map(|binding| written(binding, cx))
}

/// The keys of a binding. Two that are pressed one after the other have a space between them.
fn written(binding: &KeyBinding, cx: &App) -> String {
    let alt = if cx.platform_info().is_mac() { "Option" } else { "Alt" };
    let strokes = binding.keystrokes().iter().map(|stroke| {
        let held = stroke.modifiers();
        let held = [(held.platform, "Cmd"), (held.control, "Ctrl"), (held.alt, alt), (held.shift, "Shift")];
        let key = match stroke.key() {
            // The tables have the sign that Shift makes of these.
            "~" => "Shift+`".into(),
            "{" => "Shift+[".into(),
            "}" => "Shift+]".into(),
            "control" => "Ctrl".into(),
            "alt" => alt.into(),
            key => key[..1].to_uppercase() + &key[1..],
        };
        let held = held.into_iter().filter(|(is_held, _)| *is_held).map(|(_, name)| name.to_owned());
        held.chain([key]).collect::<Vec<_>>().join("+")
    });
    strokes.collect::<Vec<_>>().join(" ")
}

/// Sets all keys, and the menu bar that shows them on a Mac. Call this once, when the program starts.
pub fn bind_keys(cx: &mut App) {
    listen_for_keys(cx);
    bind_editor_keys(cx);
    bind_workspace_keys(cx);

    for panel in [TREE, PROBLEMS, CHANGES, HISTORY, OUTPUT, DEBUG, TESTS, SEARCH] {
        bind_in(panel, "up", SelectAbove, cx);
        bind_in(panel, "down", SelectBelow, cx);
        bind_in(panel, "enter", OpenSelected, cx);
        bind_in(panel, "escape", LeavePanel, cx);
        bind_in(panel, "shift-escape", HidePanel, cx);
    }
    // These come after the keys of the editor, so they win. The small window lets those through that it does not need.
    let in_expression = format!("{EXPRESSION} > {EDITOR}");
    bind_in(&in_expression, "up", SelectAbove, cx);
    bind_in(&in_expression, "down", SelectBelow, cx);
    bind_in(&in_expression, "enter", OpenSelected, cx);
    bind_in(&in_expression, "tab", NextButton, cx);
    bind_in(&in_expression, "shift-tab", PreviousButton, cx);
    bind_in(&in_expression, "escape", LeavePanel, cx);
    for list in [POPUP, PICKER, NEW_NAME].map(|list| format!("{list} > {EDITOR}")) {
        bind_in(&list, "up", SelectAbove, cx);
        bind_in(&list, "down", SelectBelow, cx);
        bind_in(&list, "enter", OpenSelected, cx);
        bind_in(&list, "tab", OpenSelected, cx);
        bind_in(&list, "escape", LeavePanel, cx);
    }
    // Shift is often still held after a capital letter. A field has no line below.
    bind_in(&format!("{NEW_NAME} > {EDITOR}"), "shift-enter", OpenSelected, cx);
    bind_in(&format!("{PICKER} > {EDITOR}"), "shift-enter", OpenAside, cx);
    // The key that a Mac calls "delete" deletes backwards.
    let remove = if cx.platform_info().is_mac() { "cmd-backspace" } else { "delete" };
    bind_in(&format!("{PICKER} > {EDITOR}"), remove, RemoveSelected, cx);
    // There, the list is not a box that goes away, and these keys must lead to the buttons around it.
    bind_in(&format!("{HOME} > {EDITOR}"), "tab", NextButton, cx);
    bind_in(&format!("{HOME} > {EDITOR}"), "shift-tab", PreviousButton, cx);

    let in_name = format!("{NEW_PROJECT} > {EDITOR}");
    bind_in(&in_name, "enter", OpenSelected, cx);
    for context in [NEW_PROJECT, &in_name] {
        bind_in(context, "tab", NextButton, cx);
        bind_in(context, "shift-tab", PreviousButton, cx);
        bind_in(context, "escape", LeavePanel, cx);
    }

    // From a field of the panel to its list. A field has no line below.
    bind_in(&format!("{SEARCH} > {EDITOR}"), "down", SelectBelow, cx);
    let in_find = format!("{FIND} > {EDITOR}");
    bind_in(&in_find, "enter", OpenSelected, cx);
    bind_in(&in_find, "shift-enter", PreviousMatch, cx);
    bind_in(&in_find, "tab", NextButton, cx);
    bind_in(&in_find, "shift-tab", PreviousButton, cx);
    for context in [FIND, &in_find] {
        bind_in(context, "escape", LeavePanel, cx);
    }
    let held = if cx.platform_info().is_mac() { "cmd-alt" } else { "alt" };
    bind_in(FIND, &format!("{held}-c"), MatchCase, cx);
    bind_in(FIND, &format!("{held}-w"), WholeWords, cx);
    bind_in(FIND, &format!("{held}-x"), RegularExpression, cx);

    for tree in [TREE, DEBUG] {
        bind_in(tree, "right", OpenFolder, cx);
        bind_in(tree, "left", CloseFolder, cx);
    }
    bind_in(TREE, "shift-f6", Rename, cx);
    bind_in(TREE, if cx.platform_info().is_mac() { "cmd-backspace" } else { "delete" }, MoveToTrash, cx);
    bind_in(TREE, "secondary-shift-h", LeaveOut, cx);
    bind_in(WORKSPACE, "secondary-shift-c", CopyPath, cx);
    bind_in(WORKSPACE, "secondary-alt-shift-c", CopyRelativePath, cx);
    bind_in(DEBUG, "secondary-c", Copy, cx);
    bind_in(CHANGES, "secondary-alt-z", UndoChanges { line: None }, cx);
    bind_in(CHANGES, "secondary-enter", MakeCommit, cx);
    bind_in(COMMIT, "secondary-enter", MakeCommit, cx);
    bind_in(COMMIT, "shift-escape", HidePanel, cx);
    // Nobody needs a tab in a commit message, and there is no other way to its button.
    let in_message = format!("{COMMIT} > {EDITOR}");
    bind_in(&in_message, "tab", NextButton, cx);
    bind_in(&in_message, "shift-tab", PreviousButton, cx);
    bind_in(&in_message, "escape", LeavePanel, cx);

    bind_in(DIFFERENCES, "up", SelectAbove, cx);
    bind_in(DIFFERENCES, "down", SelectBelow, cx);
    bind_in(DIFFERENCES, "shift-up", MarkAbove, cx);
    bind_in(DIFFERENCES, "shift-down", MarkBelow, cx);
    bind_in(DIFFERENCES, "secondary-a", SelectAll, cx);
    bind_in(DIFFERENCES, "secondary-c", Copy, cx);
    bind_in(DIFFERENCES, "pageup", PageAbove, cx);
    bind_in(DIFFERENCES, "pagedown", PageBelow, cx);
    bind_in(DIFFERENCES, "left", ScrollLeft, cx);
    bind_in(DIFFERENCES, "right", ScrollRight, cx);
    bind_in(DIFFERENCES, "enter", OpenSelected, cx);
    bind_in(DIFFERENCES, "secondary-z", Undo, cx);
    bind_in(DIFFERENCES, "secondary-shift-z", Redo, cx);
    // F7 steps into a function while a program is paused, see `bind_step_keys`.
    bind_in(DIFFERENCES, "f7", NextChange, cx);
    bind_in(DIFFERENCES, "shift-f7", PreviousChange, cx);

    for (key, back_key) in [("tab", "shift-tab"), ("right", "left"), ("down", "up")] {
        bind_in(QUESTION, key, NextAnswer, cx);
        bind_in(QUESTION, back_key, PreviousAnswer, cx);
    }
    bind_in(QUESTION, "escape", NoAnswer, cx);

    // The last of several bindings for a key wins, and Option+Up on a Mac also extends the selection.
    bind_caret_keys(cx);
    bind_step_keys(cx);
    if cx.platform_info().os == OperatingSystem::Windows {
        leave_alt_codes_to_windows(cx);
    }
    fill_menu_bar(cx);
    // After that, so that the menu bar does not have them. A menu must not take a plain Space from a text.
    bind_in(CHANGES, "space", StageSelected, cx);
    bind_in(DIFFERENCES, "space", TakeChange, cx);
}

/// Whether the keys pressed since Alt went down are those of an Alt code.
struct InAltCode(bool);

impl Global for InAltCode {}

/// On Windows, holding Alt and pressing 1 3 0 on the number pad types `é`. None of these keys may be a shortcut, such as Alt+1.
///
/// Stopping a key here only skips the shortcuts. The [`Workspace`](crate::Workspace) lets it go on to Windows, which makes the character.
fn leave_alt_codes_to_windows(cx: &mut App) {
    cx.set_global(InAltCode(false));
    cx.intercept_keystrokes(|event, _, cx| {
        let key = &event.keystroke;
        let is_on_pad = match key.key.as_str() {
            // Without Num Lock, the digits of the pad are these. Alt has no shortcut with the first six.
            "home" | "up" | "pageup" | "end" | "down" | "pagedown" => true,
            // It has with 4, 6 and 0, and GPUI does not say whether they are on the pad. So a code that starts with one of them fails.
            // One that starts with 5 fails too if they follow, because GPUI tells nothing about that key.
            "left" | "right" | "insert" => cx.global::<InAltCode>().0,
            digit => digit.parse::<u8>().is_ok(),
        };
        // Only the digits above the letters have a character while Alt is held.
        let in_code = is_on_pad && key.modifiers == Modifiers::alt() && key.key_char.is_none();
        cx.set_global(InAltCode(in_code));
        if in_code {
            cx.stop_propagation();
        }
    })
    .detach();
}

/// Whether the key that is pressed now is for Windows.
pub(crate) fn is_in_alt_code(cx: &App) -> bool {
    cx.try_global::<InAltCode>().is_some_and(|code| code.0)
}

/// Letting go of Alt ends the code, so Alt+Insert is a shortcut again.
pub(crate) fn end_alt_code(event: &ModifiersChangedEvent, _: &mut Window, cx: &mut App) {
    if !event.modifiers.alt {
        cx.set_global(InAltCode(false));
    }
}

fn bind_editor_keys(cx: &mut App) {
    let mac = cx.platform_info().is_mac();
    for (key, motion) in MOTIONS.iter().chain(if mac { MAC_MOTIONS } else { OTHER_MOTIONS }) {
        for context in [EDITOR, PRINTOUT] {
            bind_in(context, key, Move { motion: *motion, extend: false }, cx);
            bind_in(context, &format!("shift-{key}"), Move { motion: *motion, extend: true }, cx);
        }
    }

    bind("backspace", Delete(Motion::Left), cx);
    // Often pressed by mistake for Backspace while typing capitals.
    bind("shift-backspace", Delete(Motion::Left), cx);
    bind("delete", Delete(Motion::Right), cx);
    let word = if mac { "alt" } else { "ctrl" };
    bind(&format!("{word}-backspace"), Delete(Motion::WordLeft), cx);
    bind(&format!("{word}-delete"), Delete(Motion::WordRight), cx);

    bind("enter", Enter, cx);
    bind("shift-enter", StartLineBelow, cx);
    bind("tab", Tab, cx);
    bind("shift-tab", Unindent, cx);
    // "secondary" is Command on a Mac, and Ctrl elsewhere.
    bind("secondary-z", Undo, cx);
    bind("secondary-shift-z", Redo, cx);
    for context in [EDITOR, PRINTOUT] {
        bind_in(context, "secondary-a", SelectAll, cx);
        bind_in(context, "secondary-c", Copy, cx);
    }
    bind("secondary-x", Cut, cx);
    bind("secondary-v", Paste, cx);
    bind("escape", KeepOneCaret, cx);
    bind("ctrl-space", Complete, cx);
    bind("secondary-b", GoToDefinition, cx);
    bind("alt-f7", ShowUses, cx);
    bind("shift-f6", Rename, cx);
    bind("secondary-f8", ToggleBreakpoint, cx);
    bind("secondary-alt-z", UndoChanges { line: None }, cx);

    bind("secondary-d", Duplicate, cx);
    bind("secondary-/", CommentLines, cx);
    bind("alt-shift-up", MoveLinesUp, cx);
    bind("alt-shift-down", MoveLinesDown, cx);
    if mac {
        bind("cmd-alt-l", Reformat, cx);
        bind("cmd-backspace", DeleteLines, cx);
        bind("ctrl-g", AddOccurrence, cx);
        bind("ctrl-shift-g", DropOccurrence, cx);
        bind("alt-up", ExtendSelection, cx);
        bind("alt-down", ShrinkSelection, cx);
    } else {
        bind("ctrl-y", DeleteLines, cx);
        bind("alt-j", AddOccurrence, cx);
        bind("alt-shift-j", DropOccurrence, cx);
        bind("ctrl-w", ExtendSelection, cx);
        bind("ctrl-shift-w", ShrinkSelection, cx);
        bind("ctrl-alt-l", Reformat, cx);
        // KDE locks the screen with Ctrl+Alt+L.
        bind("ctrl-alt-shift-l", Reformat, cx);
        // KDE keeps Ctrl+F8 for itself.
        bind("ctrl-8", ToggleBreakpoint, cx);
    }
}

fn bind_workspace_keys(cx: &mut App) {
    if cx.platform_info().is_mac() {
        // Other desktops have keys of their own for these.
        bind_in(WORKSPACE, "cmd-h", Hide, cx);
        bind_in(WORKSPACE, "cmd-q", Quit, cx);
        bind_in(WORKSPACE, "cmd-w", CloseTab, cx);
        // A Mac sends the sign that Shift makes of a key, so these are Cmd+Shift+] and Cmd+Shift+[.
        bind_in(WORKSPACE, "cmd-}", NextTab, cx);
        bind_in(WORKSPACE, "cmd-{", PreviousTab, cx);
        bind_in(WORKSPACE, "cmd-n", NewFile, cx);
        bind_in(WORKSPACE, "cmd-[", GoBack, cx);
        bind_in(WORKSPACE, "cmd-shift-o", GoToFile, cx);
        bind_in(WORKSPACE, "cmd-e", GoToFile, cx);
        bind_in(WORKSPACE, "cmd-l", GoToLine, cx);
        bind_in(WORKSPACE, "cmd-,", ChooseTools, cx);
        bind_in(WORKSPACE, "ctrl-shift-o", RecentFolders, cx);
        bind_in(WORKSPACE, "ctrl-d", StartDebugging, cx);
        bind_in(WORKSPACE, "ctrl-r", RunProgram, cx);
        bind_in(WORKSPACE, "ctrl-shift-r", RunTest, cx);
        bind_in(WORKSPACE, "ctrl-shift-d", DebugTest, cx);
        bind_in(WORKSPACE, "cmd-g", NextMatch, cx);
        bind_in(WORKSPACE, "cmd-shift-g", PreviousMatch, cx);
        // Not with Ctrl+Option, which VoiceOver keeps for itself.
        bind_in(WORKSPACE, "cmd-alt-down", NextFound, cx);
        bind_in(WORKSPACE, "cmd-alt-up", PreviousFound, cx);
    } else {
        bind_in(WORKSPACE, "ctrl-f4", CloseTab, cx);
        // KDE keeps Ctrl+F4 for itself.
        bind_in(WORKSPACE, "ctrl-4", CloseTab, cx);
        bind_in(WORKSPACE, "alt-right", NextTab, cx);
        bind_in(WORKSPACE, "alt-left", PreviousTab, cx);
        bind_in(WORKSPACE, "alt-insert", NewFile, cx);
        bind_in(WORKSPACE, "ctrl-alt-left", GoBack, cx);
        bind_in(WORKSPACE, "ctrl-shift-n", GoToFile, cx);
        bind_in(WORKSPACE, "ctrl-e", GoToFile, cx);
        bind_in(WORKSPACE, "ctrl-g", GoToLine, cx);
        bind_in(WORKSPACE, "ctrl-alt-s", ChooseTools, cx);
        bind_in(WORKSPACE, "alt-shift-o", RecentFolders, cx);
        bind_in(WORKSPACE, "shift-f9", StartDebugging, cx);
        bind_in(WORKSPACE, "shift-f10", RunProgram, cx);
        bind_in(WORKSPACE, "ctrl-shift-f10", RunTest, cx);
        bind_in(WORKSPACE, "ctrl-shift-f9", DebugTest, cx);
        bind_in(WORKSPACE, "f3", NextMatch, cx);
        bind_in(WORKSPACE, "shift-f3", PreviousMatch, cx);
        bind_in(WORKSPACE, "ctrl-alt-down", NextFound, cx);
        bind_in(WORKSPACE, "ctrl-alt-up", PreviousFound, cx);
        // GNOME keeps those two for itself, also with Shift.
        bind_in(WORKSPACE, "ctrl-alt-pagedown", NextFound, cx);
        bind_in(WORKSPACE, "ctrl-alt-pageup", PreviousFound, cx);
    }
    // Everything else that is pressed in a terminal goes to its program.
    let held = if cx.platform_info().is_mac() { "cmd" } else { "alt" };
    for context in [WORKSPACE, TERMINAL] {
        bind_in(context, &format!("{held}-1"), FilesPanel, cx);
        bind_in(context, &format!("{held}-0"), ChangesPanel, cx);
        bind_in(context, &format!("{held}-3"), SearchPanel, cx);
        bind_in(context, &format!("{held}-4"), TestPanel, cx);
        bind_in(context, &format!("{held}-5"), DebugPanel, cx);
        bind_in(context, &format!("{held}-6"), ProblemsPanel, cx);
        bind_in(context, &format!("{held}-7"), TerminalPanel, cx);
        bind_in(context, &format!("{held}-9"), HistoryPanel, cx);
        // Not Shift+A: on a Mac, the system itself looks up manual pages with that.
        bind_in(context, "secondary-shift-p", AllCommands, cx);
        bind_in(context, "ctrl-tab", NextTab, cx);
        bind_in(context, "ctrl-shift-tab", PreviousTab, cx);
    }
    bind_in(WORKSPACE, "secondary-c", Copy, cx); // For a selection in the small window.
    bind_in(TERMINAL, "ctrl-shift-t", NewTerminal, cx);
    // This comes after Cmd+W for the document, so it wins inside the panel.
    bind_in(TERMINAL, if cx.platform_info().is_mac() { "cmd-w" } else { "ctrl-shift-w" }, CloseTerminal, cx);
    bind_in(TERMINAL, if cx.platform_info().is_mac() { "cmd-c" } else { "ctrl-shift-c" }, Copy, cx);
    bind_in(TERMINAL, if cx.platform_info().is_mac() { "cmd-v" } else { "ctrl-shift-v" }, Paste, cx);
    if !cx.platform_info().is_mac() {
        bind_in(TERMINAL, "shift-insert", Paste, cx);
        // Not `Copy`, which the terminal would take. So without a selection in the small window, the key goes on to the program.
        bind_in(TERMINAL, "ctrl-c", CopyDocumentation, cx);
    }
    bind_in(TERMINAL, "shift-escape", HidePanel, cx);
    bind_in(WORKSPACE, "alt-shift-f10", RunAllTests, cx);
    bind_in(WORKSPACE, "secondary-f2", StopDebugging, cx);
    if !cx.platform_info().is_mac() {
        // KDE keeps Ctrl+F2 for itself.
        bind_in(WORKSPACE, "ctrl-2", StopDebugging, cx);
    }
    bind_in(WORKSPACE, "shift shift", ShiftTwice, cx);
    // Every system sends the sign that Shift makes of a key. Of `.` and `,` that is `>` and `<`, or `:` and `;` in much of Europe. Every
    // keyboard has the plain signs. In a terminal, they are for its program: emacs uses most of them.
    let held = if cx.platform_info().is_mac() { "ctrl" } else { "alt" };
    for sign in [".", ">", ":"] {
        bind_in(WORKSPACE, &format!("{held}-{sign}"), LargerText, cx);
    }
    for sign in [",", "<", ";"] {
        bind_in(WORKSPACE, &format!("{held}-{sign}"), SmallerText, cx);
    }
    for sign in ["/", "?"] {
        bind_in(WORKSPACE, &format!("{held}-{sign}"), NormalText, cx);
    }
    bind_in(WORKSPACE, "secondary-s", Save, cx);
    bind_in(WORKSPACE, "secondary-k", WriteMessage, cx);
    bind_in(WORKSPACE, "secondary-t", Pull, cx);
    bind_in(WORKSPACE, "secondary-shift-k", Push, cx);
    // Ctrl+Shift+` on the keyboards that have the two signs on one key, also on a Mac. Every system sends the sign that Shift makes.
    bind_in(WORKSPACE, "ctrl-~", ChooseBranch, cx);
    bind_in(WORKSPACE, "secondary-f", FindText, cx);
    bind_in(WORKSPACE, "secondary-shift-f", SearchFiles, cx);
    bind_in(WORKSPACE, "secondary-r", ReplaceText, cx);
    bind_in(WORKSPACE, "f2", NextProblem, cx);
    bind_in(WORKSPACE, "secondary-f1", ShowProblem, cx);
    bind_in(WORKSPACE, "alt-enter", ShowFixes, cx);
    bind_in(WORKSPACE, if cx.platform_info().is_mac() { "f1" } else { "ctrl-q" }, ShowDocumentation, cx);
    bind_in(WORKSPACE, "shift-f2", PreviousProblem, cx);
    bind_in(WORKSPACE, "tab", NextButton, cx);
    bind_in(WORKSPACE, "shift-tab", PreviousButton, cx);
}

/// Press Ctrl, press it again and hold it: then each Up or Down adds a caret, until it is let go. On a Mac it is Option.
fn bind_caret_keys(cx: &mut App) {
    let held = if cx.platform_info().is_mac() { "alt" } else { "ctrl" };
    bind(&format!("{held} {held}-up"), AddCaretAbove, cx);
    bind(&format!("{held} {held}-down"), AddCaretBelow, cx);
    bind_in(ADDING_CARETS, &format!("{held}-up"), AddCaretAbove, cx);
    bind_in(ADDING_CARETS, &format!("{held}-down"), AddCaretBelow, cx);
}

/// While a program is paused, these keys go through it, whatever has the keyboard and whatever else they do there.
fn bind_step_keys(cx: &mut App) {
    // Of two elements inside each other, the inner one wins. The second name means everything inside, down to the innermost.
    for context in [PAUSED, &format!("{PAUSED} > !Nothing")] {
        bind_in(context, "f9", Resume, cx);
        if cx.platform_info().is_mac() {
            bind_in(context, "cmd-alt-r", Resume, cx);
        }
        bind_in(context, "f8", StepOver, cx);
        bind_in(context, "f7", StepInto, cx);
        bind_in(context, "shift-f8", StepOut, cx);
    }
}

fn bind(key: &str, action: impl Action, cx: &mut App) {
    bind_in(EDITOR, key, action, cx);
}

fn bind_in(context: &str, key: &str, action: impl Action, cx: &mut App) {
    // No program in a terminal gets a key with Cmd, so the window keeps those.
    let is_with_cmd = cx.platform_info().is_mac() && (key.starts_with("cmd-") || key.starts_with("secondary-"));
    let context = if context == WORKSPACE && is_with_cmd { &format!("{WORKSPACE} || {TERMINAL}") } else { context };
    let context = gpui::KeyBindingContextPredicate::parse(context).expect("the tables hold only valid names");
    let binding = KeyBinding::load(key, Box::new(action), Some(context.into()), false, None, cx);
    cx.bind_keys([binding.expect("the tables hold only valid keys")]);
}
