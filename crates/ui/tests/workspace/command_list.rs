//! The list of all commands, and the menu bar of a Mac, which has the same ones.

use crate::buttons::hears;
use crate::fake::{FOLDER, Fake, Repo, hunk, path};
use crate::screen::{Screen, empty_folder};
use crate::terminals::Story;
use gpui::{ClipboardItem, OperatingSystem, OsAction, OwnedMenuItem, TestAppContext, px, size};
use protocol::{ChangeKind, FileStatus, Side};
use std::collections::BTreeSet;
use ui::NoTerminals;

const LIST: &str = "ctrl-shift-p";

/// Actions with a key that are no commands: they type, move the caret or the choice, or answer. An action that is missing here and in the
/// table of `command_list.rs` makes a test fail.
const NO_COMMANDS: &[&str] = &[
    "editor::Move",
    "editor::Delete",
    "editor::Enter",
    "editor::Tab",
    "editor::Unindent",
    "editor::KeepOneCaret",
    "panel::SelectAbove",
    "panel::SelectBelow",
    "panel::OpenSelected",
    "panel::OpenAside",
    "panel::RemoveSelected",
    "panel::LeavePanel",
    "tree::OpenFolder",
    "tree::CloseFolder",
    "differences::PageAbove",
    "differences::PageBelow",
    "differences::ScrollLeft",
    "differences::ScrollRight",
    "differences::MarkAbove",
    "differences::MarkBelow",
    "workspace::NextButton",
    "workspace::PreviousButton",
    "question::NextAnswer",
    "question::PreviousAnswer",
    "question::NoAnswer",
    // Other keys for "Go to a file…" and for "Copy".
    "moving::ShiftTwice",
    "problems::CopyDocumentation",
];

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
    for os in [OperatingSystem::Linux, OperatingSystem::Windows, OperatingSystem::Mac] {
        let screen = Screen::on(os, Fake::default().connect(), &empty_folder("commands"));
        let commands = commands(&screen.cx);
        let names: BTreeSet<_> = commands.iter().map(|(name, _)| name).collect();
        let actions: BTreeSet<_> = commands.iter().map(|(_, action)| *action).collect();
        assert!(names.len() == commands.len() && actions.len() == commands.len(), "something is there twice");
        let keys = screen.cx.read(|cx| cx.key_bindings());
        let with_key: BTreeSet<_> = keys.borrow().bindings().map(|binding| binding.action().name()).collect();
        let known: BTreeSet<_> = actions.iter().chain(NO_COMMANDS).copied().collect();
        let nameless: Vec<_> = with_key.difference(&known).collect();
        assert!(nameless.is_empty(), "give these a name in `command_list.rs`: {nameless:?}");
        let mut keyless: Vec<_> = known.difference(&with_key).copied().collect();
        keyless.retain(|action| os == OperatingSystem::Mac || *action != "workspace::Quit");
        keyless.retain(|action| os != OperatingSystem::Mac || *action != "problems::CopyDocumentation");
        assert!(keyless.is_empty(), "these have no key on {os:?}: {keyless:?}");
    }
}

/// Opens the list and chooses the command with this name. Returns its key, and why it cannot be done now, as a screen reader hears them.
pub fn choose(screen: &mut Screen, name: &str) -> (String, Option<String>) {
    let is_mac = screen.cx.read(|cx| cx.platform_info().is_mac());
    screen.press_exactly(if is_mac { "cmd-shift-p" } else { LIST });
    screen.type_text(name);
    loop {
        let lines = hears(screen, "ListBoxOption").into_iter();
        let lines: Vec<_> = lines.map(|line| line["label"].as_str().unwrap().to_owned()).collect();
        // A longer name can come first, such as "Search in all files…". It goes on with a small letter, and no key begins with one.
        let key = |line: &String| line.strip_prefix(name)?.strip_prefix(' ').map(String::from);
        let key = lines.iter().filter_map(key).find(|key| !key.starts_with(char::is_lowercase));
        let key = key.unwrap_or_else(|| panic!("{name} is not in the list: {lines:?}"));
        if screen.sees(&format!("chosen:{name}:{key}")) {
            let news = hears(screen, "Status").into_iter().map(|news| news["label"].as_str().unwrap().to_owned());
            let why_not = news.collect::<Vec<_>>().into_iter().find(|news| screen.sees(&format!("news:{news}")));
            return (key, why_not);
        }
        screen.press("down");
    }
}

