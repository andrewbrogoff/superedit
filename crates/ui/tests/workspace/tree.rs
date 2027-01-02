//! The file tree and the tabs, with keys and clicks.

use crate::fake::{FOLDER, Fake, path};
use crate::place::open_last;
use crate::screen::{Screen, empty_folder};
use crate::state_files::leave;
use crate::trash::TRASH;
use gpui::{Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};
use protocol::{Request, ToBackend};
use std::path::PathBuf;

const FILES: &[(&str, &str)] =
    &[("src/lib.rs", "lib"), ("src/parts/lib.rs", "part"), ("src/parts/two.rs", "two"), ("a.txt", "a"), ("b.txt", "b")];

/// Which folders were listed since the last call.
fn listed(fake: &Fake) -> Vec<String> {
    let received = std::mem::take(&mut fake.state().received);
    let folder = |message| match message {
        ToBackend::Request { body: Request::ReadDir { path }, .. } => Some(path),
        _ => None,
    };
    received.into_iter().filter_map(folder).collect()
}

#[test]
fn a_folder_is_listed_when_it_is_opened_and_when_it_changes() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("tree"));
    assert!(screen.sees("tree:src") && screen.sees("tree:a.txt") && !screen.sees("tree:parts"));
    assert!(listed(&fake).iter().all(|folder| folder == FOLDER), "only what can be seen is listed");

    screen.double_click("tree:src");
    fake.work(&mut screen);
    assert!(screen.sees("tree:parts") && screen.sees("tree:lib.rs") && !screen.sees("tree:two.rs"));
    assert_eq!(listed(&fake), [path("src")]);

    fake.write("src/new.rs", Some(""));
    fake.write("src/lib.rs", None);
    fake.write("src/parts/three.rs", Some("")); // Nobody can see this folder.
    fake.work(&mut screen);
    assert!(screen.sees("tree:new.rs") && !screen.sees("tree:lib.rs"));
    assert!(!listed(&fake).contains(&path("src/parts")));

    screen.double_click("tree:src");
    assert!(!screen.sees("tree:parts") && screen.sees("tree:a.txt"));
}

#[test]
fn the_tree_and_the_tabs_show_where_one_is() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("tree"));
    for name in ["tree:src", "tree:parts", "tree:two.rs", "tree:b.txt"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    assert!(screen.sees("front:b.txt") && screen.sees("behind:two.rs"));
    assert!(screen.sees("name:b.txt"), "the keyboard is in the document");
    screen.press("alt-1");
    assert!(screen.sees("keyboard:b.txt") && screen.sees("name:src"));
    let [src, parts, two] = ["name:src", "name:parts", "name:two.rs"].map(|name| screen.place(name).unwrap().x);
    assert_eq!(
        (parts - src, two - parts),
        (gpui::px(14.0), gpui::px(14.0)),
        "what is in a folder is further to the right"
    );
}

#[test]
fn one_click_selects_and_two_open() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("tree"));
    screen.click("tree:a.txt");
    fake.work(&mut screen);
    assert!(screen.texts().is_empty() && screen.sees("keyboard:a.txt"));
    screen.click("tree:src");
    assert!(listed(&fake).iter().all(|folder| folder == FOLDER) && screen.sees("keyboard:src"));

    screen.double_click("tree:b.txt");
    fake.work(&mut screen);
    screen.type_text("!").shows("!b").double_click("tree:src");
    fake.work(&mut screen);
    assert!(screen.sees("tree:lib.rs"));
    screen.double_click("tree:src");
    assert!(!screen.sees("tree:lib.rs"));
}

#[test]
fn the_arrow_opens_and_closes_a_folder_with_one_click() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("tree"));
    screen.double_click("tree:a.txt");
    fake.work(&mut screen);
    screen.click("arrow:src");
    fake.work(&mut screen);
    assert!(screen.sees("tree:lib.rs") && screen.sees("keyboard:src"), "it also selects the folder");
    screen.click("arrow:src");
    assert!(!screen.sees("tree:lib.rs"));
    screen.double_click("arrow:src");
    fake.work(&mut screen);
    assert!(!screen.sees("tree:lib.rs"), "opened and closed again");
    screen.double_click("arrow:b.txt"); // A file has none, so this is a part of its line.
    fake.work(&mut screen);
    screen.shows("b");
}

/// While the button is down, another program adds a file, and another line is under the mouse.
#[test]
fn a_click_that_began_on_another_line_does_nothing() {
    let fake = Fake::with_files(&[("b/inside", ""), ("c.txt", "c")]);
    let mut screen = fake.open(&empty_folder("tree"));
    for name in ["tree:c.txt", "tree:b", "arrow:b"] {
        let folder = format!("a{}", name.len());
        screen.click_during(name, |screen| {
            for file in ["/inside", ".txt"] {
                fake.write(&format!("{folder}{file}"), Some(""));
            }
            fake.work(screen);
            assert!(screen.sees(&format!("tree:{folder}")));
        });
        fake.work(&mut screen);
        for other in [&folder, "b", "c.txt"] {
            assert!(!screen.sees(&format!("keyboard:{other}")), "{other} after a click on {name}");
        }
        assert!(!screen.sees("tree:inside"));
        for file in ["/inside", ".txt"] {
            fake.write(&format!("{folder}{file}"), None);
        }
        fake.work(&mut screen);
        assert!(!screen.sees(&format!("tree:{folder}")));
    }
    screen.click_during("tree:c.txt", |screen| {
        fake.write("d.txt", Some(""));
        fake.work(screen);
    });
    assert!(screen.sees("tree:d.txt") && screen.sees("keyboard:c.txt"), "what changes elsewhere does not matter");
}

