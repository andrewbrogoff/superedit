//! The list of all commands, and the menu bar of a Mac, which has the same ones.

use crate::buttons::hears;
use crate::fake::{FOLDER, Fake, Repo, hunk, path};
use crate::screen::{Screen, empty_folder};
use crate::terminals::{Story, started};
use gpui::{
    ClipboardItem,
    OperatingSystem::{self, Linux, Mac},
    OsAction, OwnedMenuItem, TestAppContext,
};
use protocol::{ChangeKind, Event, FileStatus, Side};
use std::collections::BTreeSet;
use ui::NoTerminals;

const TEXT: &str = "one\ntwo two\nthree\n";

/// Actions with a key that are no commands: they type, move the caret or the choice, or answer. An action that is missing here and in the
/// table of `command_list.rs` makes a test fail.
const NO_COMMANDS: &str = "editor::Move editor::Delete editor::Enter editor::Tab editor::Unindent editor::KeepOneCaret \
    panel::SelectAbove panel::SelectBelow panel::OpenSelected panel::OpenAside panel::RemoveSelected panel::LeavePanel \
    tree::OpenFolder tree::CloseFolder differences::PageAbove differences::PageBelow differences::ScrollLeft \
    differences::ScrollRight differences::MarkAbove differences::MarkBelow workspace::NextButton \
    workspace::PreviousButton question::NextAnswer question::PreviousAnswer question::NoAnswer \
    moving::ShiftTwice problems::CopyDocumentation"; // Other keys for "Go to a file…" and for "Copy".

/// The names and the actions of all commands, as the menu bar has them.
fn commands(cx: &TestAppContext) -> Vec<(String, &'static str)> {
    let items = cx.read(|cx| cx.get_menus()).unwrap().into_iter().flat_map(|menu| menu.items);
    let command = |item| match item {
        OwnedMenuItem::Action { name, action, .. } => (name, action.name()),
        _ => panic!("the menus hold only commands"),
    };
    items.map(command).collect()
}

#[test]
fn every_action_with_a_key_is_in_the_list_once() {
    for os in [Linux, OperatingSystem::Windows, Mac] {
        let screen = Screen::on(os, Fake::default().connect(), &empty_folder("commands"));
        let commands = commands(&screen.cx);
        let names: BTreeSet<_> = commands.iter().map(|(name, _)| name).collect();
        let actions: BTreeSet<_> = commands.iter().map(|(_, action)| *action).collect();
        assert!(names.len() == commands.len() && actions.len() == commands.len(), "something is there twice");
        let keys = screen.cx.read(|cx| cx.key_bindings());
        let with_key: BTreeSet<_> = keys.borrow().bindings().map(|binding| binding.action().name()).collect();
        let known: BTreeSet<_> = actions.iter().copied().chain(NO_COMMANDS.split(' ')).collect();
        let nameless: Vec<_> = with_key.difference(&known).collect();
        assert!(nameless.is_empty(), "give these a name in `command_list.rs`: {nameless:?}");
        let mut keyless: Vec<_> = known.difference(&with_key).copied().collect();
        keyless.retain(|action| os == Mac || !["workspace::Hide", "workspace::Quit"].contains(action));
        keyless.retain(|action| os != Mac || *action != "problems::CopyDocumentation");
        assert!(keyless.is_empty(), "these have no key on {os:?}: {keyless:?}");
    }
}

/// Opens the list and types the whole name of a command. Returns its key and why it cannot be done now, as a screen reader hears them.
#[track_caller]
fn choose(screen: &mut Screen, name: &str) -> (String, Option<String>) {
    let is_mac = screen.cx.read(|cx| cx.platform_info().is_mac());
    screen.press_exactly(if is_mac { "cmd-shift-p" } else { "ctrl-shift-p" });
    screen.type_text(name);
    let lines = hears(screen, "ListBoxOption");
    let key = |line: &serde_json::Value| {
        let key = line["label"].as_str().unwrap().strip_prefix(name).filter(|_| line["selected"] == true)?;
        Some((key.trim().to_owned(), line["description"].as_str().map(String::from)))
    };
    lines.iter().find_map(key).unwrap_or_else(|| panic!("{name} is not the first line: {lines:?}"))
}

/// Runs a command from the list.
#[track_caller]
pub fn run(screen: &mut Screen, name: &str) {
    assert_eq!(choose(screen, name).1, None, "{name}");
    screen.press("enter");
}

/// Why a command cannot be done here, or nothing.
#[track_caller]
pub fn why_not(screen: &mut Screen, name: &str) -> String {
    let (_, why_not) = choose(screen, name);
    screen.press("escape");
    why_not.unwrap_or_default()
}