/// Presses a key as the list writes it.
fn press_written(screen: &mut Screen, key: &str) {
    let key = key.to_lowercase().replace('+', "-").replace("option", "alt");
    let key = key.replace("shift-`", "~").replace("shift-[", "{").replace("shift-]", "}");
    screen.press_exactly(&key);
}

/// A window with two tabs and a changed file. The keyboard is in the text.
fn open(os: OperatingSystem) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", "one\ntwo two\nthree\n"), ("b", "b")]);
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

/// Everything that can be seen and heard in the window, and where the keyboard is.
fn state(fake: &Fake, screen: &mut Screen) -> String {
    fake.settle(screen);
    screen.press_exactly("shift-right"); // It shows where the keyboard is: each place does something else with it.
    screen.fields(); // It has the window drawn for a screen reader.
    let tree = screen.cx.update(|window, _| window.debug_a11y_tree_json()).unwrap();
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let mut heard: Vec<_> = tree["nodes"].as_object().unwrap().values().map(|node| node["aria"].to_string()).collect();
    heard.sort();
    let heard = heard.join("\n");
    let carets = screen.cx.read(|cx| {
        let editor = screen.workspace.read(cx).editor().map(|editor| editor.read(cx).buffer().selections().to_vec());
        format!("{editor:?}")
    });
    let copied = screen.cx.read_from_clipboard().and_then(|item| item.text());
    format!("{:?}\n{carets}\n{copied:?}\n{heard}", screen.texts())
}

/// `go` takes the keyboard to `place`. Then each command is chosen in the list of one window, and its key is pressed in another one.
#[track_caller]
fn compare(os: OperatingSystem, go: &str, place: &str) {
    let in_place = || {
        let (fake, mut screen) = open(os);
        screen.press_exactly(go);
        fake.settle(&mut screen);
        assert!(screen.sees(place), "{place}");
        (fake, screen)
    };
    for (name, action) in commands(&open(os).1.cx) {
        if ["workspace::AllCommands", "workspace::Quit"].contains(&action) {
            continue;
        }
        let (fake, mut screen) = in_place();
        let (key, why_not) = choose(&mut screen, &name);
        screen.press_exactly("enter");
        assert_eq!(screen.sees(&format!("chosen:{name}:{key}")), why_not.is_some(), "{name}: {why_not:?}");
        if why_not.is_some() {
            screen.press_exactly("escape");
        }
        let by_list = state(&fake, &mut screen);
        let (fake, mut screen) = in_place();
        press_written(&mut screen, &key);
        // These keys do something else where their command cannot be done. "New terminal" works everywhere in the list, and the terminal is
        // all that has its key.
        let other_meaning = ["Space", "Delete", "F7", "Cmd+Backspace", "Cmd+W"].contains(&key.as_str());
        let differs = why_not.is_some() && other_meaning || name == "New terminal";
        assert!(differs || state(&fake, &mut screen) == by_list, "{name} ({key}) after {go:?}: {why_not:?}");
    }
}

#[test]
fn a_command_does_in_a_text_what_its_key_does() {
    compare(OperatingSystem::Linux, "escape", "front:a.py");
}

#[test]
fn a_command_does_on_a_mac_what_its_key_does() {
    compare(OperatingSystem::Mac, "escape", "front:a.py");
}

#[test]
fn a_command_does_in_files_what_its_key_does() {
    compare(OperatingSystem::Linux, "alt-1", "tree");
}

#[test]
fn a_command_does_in_changes_what_its_key_does() {
    compare(OperatingSystem::Linux, "alt-0 down down down", "keyboard:change:Changes:a.py:M");
}

#[test]
fn a_command_does_in_the_shown_changes_what_its_key_does() {
    compare(OperatingSystem::Linux, "alt-0 down down down enter", "front:a.py (changes)");
}