/// Another program adds a file between the two clicks, or while the button is down for the first one.
#[test]
fn a_double_click_opens_only_what_both_clicks_hit() {
    for is_down in [false, true] {
        let fake = Fake::with_files(&[("b.txt", "b"), ("c.txt", "c")]);
        let mut screen = fake.open(&empty_folder("tree"));
        screen.click("tree:b.txt"); // That it is chosen already must not count as a first click.
        let place = screen.place("tree:c.txt").unwrap();
        let add = |screen: &mut Screen| {
            fake.write("a.txt", Some("a"));
            fake.work(screen);
        };
        if is_down {
            screen.click_during("tree:c.txt", add);
        } else {
            screen.click("tree:c.txt");
            add(&mut screen);
        }
        screen.click_again(place, 2);
        fake.work(&mut screen);
        assert!(screen.sees("keyboard:b.txt") && !screen.sees("front:b.txt"), "is down: {is_down}");
        screen.click_again(place, 3).click_again(place, 4);
        fake.work(&mut screen);
        assert!(screen.sees("front:b.txt"));
    }
}

/// The key closes the folder, and the click comes before the window is drawn again.
#[test]
fn a_click_chooses_the_line_that_the_user_saw() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("tree"));
    let clicks = [("tree:a.txt", "keyboard:a.txt"), ("tree:lib.rs", "keyboard:src"), ("arrow:parts", "keyboard:src")];
    for (clicked, chosen) in clicks {
        screen.click("arrow:src");
        fake.work(&mut screen);
        screen.press_and_click("left", clicked);
        assert!(screen.sees(chosen) && !screen.sees("tree:lib.rs"), "{clicked}");
    }
}

/// To watch a large project can take seconds.
#[test]
fn the_tree_does_not_wait_until_changes_are_noticed() {
    let fake = Fake::with_files(FILES);
    let mut screen = Screen::open(fake.connect(), &empty_folder("tree"), FOLDER);
    fake.take_messages();
    fake.do_file_work();
    fake.tell(true);
    screen.cx.run_until_parked();
    assert!(screen.sees("tree:src"));
}

#[test]
fn the_tree_can_be_used_with_the_keyboard() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("tree"));
    screen.press("down right"); // Opens `src`.
    fake.work(&mut screen);
    screen.press("right right"); // Goes to `parts`, and opens it.
    fake.work(&mut screen);
    screen.press("down down up enter");
    fake.work(&mut screen);
    screen.shows("part");

    // From a file to its folder, past the folder above it.
    screen.press("alt-1 up down down down left left");
    assert!(!screen.sees("tree:parts"));
    screen.press("right");
    fake.work(&mut screen);
    screen.press("right right");
    assert!(screen.sees("tree:two.rs"));
    // To `parts`, which closes, and to `src`, which closes too.
    screen.press("left left");
    assert!(!screen.sees("tree:two.rs") && screen.sees("tree:parts"));
    screen.press("left left");
    assert!(!screen.sees("tree:parts"));
    screen.press("up down enter");
    fake.work(&mut screen);
    screen.shows("a");
    screen.press("alt-1 down enter").type_text("!").shows("a");
    screen.press("escape").type_text("!").shows("!a");
}

/// The system counts on: the fourth quick click is no second double click for it, but for the user it is.
#[test]
fn four_quick_clicks_open_a_folder_and_close_it() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("tree"));
    let position = screen.place("tree:src").unwrap();
    let (button, modifiers) = (MouseButton::Left, Modifiers::none());
    for (click_count, is_open) in [(1, false), (2, true), (3, true), (4, false)] {
        let first_mouse = false;
        screen.cx.simulate_event(MouseDownEvent { position, button, modifiers, click_count, first_mouse });
        screen.cx.simulate_event(MouseUpEvent { position, button, modifiers, click_count });
        fake.work(&mut screen);
        assert_eq!(screen.sees("tree:parts"), is_open, "after click {click_count}");
    }
}

#[test]
fn a_folder_that_was_not_listed_yet_is_listed_by_the_next_backend() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("tree"));
    screen.double_click("tree:src");
    fake.end(&mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("tree:parts"));
}

#[test]
fn a_folder_that_cannot_be_opened_says_why_but_one_that_is_deleted_just_goes() {
    let fake = Fake::with_files(&[("gone/a", "a"), ("open/b", "b")]);
    let mut screen = fake.open(&empty_folder("tree"));
    screen.double_click("tree:open");
    fake.work(&mut screen);
    assert!(screen.sees("tree:b"));
    let reason = |name| format!("notice:{} cannot be listed: no such folder", path(name));
    fake.write("open/b", None);
    fake.work(&mut screen);
    assert!(!screen.sees("tree:b") && !screen.sees(&reason("open")));
    fake.write("gone/a", None);
    screen.double_click("tree:gone"); // Nobody has told the window yet.
    fake.work(&mut screen);
    assert!(screen.sees(&reason("gone")));
}