/// A window with two tabs and a changed file. The keyboard is in the text, behind an `x` that was typed.
fn open(os: OperatingSystem) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", TEXT), ("b", "b")]);
    let changed = FileStatus { path: path("a.py"), staged: None, unstaged: Some(ChangeKind::Modified) };
    let mut repo = Repo { branch: "main".into(), files: vec![changed], ..Repo::default() };
    *repo.hunks(&path("a.py"), Side::Unstaged) = vec![hunk(0, 0, " one\n-2\n+two two\n three"), hunk(9, 9, "-x")];
    fake.state().repo = Some(repo);
    let mut screen = Screen::on(os, fake.connect(), &empty_folder("commands"));
    screen.open_folder(FOLDER);
    screen.click("button:Trust");
    fake.settle(&mut screen);
    for name in ["tree:b", "tree:a.py"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.press_exactly("down right");
    screen.type_text("x");
    fake.settle(&mut screen);
    (fake, screen)
}

#[test]
fn a_command_does_what_its_name_says() {
    for (name, text) in [
        ("Undo", "one\nt!wo two\nthree\n"),
        ("Comment the lines", "one\n# txwo two\nth!ree\n"),
        ("Delete the lines", "one\n!three\n"),
        ("Duplicate the line or selection", "one\ntxwo two\ntx!wo two\nthree\n"),
        ("Start a line below", "one\ntxwo two\n!\nthree\n"),
        ("Move the lines up", "tx!wo two\none\nthree\n"),
        ("Select all", "!"),
        // Nobody holds Ctrl there. Otherwise nobody would let go of it, and the next Ctrl+Down would add another caret.
        ("Add a caret below", "one\ntx!wo two\nth!ree\n"),
    ] {
        let (_, mut screen) = open(Linux);
        run(&mut screen, name);
        screen.press_exactly("ctrl-down");
        screen.type_text("!").shows(text);
    }
}

/// What can be seen after a command, from several places.
#[test]
fn a_command_goes_where_the_keyboard_was() {
    let change = "alt-0 down down down";
    for (keys, name, sees) in [
        ("escape", "Next tab", "front:b"),
        ("escape", "Find…", "find"),
        (change, "Stage or unstage", "change:Staged:a.py:M"),
        ("escape", "Undo changes since the last commit…", "front:a.py (last commit)"),
        (&format!("{change} enter"), "Next change", "keyboard:Change 2 of 2, line 10"),
        ("ctrl-f shift-x", "Match case", "find says:No matches"),
    ] {
        let (fake, mut screen) = open(Linux);
        screen.press_exactly(keys);
        fake.settle(&mut screen);
        run(&mut screen, name);
        fake.settle(&mut screen);
        assert!(screen.sees(sees), "{name}");
    }
}

/// The line of the table there that has the key of a command also has a word of its name.
#[test]
fn the_documentation_has_the_key_of_every_command() {
    let text = include_str!("../../../../docs/look.md");
    let rows: Vec<Vec<_>> = text.lines().map(|line| line.split('|').map(str::trim).collect()).collect();
    for (os, column) in [(Linux, 2), (Mac, 3)] {
        let (_, mut screen) = open(os);
        let mut missing = Vec::new();
        let has_key = |(name, _): &(String, _)| os == Mac || !name.ends_with(" superedit");
        for (name, _) in commands(&screen.cx).into_iter().filter(has_key) {
            let (key, _) = choose(&mut screen, &name);
            screen.press_exactly("escape");
            let has_word = |word: &str| word.len() > 2 && word != "the" && name.to_lowercase().contains(word);
            let is_there = |row: &Vec<&str>| {
                let Some(keys) = row.get(column) else { return false };
                let signs = [("\\`", "`"), (", or ", ", "), (" or ", ", "), (" (", ", ("), (";", ",")];
                let keys = signs.iter().fold(keys.to_string(), |keys, (sign, comma)| keys.replace(sign, comma));
                format!(", {keys}, ").contains(&format!(", {key}, "))
                    && row[1].to_lowercase().split([' ', ',', ':', ';']).any(has_word)
            };
            if !key.is_empty() && !rows.iter().any(is_there) {
                missing.push(format!("{name}: {key}"));
            }
        }
        assert!(missing.is_empty(), "docs/look.md does not have these for {os:?}: {missing:#?}");
    }
}