/// The bar that finds has a field with some of the keys of a text, and keys of its own.
#[test]
fn a_command_does_in_a_field_what_its_key_does() {
    compare(OperatingSystem::Linux, "ctrl-f", "button:Match case");
}

/// The table there names every key that the list names, for each system.
#[test]
fn the_documentation_has_the_key_of_every_command() {
    let text = include_str!("../../../../docs/look.md");
    let rows: Vec<Vec<_>> = text.lines().map(|line| line.split('|').map(str::trim).collect()).collect();
    for (os, column) in [(OperatingSystem::Linux, 2), (OperatingSystem::Mac, 3)] {
        let keys = |row: &Vec<&str>| row.get(column).map(|keys| keys.replace("\\`", "`")).unwrap_or_default();
        let documented = rows.iter().map(keys).collect::<Vec<_>>().join("\n");
        let (_, mut screen) = open(os);
        let mut missing = Vec::new();
        for (name, action) in commands(&screen.cx) {
            if action == "workspace::Quit" && os != OperatingSystem::Mac {
                continue;
            }
            let (key, _) = choose(&mut screen, &name);
            screen.press_exactly("escape");
            let is_whole = |(at, _): (usize, &str)| {
                let (before, after) = (&documented[..at], &documented[at + key.len()..]);
                !before.ends_with('+') && !after.starts_with(char::is_alphanumeric)
            };
            if !documented.match_indices(key.as_str()).any(is_whole) {
                missing.push(format!("{name}: {key}"));
            }
        }
        assert!(missing.is_empty(), "docs/look.md does not have these for {os:?}: {missing:#?}");
    }
}

#[test]
fn typing_finds_the_words_of_a_name_and_what_can_be_done_comes_first() {
    let (_, mut screen) = open(OperatingSystem::Linux);
    screen.press_exactly(LIST).type_text("FILE new");
    assert!(screen.sees("chosen:New file:Alt+Insert"));
    // "Move to trash" comes first in the table, and works only in Files.
    screen.press_exactly("escape ctrl-shift-p").type_text("move");
    assert!(screen.sees("chosen:Move the lines up:Alt+Shift+Up"));
    let y = |screen: &mut Screen, name| screen.place(name).unwrap().y;
    assert!(
        y(&mut screen, "choice:Move the lines down:Alt+Shift+Down") < y(&mut screen, "choice:Move to trash:Delete")
    );
    // A word that begins so comes before one that only has it inside.
    screen.press_exactly("escape ctrl-shift-p").type_text("ename");
    assert!(screen.sees("chosen:Rename…:Shift+F6"));
    screen.press_exactly("escape ctrl-shift-p").type_text("ch");
    assert!(screen.sees("chosen:Choose the tools…:Ctrl+Alt+S") && screen.sees("choice:Changes:Alt+0"));
    screen.type_text("?");
    assert!(screen.sees("news:No command has this in its name."));
    assert!(screen.press_exactly("enter").sees("picker"));
    screen.press_exactly("escape").type_text("!").shows("one\ntx!wo two\nthree\n");
}

#[test]
fn the_mouse_finds_it_too() {
    let (_, mut screen) = open(OperatingSystem::Linux);
    screen.press_exactly("alt-1").click("button:All commands").type_text("next tab").click("chosen:Next tab:Alt+Right");
    assert!(screen.sees("front:b") && !screen.sees("picker"));
    screen.click("button:All commands").type_text("resume").click("chosen:Resume:F9");
    assert!(screen.sees("news:No program is paused."));
    screen.cx.simulate_resize(size(px(420.0), px(400.0)));
    let (row, frame) = ("chosen:Resume:F9", "picker");
    let [row, frame] = [row, frame].map(|name| screen.cx.debug_bounds(name).unwrap());
    assert!(frame.left() >= px(0.0) && frame.right() <= px(420.0) && row.right() < frame.right());
}