/// These files exist only while something is saved. Showing them would make the tree flicker.
#[test]
fn the_temporary_file_of_a_save_is_not_shown() {
    let fake = Fake::with_files(&[
        (".a.superedit-0", ""),
        (".a.superedit-x", ""),
        (".hidden", ""),
        (".dir.superedit-1/file", ""),
    ]);
    let mut screen = fake.open(&empty_folder("tree"));
    assert!(!screen.sees("tree:.a.superedit-0"));
    assert!(screen.sees("tree:.dir.superedit-1"));
    assert!(screen.sees("tree:.a.superedit-x") && screen.sees("tree:.hidden"));
}

#[test]
fn a_file_is_opened_once_and_shown_again() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("tabs"));
    screen.double_click("tree:a.txt").double_click("tree:a.txt").double_click("tree:b.txt");
    fake.work(&mut screen);
    assert_eq!(screen.shows("b").texts(), ["a", "b"]);
    screen.double_click("tree:a.txt").shows("a").type_text("1");
    screen.click("tab:b.txt").shows("b").type_text("2");
    screen.press("ctrl-tab").shows("1a").press("ctrl-tab").shows("2b");
    screen.press("ctrl-shift-tab").shows("1a").press("ctrl-shift-tab").shows("2b");
}

#[test]
fn the_name_of_a_file_says_how_to_colour_it() {
    let javascript = ["js", "mjs", "cjs", "jsx"].map(|ending| (ending, "let a = 'b';"));
    let typescript = ["ts", "mts", "cts", "d.ts", "TS"].map(|ending| (ending, "type A = 'b';"));
    let c = ["c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx"].map(|ending| (ending, "int a = 1;"));
    let others = [
        ("py", "a = 'b'"),
        ("tsx", "<b/>"),
        ("pyi", "a = 'b'"),
        ("html", "<p>a</p>"),
        ("htm", "<p>a</p>"),
        ("css", "p { color: red }"),
        ("rs", "let a = 1;"),
        ("zig", "const a = 1;"),
        ("json", "{\"a\": 1}"),
        ("jsonc", "{\"a\": 1}"),
        ("toml", "a = 1"),
        ("yaml", "a: 1 # b"),
        ("yml", "a: 1 # b"),
        ("md", "# a"),
        ("markdown", "# a"),
        ("MD", "# a"),
        ("sh", "echo 'a'"),
        ("bash", "echo 'a'"),
        ("zsh", "echo 'a'"),
    ];
    let with_ending = javascript
        .into_iter()
        .chain(typescript)
        .chain(c)
        .chain(others)
        .map(|(ending, code)| (format!("a.{ending}"), code));
    // A well known name, or a first line that names the program, is as good as an ending.
    let without = [
        ("Cargo.lock", "a = 1"),
        ("Pipfile", "a = 1"),
        (".bashrc", "echo 'a'"),
        (".zshrc", "echo 'a'"),
        ("run", "#!/bin/sh\necho 'a'"),
        ("run-bash", "#!/usr/bin/env -S bash -e\necho 'a'"),
        ("run-python", "#!/usr/bin/env python3.12\na = 'b'"),
        ("run-node", "#! /usr/local/bin/node\nlet a = 'b';"),
    ];
    for (name, code) in with_ending.chain(without.map(|(name, code)| (name.to_owned(), code))) {
        let fake = Fake::with_files(&[(&name, code)]);
        let mut screen = fake.open(&empty_folder("tree"));
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
        let colours = screen.cx.read(|cx| {
            let editor = screen.workspace.read(cx).editor().unwrap().read(cx);
            editor.syntax(0..code.len())
        });
        assert!(colours.iter().any(|colour| *colour != colours[0]), "{name} has only one colour");
    }
}

/// A first line counts only for a name without an ending, and a program that is not known says nothing.
#[test]
fn a_file_that_names_no_known_language_is_plain() {
    let plain = [
        ("Dockerfile", "FROM a # b 'c' 1"),
        ("other.lock", "a = 1 # b"),
        ("notes.txt", "#!/bin/sh\necho 'a'"),
        ("run-perl", "#!/usr/bin/perl\nprint 'a';"),
        ("run-env", "#!/usr/bin/env\necho 'a'"),
        ("no-sign", "/bin/sh\necho 'a'"),
    ];
    for (name, code) in plain {
        let fake = Fake::with_files(&[(name, code)]);
        let mut screen = fake.open(&empty_folder("tree"));
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
        let colours = screen.cx.read(|cx| {
            let editor = screen.workspace.read(cx).editor().unwrap().read(cx);
            editor.syntax(0..code.len())
        });
        assert_eq!(colours, vec![ui::Syntax::Plain; code.len()], "{name}");
    }
}

#[test]
fn files_with_the_same_name_are_told_apart() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("tabs"));
    screen.double_click("tree:src");
    fake.work(&mut screen);
    screen.double_click("tree:lib.rs");
    fake.work(&mut screen);
    assert!(screen.sees("tab:lib.rs"));
    screen.double_click("tree:parts");
    fake.work(&mut screen);
    screen.press("down enter");
    fake.work(&mut screen);
    let inside = |name: &str| format!("tab:{}", PathBuf::from_iter(name.split('/')).display());
    assert!(screen.sees(&inside("src/lib.rs")) && screen.sees(&inside("src/parts/lib.rs")));
}