#[test]
fn typing_finds_the_words_of_a_name_and_what_can_be_done_comes_first() {
    let (_, mut screen) = open(Linux);
    for (typed, chosen) in [
        ("FILE new", "New file:Alt+Insert"),
        // "Move to trash" comes first in the table, and works only in Files.
        ("move", "Move the lines up:Alt+Shift+Up"),
        // "Uses of the name" comes later, because there it is inside a word.
        ("ename", "Rename…:Shift+F6"),
        // A whole name comes before all others.
        ("copy", "Copy:Ctrl+C"),
        ("debug", "Debug:Shift+F9"),
        ("SEARCH ", "Search:Alt+3"),
        ("commit", "Commit:Ctrl+Enter"),
        ("find", "Find…:Ctrl+F"),
    ] {
        screen.press_exactly("escape ctrl-shift-p");
        screen.type_text(typed);
        assert!(screen.sees(&format!("chosen:{chosen}")), "{typed}");
    }
    screen.type_text("?");
    assert!(screen.sees("news:No command has this in its name."));
}

#[test]
fn the_mouse_finds_it_too() {
    let (_, mut screen) = open(Linux);
    screen.press_exactly("alt-1");
    screen.click("button:All commands").type_text("next tab").click("chosen:Next tab:Alt+Right");
    assert!(screen.sees("front:b") && !screen.sees("picker"));
    screen.press_exactly("ctrl-e"); // Another box makes room.
    screen.click("button:All commands").type_text("resume").click("chosen:Resume:F9");
    assert!(screen.sees("news:No program is paused."));
}

#[test]
fn without_terminals_none_can_be_opened() {
    let (_, mut screen) = open(OperatingSystem::Windows);
    screen.cx.update(|_, cx| cx.set_global(NoTerminals));
    for name in ["Terminal", "New terminal"] {
        assert_eq!(why_not(&mut screen, name), "There is no terminal on Windows yet.");
    }
}

#[test]
fn quit_on_a_mac_closes_the_window_after_its_questions() {
    let (_, mut screen) = open(Mac);
    screen.press_exactly("cmd-q");
    assert!(screen.is_open());
    screen.click("button:Discard");
    assert!(!screen.is_open());
}

/// Nobody has looked at it on a Mac. A dialog of the system gets these from the menu: with the wrong one, Cmd+V there would change the text
/// behind it.
#[test]
fn the_menu_bar_has_the_commands_for_dialogs_of_a_mac() {
    let (_, screen) = open(Mac);
    let items = screen.cx.read(|cx| cx.get_menus()).unwrap().into_iter().flat_map(|menu| menu.items);
    let known = items.filter_map(|item| match item {
        OwnedMenuItem::Action { name, os_action: Some(known), .. } => Some((name, known)),
        _ => None,
    });
    let wanted = [OsAction::Cut, OsAction::Copy, OsAction::Paste, OsAction::SelectAll];
    let wanted = ["Cut", "Copy", "Paste", "Select all"].map(String::from).into_iter().zip(wanted);
    assert!(known.eq(wanted));
}

/// A field for a name keeps what is in it, and the command is for the field.
#[test]
fn a_command_changes_the_name_that_is_written_and_not_the_text_behind_it() {
    for go in ["escape", "alt-1"] {
        let (fake, mut screen) = open(Linux);
        let before = screen.text();
        screen.press_exactly(go);
        screen.press_exactly("shift-f6");
        screen.type_text("new");
        let field = |screen: &mut Screen| screen.fields().into_iter().find(|[_, _, text]| text.contains("new"));
        assert!(field(&mut screen).is_some(), "{go}");
        run(&mut screen, "Undo");
        fake.settle(&mut screen);
        assert!(field(&mut screen).is_none(), "{go}");
        screen.type_text("new");
        run(&mut screen, "Select all");
        run(&mut screen, "Cut");
        let cut = screen.cx.read_from_clipboard().and_then(|item| item.text()).unwrap();
        assert!(cut.contains("new") && screen.text() == before, "{go}: {cut}");
    }
}

/// The list does not open above a question or another box. That would be gone afterwards.
#[test]
fn another_box_stays() {
    let (_, mut screen) = open(Linux);
    screen.press_exactly("ctrl-f4 ctrl-shift-p");
    assert!(screen.sees("button:Discard") && !screen.sees("picker"));
    screen.press_exactly("escape ctrl-e");
    screen.type_text("b").press_exactly("ctrl-shift-p enter");
    assert!(screen.sees("front:b"));
}