/// A box that is open gives its place to the list, and a field for a name does not come back.
#[test]
fn the_keyboard_goes_back_to_what_had_it_before_all_boxes() {
    let (fake, mut screen) = open(OperatingSystem::Linux);
    screen
        .press_exactly("ctrl-e ctrl-shift-p")
        .type_text("duplicate")
        .press_exactly("enter")
        .shows("one\ntxwo two\ntxwo two\nthree\n");
    screen
        .press_exactly("alt-1 shift-f6")
        .type_text("other")
        .press_exactly(LIST)
        .type_text("undo")
        .press_exactly("enter");
    screen.shows("one\ntxwo two\nthree\n");
    screen
        .press_exactly("shift-f6")
        .type_text("other")
        .press_exactly(LIST)
        .type_text("undo")
        .press_exactly("enter")
        .shows("one\ntwo two\nthree\n");
    // The tab is closed by the end of a save while the list is open.
    screen.type_text("y").press_exactly("ctrl-s ctrl-f4 ctrl-shift-p").type_text("new file");
    fake.work(&mut screen);
    assert!(!screen.sees("front:a.py") && screen.press_exactly("enter").sees("front:Untitled"));
}

/// What has changed since the list was made counts.
#[test]
fn a_command_that_became_impossible_says_so() {
    let (fake, mut screen) = open(OperatingSystem::Linux);
    screen
        .press_exactly("alt-right ctrl-f4")
        .type_text("y")
        .press_exactly("ctrl-s ctrl-f4 ctrl-shift-p")
        .type_text("go to a line");
    fake.work(&mut screen);
    screen.press_exactly("enter");
    assert!(screen.sees("news:No text is in front.") && screen.sees("chosen:Go to a line…:Ctrl+G"));
}

/// The bar of a question or a click elsewhere ends the list, and a question keeps its keys.
#[test]
fn a_question_has_no_list() {
    let (_, mut screen) = open(OperatingSystem::Linux);
    screen.press_exactly("ctrl-f4 ctrl-shift-p");
    assert!(screen.sees("button:Discard") && !screen.sees("picker"));
    screen.press_exactly("escape").press_exactly(LIST);
    assert!(screen.sees("picker"));
    assert!(!screen.cx.simulate_close());
    assert!(screen.sees("button:Discard") && !screen.sees("picker"));
}

#[test]
fn what_is_missing_is_named_and_what_is_there_can_be_used() {
    let (fake, mut screen) = open(OperatingSystem::Linux);
    let why_not = |screen: &mut Screen, name| {
        let why_not = choose(screen, name).1;
        screen.press_exactly("escape");
        why_not.unwrap_or_default()
    };
    assert_eq!(why_not(&mut screen, "Go back"), "There is no place to go back to.");
    screen.press_exactly("ctrl-g").type_text("3").press_exactly("enter");
    choose(&mut screen, "Go back");
    screen.press_exactly("enter ctrl-z").type_text("!").shows("one\nt!wo two\nthree\n");
    // Only the tree is left.
    screen.press_exactly("ctrl-z ctrl-4 ctrl-4 down");
    assert!(!screen.sees("front:a.py") && !screen.sees("front:b"));
    assert_eq!(why_not(&mut screen, "Copy path"), "");
    assert_eq!(why_not(&mut screen, "Copy"), "This works where something is selected.");
    assert_eq!(why_not(&mut screen, "Complete"), "This works while the keyboard is in the text of a tab.");
    // And now the changes of a file, which are no text, but a tab.
    screen.press_exactly("alt-0 down down down enter");
    fake.settle(&mut screen);
    assert_eq!(why_not(&mut screen, "Close the tab"), "");
    assert_eq!(why_not(&mut screen, "Save"), "No text is in front.");
}

/// Without a folder, the list is above Home, and leaves it as it was.
#[test]
fn it_opens_above_home_too() {
    let fake = Fake::default();
    let mut screen = Screen::empty(fake.connect(), &empty_folder("commands"));
    let workspace = screen.workspace.clone();
    screen.cx.update(|window, cx| workspace.update(cx, |workspace, cx| workspace.open_last_folder(window, cx)));
    screen.wait_until_sees("button:Open…", true);
    for (name, reason) in [
        ("Save", Some("No text is in front.")),
        ("Files", Some("No folder is open.")),
        ("New file", Some("No folder is open.")),
        ("New terminal", Some("No folder is open.")),
        ("Close the tab", Some("No tab is open.")),
        ("Copy path", Some("No file is in front.")),
        ("Choose the tools…", Some("No file is in front whose tools can be chosen.")),
        ("Stop", Some("Nothing is running.")),
        ("Larger letters", None),
    ] {
        assert_eq!(choose(&mut screen, name).1.as_deref(), reason, "{name}");
        assert!(screen.sees("button:Open…"), "Home is still there");
        screen.press("escape");
        screen.type_text("!").press("backspace"); // It goes into the field of Home.
    }
}