#[test]
fn a_file_that_cannot_be_opened_says_why() {
    let fake = Fake::with_files(&[("photo.png", crate::fake::NOT_TEXT), ("a.txt", "a")]);
    let mut screen = fake.open(&empty_folder("tabs"));
    screen.double_click("tree:photo.png");
    fake.work(&mut screen);
    let message = format!("notice:{} cannot be opened: only text can be opened", path("photo.png"));
    assert!(screen.texts().is_empty() && screen.sees(&message));
    screen.click("button:Dismiss");
    assert!(!screen.sees(&message));
}

/// Several tabs can be closed in a row, and each time a neighbour is shown.
#[test]
fn closing_a_tab_shows_its_neighbour() {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b"), ("c", "c"), ("d", "d")]);
    let mut screen = fake.open(&empty_folder("tabs"));
    for name in ["tree:a", "tree:b", "tree:c", "tree:d"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.click("tab:b").press("ctrl-f4").shows("c").click("close:a").shows("c");
    screen.click("close:d").shows("c").middle_click("tab:c");
    assert!(screen.texts().is_empty());
    screen.press("ctrl-tab ctrl-shift-tab ctrl-f4 ctrl-s up up up enter"); // The keyboard is back in the tree.
    fake.work(&mut screen);
    screen.shows("a");
    let closed = |message: &&ToBackend| matches!(message, ToBackend::Close { .. });
    assert_eq!(fake.state().received.iter().filter(closed).count(), 4);
}

#[test]
fn without_a_folder_the_user_is_asked_for_one() {
    let fake = Fake::with_files(FILES);
    let mut screen = open_last(&fake, &empty_folder("folder"));
    screen.wait_until_sees("hint:The folders that you open will be listed here.", true);
    assert!(!screen.sees("picker") && !screen.sees("button:Dismiss") && !screen.cx.did_prompt_for_paths());
    assert_eq!(fake.state().starts, 0, "there is nothing to do for a backend yet");
    screen.press("alt-insert"); // There is no folder that its journal could belong to.
    screen.press("alt-1");
    assert!(!screen.sees("tree"), "there are no files to show");
    screen.press("tab").press_button(); // The keyboard reaches the only button.
    screen.cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        None
    });
    screen.cx.run_until_parked();
    screen.click("button:Open…");
    // A slash at the end makes no other folder of it.
    let folder = empty_folder("folder");
    screen.cx.simulate_path_prompt_response(|_| Some(vec![folder.join("")]));
    screen.wait_until_sees(&format!("folder:{}", folder.file_name().unwrap().display()), true);
    assert!(!screen.sees("button:Open…"));
}

/// The dialog of the system can be slow to appear. The second answer is a wish for another folder.
#[test]
fn of_two_dialogs_for_a_folder_each_answer_counts() {
    let fake = Fake::with_files(FILES);
    let mut screen = open_last(&fake, &empty_folder("folder"));
    screen.click("button:Open…").click("button:Open…");
    let [first, second] = ["first", "second"].map(empty_folder);
    for folder in [&first, &second] {
        screen.cx.simulate_path_prompt_response(|_| Some(vec![folder.clone()]));
        screen.wait_until_sees(&format!("folder:{}", folder.file_name().unwrap().display()), true);
    }
}

#[test]
fn names_can_be_copied_by_key_or_from_the_menu_of_another_row() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("copy"));
    screen.double_click("tree:src");
    fake.work(&mut screen);
    screen.double_click("tree:lib.rs");
    fake.work(&mut screen);
    screen.press("enter ctrl-alt-shift-c");
    assert_eq!(
        screen.cx.read_from_clipboard().unwrap().text().unwrap(),
        format!("src{}lib.rs:2", std::path::MAIN_SEPARATOR)
    );
    screen.press("alt-1 ctrl-shift-c");
    assert_eq!(screen.cx.read_from_clipboard().unwrap().text().unwrap(), path("src/lib.rs"));
    let place = screen.place("tree:a.txt").unwrap();
    screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
    screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
    screen.click("command:Copy relative path");
    assert_eq!(screen.cx.read_from_clipboard().unwrap().text().unwrap(), "a.txt");
}

fn moves(fake: &Fake) -> Vec<u64> {
    fake.take_messages();
    fake.state()
        .received
        .iter()
        .filter_map(|message| match message {
            ToBackend::Request { id, body: Request::Move { .. } } => Some(*id),
            _ => None,
        })
        .collect()
}

#[test]
fn neither_name_opens_a_tab_while_a_rename_is_pending() {
    let fake = Fake::with_files(&[("a", "first"), ("b", "second")]);
    let mut screen = fake.open(&empty_folder("open during rename"));
    screen.click("tree:a").press("shift-f6 b enter");
    assert_eq!(moves(&fake).len(), 1);
    screen.double_click("tree:a").double_click("tree:b");
    fake.work(&mut screen);
    assert!(screen.texts().is_empty());

    // The backend has now refused the rename because b exists. Both names work again.
    screen.double_click("tree:a").double_click("tree:b");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["first", "second"]);
}

