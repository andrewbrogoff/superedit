//! The keyboard: which key does what.
//!
//! GPUI looks up a pressed key in these tables and sends the action to the editor that has the focus. A key that is not here
//! types its character, see `input.rs`.
//!
//! An element inside another one comes first. So Tab types spaces in the editor, and moves to the next button everywhere else.

use gpui::{Action, App, KeyBinding, actions};
use text::Motion;

// Where keys work: an element with this name must have the focus, or something inside it.
pub(crate) const EDITOR: &str = "Editor";
pub(crate) const TREE: &str = "Tree";
pub(crate) const WORKSPACE: &str = "Workspace";
pub(crate) const QUESTION: &str = "Question";

actions!(editor, [Enter, Tab, Undo, Redo, SelectAll, Copy, Cut, Paste, AddCaretAbove, AddCaretBelow, KeepOneCaret]);
actions!(tree, [SelectAbove, SelectBelow, OpenSelected, OpenFolder, CloseFolder]);
actions!(workspace, [Save, NewFile, CloseTab, NextTab, PreviousTab, SwitchFocus, NextButton, PreviousButton]);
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

/// Sets all keys. Call this once, when the program starts.
pub fn bind_keys(cx: &mut App) {
    bind_editor_keys(cx);

    bind_in(TREE, "up", SelectAbove, cx);
    bind_in(TREE, "down", SelectBelow, cx);
    bind_in(TREE, "right", OpenFolder, cx);
    bind_in(TREE, "left", CloseFolder, cx);
    bind_in(TREE, "enter", OpenSelected, cx);
    bind_in(TREE, "escape", SwitchFocus, cx);

    bind_in(WORKSPACE, "secondary-s", Save, cx);
    bind_in(WORKSPACE, "secondary-n", NewFile, cx);
    bind_in(WORKSPACE, "secondary-w", CloseTab, cx);
    bind_in(WORKSPACE, "secondary-0", SwitchFocus, cx);
    bind_in(WORKSPACE, "ctrl-tab", NextTab, cx);
    bind_in(WORKSPACE, "ctrl-shift-tab", PreviousTab, cx);
    bind_in(WORKSPACE, "tab", NextButton, cx);
    bind_in(WORKSPACE, "shift-tab", PreviousButton, cx);

    for (key, back_key) in [("tab", "shift-tab"), ("right", "left"), ("down", "up")] {
        bind_in(QUESTION, key, NextAnswer, cx);
        bind_in(QUESTION, back_key, PreviousAnswer, cx);
    }
    bind_in(QUESTION, "escape", NoAnswer, cx);
}

fn bind_editor_keys(cx: &mut App) {
    let mac = cx.platform_info().is_mac();
    for (key, motion) in MOTIONS.iter().chain(if mac { MAC_MOTIONS } else { OTHER_MOTIONS }) {
        bind(key, Move { motion: *motion, extend: false }, cx);
        bind(&format!("shift-{key}"), Move { motion: *motion, extend: true }, cx);
    }

    bind("backspace", Delete(Motion::Left), cx);
    // Often pressed by mistake for Backspace while typing capitals.
    bind("shift-backspace", Delete(Motion::Left), cx);
    bind("delete", Delete(Motion::Right), cx);
    let word = if mac { "alt" } else { "ctrl" };
    bind(&format!("{word}-backspace"), Delete(Motion::WordLeft), cx);
    bind(&format!("{word}-delete"), Delete(Motion::WordRight), cx);

    bind("enter", Enter, cx);
    bind("shift-enter", Enter, cx);
    bind("tab", Tab, cx);
    // "secondary" is Command on a Mac, and Ctrl elsewhere.
    bind("secondary-z", Undo, cx);
    bind("secondary-shift-z", Redo, cx);
    bind("secondary-a", SelectAll, cx);
    bind("secondary-c", Copy, cx);
    bind("secondary-x", Cut, cx);
    bind("secondary-v", Paste, cx);
    bind("escape", KeepOneCaret, cx);
    if mac {
        bind("cmd-alt-up", AddCaretAbove, cx);
        bind("cmd-alt-down", AddCaretBelow, cx);
    } else {
        bind("ctrl-y", Redo, cx);
        bind("ctrl-alt-up", AddCaretAbove, cx);
        bind("ctrl-alt-down", AddCaretBelow, cx);
        // Many Linux desktops keep the two above for themselves.
        bind("alt-shift-up", AddCaretAbove, cx);
        bind("alt-shift-down", AddCaretBelow, cx);
    }
}

fn bind(key: &str, action: impl Action, cx: &mut App) {
    bind_in(EDITOR, key, action, cx);
}

fn bind_in(context: &str, key: &str, action: impl Action, cx: &mut App) {
    let context = gpui::KeyBindingContextPredicate::parse(context).expect("a plain name");
    let binding = KeyBinding::load(key, Box::new(action), Some(context.into()), false, None, cx);
    cx.bind_keys([binding.expect("the tables hold only valid keys")]);
}