/// A program there gets no Ctrl+Shift+P, and "Copy" has another key.
#[test]
fn a_command_works_in_a_terminal() {
    let (mut story, id) = Story::with_shell();
    for (name, key) in [("Copy", "Ctrl+Shift+C"), ("Paste", "Ctrl+Shift+V"), ("Hide the panel", "Shift+Escape")] {
        let (shown, why_not) = choose(&mut story.screen, name);
        assert!(why_not.is_none() && (shown == key || cfg!(target_os = "macos")), "{name}: {shown} {why_not:?}");
        story.screen.press("escape");
    }
    story.screen.cx.write_to_clipboard(ClipboardItem::new_string("ls".into()));
    choose(&mut story.screen, "Paste");
    story.screen.press("enter");
    story.fake.take_messages();
    assert_eq!(story.typed(id), "ls");
    choose(&mut story.screen, "Close the terminal");
    story.screen.press("enter");
    story.fake.work(&mut story.screen);
    assert!(!story.sees("lower panel"));
}

#[test]
fn without_terminals_none_can_be_opened() {
    let (fake, mut screen) = open(OperatingSystem::Windows);
    screen.cx.update(|_, cx| cx.set_global(NoTerminals));
    for name in ["Terminal", "New terminal"] {
        assert_eq!(choose(&mut screen, name).1.as_deref(), Some("There is no terminal on Windows yet."));
        screen.press_exactly("enter escape");
    }
    fake.take_messages();
    assert!(fake.terminals().is_empty());
}

/// Nobody holds Ctrl there, so nobody lets go of it either.
#[test]
fn a_caret_from_the_list_does_not_begin_to_add_more() {
    let (_, mut screen) = open(OperatingSystem::Linux);
    choose(&mut screen, "Add a caret below");
    screen.press_exactly("enter").press_exactly("ctrl-down").type_text("!").shows("one\ntx!wo two\nth!ree\n");
}

#[test]
fn quit_on_a_mac_closes_the_window_after_its_questions() {
    let (_, mut screen) = open(OperatingSystem::Mac);
    screen.press_exactly("cmd-q");
    assert!(screen.is_open());
    screen.click("button:Discard");
    assert!(!screen.is_open());
    let mut screen = Screen::on(OperatingSystem::Mac, Fake::default().connect(), &empty_folder("commands"));
    screen.press_exactly("cmd-q");
    assert!(!screen.is_open());
}

/// Nobody has looked at it on a Mac. So at least what macOS makes the bar from must be right.
#[test]
fn the_menu_bar_has_the_usual_menus() {
    let (_, screen) = open(OperatingSystem::Mac);
    let menus = screen.cx.read(|cx| cx.get_menus()).unwrap();
    let names: Vec<_> = menus.iter().map(|menu| menu.name.as_ref()).collect();
    assert_eq!(names, ["superedit", "File", "Edit", "View", "Go", "Git", "Run", "Window"]);
    // A dialog of the system gets these from the menu. With the wrong one, Cmd+V there would change the text behind it.
    let items = menus.into_iter().flat_map(|menu| menu.items);
    let for_dialogs: Vec<_> = items
        .filter_map(|item| match item {
            OwnedMenuItem::Action { name, os_action: Some(known), .. } => Some((name, known)),
            _ => None,
        })
        .collect();
    let known = [("Cut", OsAction::Cut), ("Copy", OsAction::Copy), ("Paste", OsAction::Paste)];
    let known =
        known.into_iter().chain([("Select all", OsAction::SelectAll)]).map(|(name, known)| (name.into(), known));
    assert!(for_dialogs == known.collect::<Vec<(String, _)>>());
}