#[test]
fn a_new_document_cannot_claim_either_name_during_a_rename() {
    let fake = Fake::with_files(&[("a", "original"), ("other", "")]);
    let mut screen = fake.open(&empty_folder("save during rename"));
    screen.double_click("tree:other");
    fake.work(&mut screen);
    screen.press("alt-insert").type_text("mine");
    screen.click("tree:a").press("shift-f6 b enter escape");
    assert_eq!(moves(&fake).len(), 1);
    for name in ["a", "b"] {
        screen.press("ctrl-s");
        assert!(screen.cx.did_prompt_for_new_path(), "{name}");
        screen.cx.simulate_new_path_selection(|_| Some(path(name).into()));
        screen.cx.run_until_parked();
        screen.shows("mine");
        assert!(screen.sees("●:Untitled") && fake.saves().is_empty());
    }
    fake.work(&mut screen);
    screen.press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("a").into()));
    fake.work(&mut screen);
    assert_eq!(fake.read("a").as_deref(), Some("mine"));
    assert_eq!(fake.read("b").as_deref(), Some("original"));
}

#[test]
fn names_wait_for_saves_and_later_saves_wait_for_the_new_name() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("rename"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.press("1 ctrl-s 2 ctrl-s 3 alt-1 shift-f6 b enter");
    assert!(moves(&fake).is_empty());
    for count in 0..2 {
        assert!(fake.do_file_work() && fake.tell(true));
        screen.cx.run_until_parked();
        assert_eq!(moves(&fake).len(), count);
    }
    fake.say(protocol::Event::FileChanged { path: path("a"), stamp: None }, &mut screen);
    screen.press("escape ctrl-s 4 ctrl-s 5");
    assert_eq!(fake.saves().len(), 2);
    fake.work(&mut screen);
    assert!(screen.shows("12345a").sees("front:b"));
    assert_eq!(fake.read("a"), None);
    assert_eq!(fake.read("b").unwrap(), "1234a");
    screen.press("ctrl-z").shows("1234a").press("ctrl-shift-z").shows("12345a");
    let messages = &fake.state().received;
    assert!(messages.contains(&ToBackend::Close { path: path("a") }));
    assert!(messages.iter().any(|message| matches!(message, ToBackend::Sync(snapshot) if snapshot.path == path("b") && snapshot.text == "12345a")));
}

#[test]
fn names_after_a_disconnect_follow_only_the_same_file_and_never_move_twice() {
    for (heard, moved, same) in [(false, false, false), (true, false, false), (true, true, false), (true, true, true)] {
        let fake = Fake::with_files(&[("a", "")]);
        let mut screen = fake.open(&empty_folder("interrupted"));
        screen.double_click("tree:a");
        fake.work(&mut screen);
        screen.type_text("mine").press("alt-1 shift-f6 b enter escape ctrl-s");
        let id = moves(&fake)[0];
        if heard {
            fake.say(protocol::Event::Moving { id, identity: "original".into() }, &mut screen);
        }
        if moved {
            fake.write("a", None);
            fake.write("b", Some(""));
            fake.state().moved = same.then(|| path("b"));
        }
        fake.end(&mut screen);
        fake.work(&mut screen);
        assert_eq!(moves(&fake), [id]);
        assert_eq!(fake.saves().len(), usize::from(same));
        if same {
            assert_eq!(fake.read("b").as_deref(), Some("mine"));
        }
        assert!(screen.shows("mine").sees(if same { "front:b" } else { "front:a" }));
        assert_eq!(screen.sees("not on disk:a"), moved && !same);
        let notice = format!("notice:The rename of {} did not finish. Look at {}.", path("a"), path("b"));
        assert_eq!(screen.sees(&notice), !same);
    }
}

#[test]
fn a_hard_link_after_a_disconnect_gets_neither_the_save_nor_the_journal() {
    let state_dir = empty_folder("interrupted");
    let fake = Fake::with_files(&[("a", ""), ("b", "")]);
    let mut screen = fake.open(&state_dir);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("mine").press("alt-1 shift-f6 b enter escape ctrl-s");
    let id = moves(&fake)[0];
    fake.say(protocol::Event::Moving { id, identity: "original".into() }, &mut screen);
    fake.state().moved = Some(path("b")); // Both names have the original identity.
    fake.end(&mut screen);
    fake.work(&mut screen);
    assert!(fake.saves().is_empty());
    assert!(screen.shows("mine").sees("front:a"));
    screen.kill();
    assert!(fake.open(&state_dir).shows("mine").sees("front:a"));
}

#[test]
fn names_are_checked_before_the_move_even_when_the_other_tab_has_lost_its_file() {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    let mut screen = fake.open(&empty_folder("open"));
    screen.double_click("tree:b");
    fake.work(&mut screen);
    fake.write("b", None);
    fake.work(&mut screen);
    screen.click("tree:a").press("shift-f6").type_text("../out").press("enter");
    assert!(screen.sees("notice:Choose a name inside the open folder."));
    screen.press("ctrl-a b enter");
    assert!(screen.sees(&format!("notice:{} is already open in another tab", path("b"))));
    screen.press("escape");
    assert!(moves(&fake).is_empty() && screen.sees("keyboard:a"));
}