#[test]
fn what_is_missing_is_named() {
    let (fake, mut screen) = open(Linux);
    assert_eq!(why_not(&mut screen, "Go back"), "There is no place to go back to.");
    assert_eq!(why_not(&mut screen, "Next found line"), "There is no found line to go to.");
    screen.press_exactly("ctrl-g");
    screen.type_text("3").press_exactly("enter");
    run(&mut screen, "Go back");
    screen.type_text("!").shows("one\ntx!wo two\nthree\n");
    // Nothing but the changes of a file, which are a tab and no text.
    screen.press_exactly("ctrl-z ctrl-z ctrl-4 ctrl-4 alt-0 down down down enter");
    fake.settle(&mut screen);
    assert!(screen.sees("front:a.py (changes)"));
    for (name, reason) in [
        ("Close the tab", ""),
        ("Set or remove a breakpoint", "This works while the keyboard is in the text of a tab."),
        ("Go to a line…", "No text is in front."),
        ("Complete", "This works while the keyboard is in the text of a tab."),
    ] {
        assert_eq!(why_not(&mut screen, name), reason, "{name}");
    }
    // The line of a whole group.
    screen.press_exactly("alt-0 up up");
    assert_eq!(why_not(&mut screen, "Stage or unstage"), "");
    assert_ne!(why_not(&mut screen, "Undo changes since the last commit…"), "");
    screen.press_exactly("down down");
    assert_eq!(why_not(&mut screen, "Undo changes since the last commit…"), "");
    let fake = Fake::default();
    let mut screen = Screen::on(Linux, fake.connect(), &empty_folder("commands"));
    screen.open_folder(FOLDER);
    screen.click("button:Do not trust");
    fake.settle(&mut screen);
    assert!(screen.sees("empty folder"));
    for name in ["Copy path", "Rename…", "Move to trash", "Leave out of the history…", "Copy", "Push"] {
        assert_ne!(why_not(&mut screen, name), "", "{name}");
    }
    assert_eq!(why_not(&mut screen, "Copy path"), "Nothing is chosen in Files.");
    screen.press_exactly("alt-6");
    assert_ne!(why_not(&mut screen, "Fix the problem…"), "");
    screen.press_exactly("alt-0");
    for name in ["Commit", "Stage or unstage"] {
        assert_ne!(why_not(&mut screen, name), "", "{name}");
    }
}

/// A save that was slow ends, and the tab with the keyboard closes behind the list.
#[test]
fn a_command_still_works_if_the_tab_behind_the_list_has_closed() {
    let (fake, mut screen) = open(Linux);
    screen.press_exactly("ctrl-s ctrl-f4 ctrl-shift-p");
    screen.type_text("new file");
    fake.work(&mut screen);
    assert!(screen.sees("front:b"));
    screen.press_exactly("enter");
    screen.type_text("first");
    assert_eq!(screen.texts(), ["b", "first"]);

    let (fake, mut screen) = open(Linux);
    screen.press_exactly("ctrl-s ctrl-f4 ctrl-shift-p");
    screen.type_text("close the tab");
    fake.work(&mut screen);
    screen.press_exactly("enter escape");
    assert_eq!(screen.texts(), ["b"]);
}

/// Its program gets most keys. So a command that has one of them elsewhere is without a key here.
#[test]
fn a_terminal_has_its_own_tabs_and_keys() {
    let (mut story, id) = Story::with_shell();
    for (name, key, reason) in [
        ("Copy", "Ctrl+Shift+C", ""),
        ("Copy path", "", ""),
        ("Next tab", "Ctrl+Tab", "There is no other tab."),
        ("Close the tab", "Ctrl+F4", "This does not work while the keyboard is in a terminal."),
    ] {
        let (shown, why_not) = choose(&mut story.screen, name);
        assert_eq!(why_not.unwrap_or_default(), reason, "{name}");
        assert!(shown == key || cfg!(target_os = "macos"), "{name}: {shown}");
        story.screen.press("escape");
    }
    story.screen.cx.write_to_clipboard(ClipboardItem::new_string("ls".into()));
    run(&mut story.screen, "Paste");
    story.fake.take_messages();
    assert_eq!(story.typed(id), "ls");
    run(&mut story.screen, "New terminal");
    let second = story.answer(started());
    run(&mut story.screen, "Next tab");
    story.screen.type_text("first");
    run(&mut story.screen, "Next tab");
    story.screen.type_text("second");
    assert_eq!((story.typed(id), story.typed(second)), ("lsfirst".into(), "second".into()));
    // The shell ends while the list is open.
    choose(&mut story.screen, "Close the tab");
    story.say(Event::TerminalEnded { id: second, code: Some(1), reason: String::new() });
    story.screen.press("enter escape");
    assert_eq!(story.screen.texts(), [crate::terminals::TEXT]);
}