#[test]
fn naming_a_row_keeps_typing_out_of_the_document_even_when_the_row_goes_away() {
    use gpui::{ScrollDelta, ScrollEvent, point, px};
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    for number in 0..100 {
        fake.write(&format!("file{number}"), Some(""));
    }
    let mut screen = fake.open(&empty_folder("naming"));
    screen.double_click("tree:b");
    fake.work(&mut screen);
    screen.click("tree:a").press("shift-f6");
    let position = screen.place("tree:file2").unwrap();
    screen.cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-2000.))),
        ..Default::default()
    });
    assert!(screen.sees("naming:Rename a") && !screen.sees("tree:a"));
    screen.type_text("first").press("enter");
    fake.work(&mut screen);
    assert_eq!(fake.read("first").as_deref(), Some("a"));
    screen.press("shift-f6").type_text("second");
    fake.write("first", None);
    fake.work(&mut screen);
    screen.type_text("oops").shows("b").press("down");
    assert!(screen.sees("keyboard:b"));
}

#[test]
fn naming_from_a_menu_still_means_its_own_row_after_a_late_answer() {
    for menu in [true, false] {
        let fake = Fake::with_files(&[("a", "first"), ("b", "second")]);
        let mut screen = fake.open(&empty_folder("menu"));
        screen.click("tree:a").press("shift-f6 c enter");
        if menu {
            let place = screen.place("tree:b").unwrap();
            screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
            screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
        } else {
            screen.click("tree:b");
        }
        fake.work(&mut screen);
        if menu {
            screen.click("command:Rename");
        } else {
            screen.press("shift-f6");
        }
        screen.press("d enter");
        fake.work(&mut screen);
        assert_eq!(fake.read("d").as_deref(), Some("second"));
    }
}

#[test]
fn the_menu_asks_for_the_name_of_what_it_makes() {
    let fake = Fake::with_files(&[("src/a", "")]);
    let mut screen = fake.open(&empty_folder("menu"));
    for (choice, question) in [("New file", "naming:New file in src"), ("New folder", "naming:New folder in src")] {
        let place = screen.place("tree:src").unwrap();
        screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
        screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
        screen.click(&format!("command:{choice}"));
        assert!(screen.sees(question), "{choice}");
        screen.press("escape");
    }
}

#[test]
fn a_new_name_can_lead_through_other_folders_of_the_project() {
    let fake = Fake::with_files(&[("src/a", "")]);
    let mut screen = fake.open(&empty_folder("dots"));
    for (name, made) in [("./b", "src/b"), ("../c", "c"), (".././src/../d", "d")] {
        screen.click("tree:src").press("alt-insert");
        assert!(screen.sees("hint:File or folder/"));
        screen.type_text(name);
        assert!(!screen.sees("hint:File or folder/"));
        screen.press("enter");
        fake.work(&mut screen);
        assert!(fake.read(made).is_some(), "{name}");
    }
}

#[test]
fn a_file_that_is_being_opened_is_not_made_again() {
    let fake = Fake::with_files(&[("a", "")]);
    let mut screen = fake.open(&empty_folder("being opened"));
    screen.double_click("tree:a").press("alt-insert").type_text("a").press("enter");
    assert!(screen.sees(&format!("notice:{} is being opened in another tab", path("a"))));
}

/// A new file gets its tab even if the user has gone on in the meantime. A folder has none.
#[test]
fn a_new_folder_is_never_read_like_a_file() {
    let fake = Fake::with_files(&[("src/a", "")]);
    let mut screen = fake.open(&empty_folder("new folder"));
    screen.press("alt-insert b / enter").click("tree:src");
    fake.work(&mut screen);
    let reads = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::ReadFile { .. }, .. });
    assert!(!fake.state().received.iter().any(reads));
}

#[test]
fn naming_a_new_file_after_a_folder_vanishes_uses_the_project_only_if_empty() {
    let fake = Fake::with_files(&[("src/a", ""), ("other", "")]);
    let mut screen = fake.open(&empty_folder("missing"));
    screen.click("tree:src").press("alt-insert");
    assert!(screen.sees("naming:New file in src"));
    screen.press("escape");
    fake.write("src/a", None);
    fake.say(protocol::Event::DirChanged { path: FOLDER.into() }, &mut screen);
    fake.work(&mut screen);
    screen.press("alt-insert x enter");
    fake.work(&mut screen);
    assert!(fake.read("x").is_none());
    assert!(screen.sees("notice:Choose a folder or file that is still in the list."));
    screen.click("tree:other");
    fake.write("other", None);
    fake.work(&mut screen);
    assert!(screen.sees("empty folder"));
    screen.press("alt-insert x enter");
    fake.work(&mut screen);
    assert!(screen.sees("front:x"));
}

#[test]
fn naming_a_file_waits_even_for_a_save_of_a_discarded_tab() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = fake.open(&empty_folder("discard"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.press("1 ctrl-s 2 ctrl-f4").click("button:Discard").press("shift-f6 b enter");
    assert!(screen.texts().is_empty() && moves(&fake).is_empty());
    fake.work(&mut screen);
    assert_eq!(fake.read("b").as_deref(), Some("1a"));
}

#[test]
fn naming_again_after_a_refusal_keeps_the_typed_path() {
    for key in ["shift-f6", "alt-insert"] {
        let fake = Fake::with_files(&[("a", "mine"), ("src/taken", "theirs")]);
        let mut screen = fake.open(&empty_folder("retry"));
        screen.click("tree:a").press(key).type_text("src/taken").press("enter");
        fake.work(&mut screen);
        screen.type_text("2").press("enter");
        fake.work(&mut screen);
        assert_eq!(fake.read("src/taken2").unwrap(), if key == "shift-f6" { "mine" } else { "" });
        assert_eq!(fake.read("src/taken").unwrap(), "theirs");
    }
}

#[test]
fn naming_a_file_updates_a_search_that_started_while_waiting() {
    let fake = Fake::with_files(&[("one.py", "1")]);
    let mut screen = fake.open(&empty_folder("search"));
    screen.click("tree:one.py").press("shift-f6").type_text("two").press("enter ctrl-e").type_text("py");
    fake.work(&mut screen);
    assert!(!screen.sees("chosen:one.py:"));
    assert!(screen.sees("choice:two.py:") || screen.sees("chosen:two.py:"));
}

#[test]
fn naming_a_file_after_an_existing_folder_names_the_folder_in_the_error() {
    let fake = Fake::with_files(&[("src/a", "inside"), ("file", "")]);
    let mut screen = fake.open(&empty_folder("collision"));
    screen.double_click("tree:src");
    fake.work(&mut screen);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.click("tree:file").press("shift-f6").type_text("src").press("enter");
    assert!(screen.sees(&format!("notice:{} already exists", path("src"))));
    assert!(moves(&fake).is_empty());
}

#[test]
fn recent_files_and_the_way_back_forget_the_previous_file_at_the_new_name() {
    let fake = Fake::with_files(&[("old", "from"), ("new", "gone"), ("other", "here"), ("kept", "")]);
    let mut screen = fake.open(&empty_folder("way back"));
    screen.double_click("tree:kept");
    fake.work(&mut screen);
    screen.double_click("tree:new");
    fake.work(&mut screen);
    screen.press("right ctrl-e").type_text("other").press("enter");
    fake.work(&mut screen);
    screen.click("close:new");
    fake.write("new", None);
    fake.work(&mut screen);
    screen.click("tree:old").press("shift-f6").type_text("new").press("enter");
    fake.work(&mut screen);
    assert_eq!(fake.read("new").as_deref(), Some("from"));
    assert!(screen.press("ctrl-e").sees("chosen:kept:"));
    assert!(!screen.sees("choice:new:"));
    screen.press("escape ctrl-alt-left");
    fake.work(&mut screen);
    screen.shows("here");
}

#[test]
fn a_late_naming_error_does_not_take_the_keyboard_back() {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    let mut screen = fake.open(&empty_folder("late refusal"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.press("alt-1 shift-f6 b enter escape");
    fake.work(&mut screen);
    assert_eq!(moves(&fake).len(), 1);
    screen.type_text("1").shows("1a");

    screen.press("alt-1 alt-insert b enter down");
    fake.work(&mut screen);
    assert!(screen.sees("keyboard:b"));
}

#[test]
fn naming_a_folder_checks_even_a_tab_still_opening_under_it() {
    let fake = Fake::with_files(&[("src/a", "a"), ("src/b", "b"), ("outside", "other")]);
    let mut screen = fake.open(&empty_folder("move before open"));
    for row in ["tree:outside", "tree:src", "tree:a"] {
        screen.double_click(row);
        fake.work(&mut screen);
    }
    screen.double_click("tree:b").click("tree:src").press("shift-f6 c enter");
    fake.take_messages();
    let state = fake.state();
    let open = state
        .received
        .iter()
        .find_map(|message| match message {
            ToBackend::Request { body: Request::Move { open, .. }, .. } => Some(open),
            _ => None,
        })
        .unwrap();
    assert_eq!(open, &[path("src/a"), path("src/b")]);
}

#[test]
fn a_new_file_gets_its_tab_before_the_folder_moves() {
    let fake = Fake::with_files(&[("src/a", "")]);
    let mut screen = fake.open(&empty_folder("create then move"));
    screen.click("tree:src").press("alt-insert b enter").click("tree:src").press("shift-f6 c enter");
    assert!(moves(&fake).is_empty());
    assert!(fake.do_file_work() && fake.tell(true));
    screen.cx.run_until_parked();
    fake.take_messages();
    assert!(fake.state().received.iter().any(|message| {
        matches!(message, ToBackend::Request { body: Request::Move { open, .. }, .. } if open == &[path("src/b")])
    }));
}

#[test]
fn the_file_that_comes_to_the_front_is_chosen_where_the_tree_can_be_seen() {
    let fake = Fake::with_files(FILES);
    for number in 0..100 {
        fake.write(&format!("file{number}"), Some(""));
    }
    let mut screen = fake.open(&empty_folder("follow"));
    let go_to = |screen: &mut Screen, name: &str| {
        screen.press("ctrl-e").type_text(name).press("enter");
        fake.work(screen);
    };
    go_to(&mut screen, "file99");
    assert!(screen.sees("tree:file99") && !screen.sees("tree:src"));
    listed(&fake);
    go_to(&mut screen, "two.rs");
    assert!(screen.sees("tree:two.rs") && !screen.sees("tree:file99"));
    assert_eq!(listed(&fake), [path("src/parts"), path("src")], "the others are known");
    screen.type_text("!").shows("!two").press("alt-1");
    assert!(screen.sees("keyboard:two.rs"));

    screen.press("left left escape");
    fake.work(&mut screen);
    assert!(screen.sees("tree:parts") && !screen.sees("tree:two.rs"), "the user has just closed it");
    go_to(&mut screen, "a.txt");
    assert!(!screen.sees("tree:two.rs"));
    screen.click("tab:two.rs");
    fake.work(&mut screen);
    assert!(screen.sees("front:two.rs") && screen.sees("tree:two.rs"));
}

#[test]
fn after_a_restart_the_file_in_front_is_chosen() {
    let fake = Fake::with_files(FILES);
    let state_dir = empty_folder("follow");
    let mut screen = fake.open(&state_dir);
    screen.press("ctrl-e").type_text("two.rs").press("enter");
    fake.work(&mut screen);
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    fake.work(&mut screen);
    assert!(screen.sees("front:two.rs") && screen.sees("tree:two.rs"));
    screen.press("alt-1");
    assert!(screen.sees("keyboard:two.rs"));
}

#[test]
fn the_tree_does_not_jump_while_somebody_uses_it() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("follow"));
    screen.double_click("tree:b.txt").click("tree:src");
    fake.work(&mut screen);
    assert!(screen.sees("front:b.txt") && screen.sees("keyboard:src"));
    screen.press(TRASH);
    fake.work(&mut screen);
    screen.press("escape");
    assert!(screen.sees("keyboard:src"), "a question does not end that");
    screen.press("escape alt-1");
    assert!(screen.sees("keyboard:b.txt"), "they had left it");

    screen.press("escape ctrl-f4").double_click("tree:a.txt").click("tree:b.txt").press("shift-f6");
    fake.work(&mut screen);
    assert!(screen.sees("front:a.txt"));
    screen.type_text("new").press("enter");
    fake.work(&mut screen);
    assert!(screen.sees("keyboard:new.txt"));
}

#[test]
fn a_tab_whose_folder_is_gone_comes_to_the_front_without_a_word_about_the_folder() {
    let fake = Fake::with_files(&[("src/a", "a"), ("b", "b")]);
    let mut screen = fake.open(&empty_folder("follow"));
    for row in ["tree:src", "tree:a", "tree:b"] {
        screen.double_click(row);
        fake.work(&mut screen);
    }
    screen.press("ctrl-tab").type_text("1").press("ctrl-tab");
    fake.write("src/a", None);
    fake.work(&mut screen);
    screen.press("ctrl-tab");
    fake.work(&mut screen);
    assert!(screen.shows("1a").sees("not on disk:a"));
    assert!(!screen.sees(&format!("notice:{} cannot be listed: no such folder", path("src"))));
}

#[test]
fn typing_in_the_tree_goes_to_the_next_name_that_begins_so() {
    let fake = Fake::with_files(&[("Bob", ""), ("alpha", ""), ("be", ""), ("bea", ""), ("été", "")]);
    let mut screen = fake.open(&empty_folder("letters"));
    // A name that goes on with the letters wins, then one that begins with the last of them.
    for (typed, chosen) in [
        ("b", "Bob"),
        ("b", "be"),
        ("ea", "bea"),
        ("x", "bea"),
        ("b", "Bob"),
        ("O", "Bob"),
        ("a", "alpha"),
        ("é", "été"),
    ] {
        screen.type_text(typed);
        assert!(screen.sees(&format!("keyboard:{chosen}")), "{typed}");
    }
    screen.wait(1000).type_text("b").wait(1000).type_text("b");
    assert!(screen.sees("keyboard:be"), "after Bob");
    screen.wait(999).type_text("a");
    assert!(screen.sees("keyboard:alpha"), "nothing begins with ba");
    screen.wait(1000).type_text("b").wait(999).type_text("e");
    assert!(screen.sees("keyboard:be"));
    screen.type_text("b").wait(1000).type_text("o");
    assert!(screen.sees("keyboard:bea"), "this is a new name, and there is none with o");
    let alt_b = Keystroke { modifiers: Modifiers::alt(), key: "b".into(), key_char: Some("b".into()) };
    screen.cx.update(|window, cx| window.dispatch_keystroke(alt_b, cx));
    assert!(screen.sees("keyboard:bea"), "this is no letter");
}

#[test]
fn new_rules_are_read_for_the_folders_below_them() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("rules"));
    for row in ["tree:src", "tree:parts"] {
        screen.double_click(row);
        fake.work(&mut screen);
    }
    for (file, folders) in
        [("src/.gitignore", &["src", "src/parts"][..]), (".gitignore", &["", "src", "src/parts"]), ("a.txt", &[])]
    {
        fake.state().received.clear();
        fake.say(protocol::Event::FileChanged { path: path(file), stamp: None }, &mut screen);
        fake.take_messages();
        let asked = |message: &ToBackend| match message {
            ToBackend::Request { body: Request::Ignored { root, path }, .. } => {
                assert_eq!(root, FOLDER);
                Some(PathBuf::from(path))
            }
            _ => None,
        };
        let asked: Vec<_> = fake.state().received.iter().filter_map(asked).collect();
        assert_eq!(asked, folders.iter().map(|folder| PathBuf::from(path(folder))).collect::<Vec<_>>(), "{file}");
    }
}
