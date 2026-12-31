//! Going to a file by a part of its path, and to a line by its number.

use crate::fake::{Fake, Repo, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, px, size};
use proptest::prelude::*;
use protocol::{Failure, Response};

const COMPLETE: Result<Response, Failure> = Ok(Response::Paths { more: false, left_out: 0 });

/// Opens a window with these files, and the box.
fn open(names: &[&str]) -> (Fake, Screen) {
    let files: Vec<_> = names.iter().map(|name| (*name, "one\ntwo\nthree")).collect();
    let fake = Fake::with_files(&files);
    let mut screen = fake.open(&empty_folder("go to"));
    screen.press("ctrl-e");
    fake.work(&mut screen);
    (fake, screen)
}

/// The files in the list, from the top down.
fn listed(names: &[&str], screen: &mut Screen) -> Vec<String> {
    let mut rows = Vec::new();
    for name in names {
        let (folder, file) = name.rsplit_once('/').unwrap_or(("", name));
        let place = ["chosen", "choice"].iter().find_map(|kind| screen.place(&format!("{kind}:{file}:{folder}")));
        rows.extend(place.map(|place| (place.y, name.to_string())));
    }
    rows.sort_by(|one, other| one.0.partial_cmp(&other.0).unwrap());
    rows.into_iter().map(|(_, name)| name).collect()
}

fn go(name: &str, fake: &Fake, screen: &mut Screen) {
    screen.press("ctrl-shift-n").type_text(name).press("enter");
    fake.work(screen);
}

/// Presses keys one after another. The other threads get no time in between.
fn press_at_once(keys: &[&'static str], screen: &mut Screen) {
    for key in keys {
        let key = gpui::Keystroke::parse(key).unwrap();
        screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
    }
}

#[test]
fn the_best_file_comes_first() {
    for (typed, best_first) in [
        // Letters that follow each other, that start words, and that are in the name.
        ("ree", &["ui/trees_and_more.rs", "ui/xrxexe.rs"][..]),
        ("ree", &["ui/trees.rs", "trees/ui.rs"]),
        ("gtf", &["src/go_to_file.rs", "src/xgxtxf.rs"]),
        ("gtf", &["src/GoToFile.java", "src/digestfile.java"]),
        ("tree", &["ui/tree.rs", "tree/ui.rs"]),
        ("m", &["main_xm.rs", "xm.rs"]),
        ("tree", &["tree_b.rs", "tree_ab_c.rs"]),
        ("mn", &["a/mn", "b/mn"]),
        // The start of the name counts more than any other word, and the whole name the most.
        ("readme", &["docs/of/the/whole/project/README.md", "ChatMessageToolCallBlockReadMedia.svelte"]),
        ("event", &["crates/core/src/events.rs", "analyze_events.rs"]),
        ("Aspect", &["core/src/main/java/org/Aspect.java", "AspectTests.java"]),
        ("main.rs", &["source/of/it/main.rs", "main.rs.old"]),
        ("src/", &["src/a.rs", "src/.hidden"]),
        ("events.rs", &["crates/core/src/events.rs", "core/tests/analyze_events.rs"]),
        ("utils.ts", &["web/source/shared/Utils.ts", "utils.tsx"]),
        ("shared/utils.ts", &["web/source/shared/utils.ts", "shared/utils.tsx"]),
        ("tils.ts", &["a/utils.tsx", "web/utils.ts"]),
        // A path, on every system.
        ("ui/ma", &["ui/main.rs", "quit/mma.rs"]),
        ("UI\\MA", &["ui/main.rs"]),
        ("É", &["é.rs"]),
        // What compilers and people write.
        ("  --> ui/main.rs:2:1", &["ui/main.rs"]),
        ("./ui/main.rs:2:1: error: 3", &["ui/main.rs"]),
        (&path("ui/main.rs"), &["ui/main.rs"]),
        ("ui/main.rs: in f\n", &[]),
        ("main.rs:\n", &["ui/main.rs"]),
        ("ui main", &["ui/main.rs"]),
        ("ui main.rs", &["source/ui/main.rs", "quite/main.rs"]),
        ("ui main.rs:12", &["source/ui/main.rs", "a/main.rs"]),
        ("ui main.rs:1:2", &["ui/main.rs", "main.rs"]),
        ("at run (ui/main.rs:2:3)", &["ui/main.rs"]),
        ("in \"ui/main.rs:2", &["ui/main.rs"]),
        ("at (group)/main.rs:2", &["(group)/main.rs"]),
    ] {
        let mut names = best_first.to_vec();
        names.extend(["zzz"]);
        names.reverse(); // Their order in the folder must not be what decides.
        let (fake, mut screen) = open(&names);
        screen.type_text(typed);
        fake.work(&mut screen);
        assert_eq!(listed(&names, &mut screen), best_first, "{typed}");
    }
}

/// Only as many files as there are rows on the screen.
#[test]
fn exactly_the_files_with_the_typed_letters_in_their_order_are_listed() {
    let name = prop::collection::btree_set("[abAB/.]{0,4}[abAB]", 1..9);
    proptest!(ProptestConfig { cases: 40, failure_persistence: None, ..ProptestConfig::default() }, |(names in name, typed in "[abB.]{1,3}")| {
        let names: Vec<_> = names.iter().map(String::as_str).filter(|name| !format!("/{name}").contains("//")).collect();
        let fake = Fake::with_files(&[("zz", "")]);
        fake.state().walks = Some(Vec::new());
        let mut screen = fake.open(&empty_folder("go to"));
        let id = fake.state().walks.as_ref().unwrap()[0];
        fake.list(id, &names, COMPLETE, &mut screen);
        screen.press("ctrl-e").type_text(&typed);
        let fits = |name: &&&str| {
            let mut letters = name.chars().map(|letter| letter.to_ascii_lowercase());
            typed.chars().all(|letter| letters.any(|other| other == letter.to_ascii_lowercase()))
        };
        let mut found = listed(&names, &mut screen);
        found.sort();
        prop_assert_eq!(found, names.iter().filter(fits).copied().collect::<Vec<_>>());
    });
}

#[test]
fn an_empty_box_lists_the_last_files_and_enter_switches_between_two() {
    let names = ["a", "b", "src/cd"];
    let (fake, mut screen) = open(&names);
    screen.press("escape");
    for name in names {
        go(name, &fake, &mut screen);
    }
    for front in ["b", "cd", "b"] {
        screen.press("ctrl-e enter");
        assert!(screen.sees(&format!("front:{front}")) && !screen.sees("picker"));
    }
    screen.press("ctrl-e");
    assert_eq!(listed(&names, &mut screen), ["src/cd", "a"]);
    screen.press("up down enter");
    assert!(screen.sees("front:a"));
    // They also win if others fit as well.
    screen.press("ctrl-tab ctrl-tab ctrl-f4 ctrl-e").type_text("c");
    fake.write("cx", Some(""));
    fake.work(&mut screen);
    assert_eq!(listed(&["cx", "src/cd"], &mut screen), ["src/cd", "cx"]);
    assert!(screen.press("down down").sees("chosen:cx:"), "a file is there twice");
    // One that is gone is not offered again.
    fake.write("src/cd", None);
    screen.press("escape");
    go("src/cd", &fake, &mut screen);
    screen.press("ctrl-e");
    assert_eq!(listed(&names, &mut screen), ["a"]);
}

#[test]
fn the_line_behind_a_file_is_gone_to() {
    for (place, caret) in [
        (":2", "2:1"),
        (":3:4", "3:4"),
        (":2:3 - error TS2322: no", "2:3"),
        (":2:3)", "2:3"),
        (":2: 3 errors", "2:1"),
        (":2:99", "2:4"),
        (":0:0", "1:1"),
        (":99999999999999999999:2", "3:2"),
    ] {
        let (fake, mut screen) = open(&["a"]);
        screen.type_text(&format!("a{place}")).press("enter");
        fake.work(&mut screen);
        assert!(screen.sees(&format!("caret:{caret}")), "{place}");
    }
}

#[test]
fn a_line_is_gone_to_and_the_way_back_is_kept() {
    let (fake, mut screen) = open(&["a"]);
    screen.type_text("a").press("enter");
    fake.work(&mut screen);
    screen.press("ctrl-g").type_text("x").press("enter");
    assert!(screen.sees("picker"));
    screen.press("escape ctrl-g").type_text("2:3").press("shift-enter");
    assert!(screen.sees("caret:2:3") && !screen.sees("picker"));
    screen.press("ctrl-alt-left");
    assert!(screen.sees("caret:1:1"));
    // Also in a document without a file. The status bar counts characters, whatever they are made of.
    screen.press("alt-insert").type_text("é🦀x").press("ctrl-g").type_text("1:3").press("tab").type_text("!");
    screen.shows("é🦀!x");
}

#[test]
fn enter_waits_for_the_search_and_a_click_takes_a_line() {
    let (fake, mut screen) = open(&["a", "b", "ba"]);
    press_at_once(&["b", "enter"], &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("front:b"));
    screen.press("ctrl-e").type_text("a").click("chosen:a:");
    fake.work(&mut screen);
    assert!(screen.sees("front:a"));
    // The line under the mouse is another one by now, and nobody has seen that.
    screen.press("ctrl-e").type_text("a").press_and_click("backspace", "chosen:a:");
    assert!(screen.sees("front:a") && screen.sees("chosen:b:"));
    // Whoever types on does not want the first file any more.
    press_at_once(&["b", "enter", "a"], &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("front:a") && screen.sees("picker"));
}

#[test]
fn what_is_chosen_during_a_search_is_what_opens() {
    let names = ["alpha", "alphabet", "al/xph"];
    for keys in [&["h", "down", "enter"][..], &["h", "down"]] {
        let (fake, mut screen) = open(&names);
        screen.type_text("alp");
        press_at_once(keys, &mut screen);
        fake.work(&mut screen);
        if keys.len() == 2 {
            assert!(screen.sees("chosen:alphabet:"));
            screen.press("enter");
            fake.work(&mut screen);
        }
        assert!(screen.sees("front:alphabet"), "{keys:?}");
    }
    let (fake, mut screen) = open(&names);
    screen.type_text("alp").press_and_click("h", "choice:alphabet:");
    fake.work(&mut screen);
    assert!(screen.sees("front:alphabet"));

    // Also if the last letter does not fit it, because it was there as the chosen one when Enter was pressed.
    let (fake, mut screen) = open(&names);
    screen.type_text("alph");
    press_at_once(&["x", "down", "enter"], &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("front:alphabet"));

    // It does not fit any more, and nobody has chosen another one.
    let (fake, mut screen) = open(&names);
    screen.type_text("alp");
    assert_eq!(listed(&names, &mut screen), names);
    press_at_once(&["h", "down", "down", "a"], &mut screen);
    press_at_once(&["down", "down"], &mut screen);
    fake.work(&mut screen);
    assert_eq!(listed(&names, &mut screen), names[..2]);
    screen.press("enter");
    fake.work(&mut screen);
    assert!(screen.sees("picker") && !screen.sees("chosen:alpha:"));
    screen.press("down enter");
    fake.work(&mut screen);
    assert!(screen.sees("front:alpha"));
}

#[test]
fn enter_waits_for_the_first_list() {
    let names = ["alpha", "alphabet"];
    let begin = || {
        let fake = Fake::with_files(&names.map(|name| (name, "")));
        fake.state().walks = Some(Vec::new());
        let mut screen = fake.open(&empty_folder("go to"));
        let id = fake.state().walks.as_ref().unwrap()[0];
        screen.press("ctrl-e");
        (fake, screen, id)
    };
    for at_once in [false, true] {
        let (fake, mut screen, id) = begin();
        if at_once {
            screen.type_text("alph");
            press_at_once(&["a", "enter"], &mut screen);
            fake.work(&mut screen);
        } else {
            screen.type_text("alpha").press("enter");
        }
        assert!(screen.sees("picker") && screen.sees("news:Still reading the folder…"));
        fake.list(id, &names, COMPLETE, &mut screen);
        fake.work(&mut screen);
        assert!(screen.sees("front:alpha") && !screen.sees("picker"));
    }
    // Whoever types on does not want that file any more.
    let (fake, mut screen, id) = begin();
    screen.type_text("alph").press("enter").type_text("a");
    fake.list(id, &names, COMPLETE, &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("picker") && screen.sees("chosen:alpha:"));
    // An Enter for which there was no file does not count later.
    screen.type_text("x").press("enter");
    let next = fake.state().walks.as_ref().unwrap()[1];
    fake.list(next, &["alphax"], COMPLETE, &mut screen);
    assert!(screen.sees("picker") && screen.sees("chosen:alphax:"));
}

/// The files that were open are offered at once, but the one that is meant can be missing among them.
#[test]
fn a_recent_file_does_not_open_instead_of_one_that_is_still_to_come() {
    let names = ["main.rs", "main.rs.old", "b"];
    for (keys_before, keys_after, front) in [
        ("m a i n . r s : 1 enter", "", "main.rs"),
        ("m a i n . r s : 1", "enter", "main.rs"),
        ("m a i n . r s : 1 up enter", "", "main.rs.old"),
        ("enter", "", "main.rs.old"),
    ] {
        let fake = Fake::with_files(&names.map(|name| (name, "")));
        fake.state().walks = Some(Vec::new());
        let mut screen = fake.open(&empty_folder("go to"));
        for name in ["tree:main.rs.old", "tree:b"] {
            screen.double_click(name);
            fake.work(&mut screen);
        }
        screen.press("ctrl-e").press(keys_before);
        let opens_at_once = front == "main.rs.old";
        assert_eq!(screen.sees("picker"), !opens_at_once, "{keys_before}");
        let id = fake.state().walks.as_ref().unwrap()[0];
        fake.list(id, &names, COMPLETE, &mut screen);
        if !keys_after.is_empty() {
            screen.press(keys_after);
        }
        fake.work(&mut screen);
        assert!(screen.sees(&format!("front:{front}")) && !screen.sees("picker"), "{keys_before}");
    }
}

/// No path is that long, and trying each end of a whole log would take very long.
#[test]
fn a_path_is_not_looked_for_at_the_end_of_a_very_long_text() {
    // With 198 words, what is before the line number has 1,000 bytes.
    for (words, is_found) in [(100, true), (198, true), (199, false), (30_000, false)] {
        let (fake, mut screen) = open(&["ui/main.rs"]);
        let pasted = "word ".repeat(words) + "ui/main.rs:2";
        screen.cx.write_to_clipboard(gpui::ClipboardItem::new_string(pasted));
        screen.press("ctrl-v");
        fake.work(&mut screen);
        assert_eq!(screen.sees("chosen:main.rs:ui"), is_found, "{words}");
    }
}

/// Then the files that were open are all there is.
#[test]
fn enter_waits_no_longer_if_the_first_list_does_not_come() {
    let fake = Fake::with_files(&[("a", ""), ("b", "")]);
    fake.state().walks = Some(Vec::new());
    let mut screen = fake.open(&empty_folder("go to"));
    for name in ["tree:a", "tree:b"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.press("ctrl-e");
    press_at_once(&["a", "enter"], &mut screen);
    screen.cx.run_until_parked();
    assert!(screen.sees("front:b") && screen.sees("chosen:a:"));
    for _ in 0..2 {
        let last = *fake.state().walks.as_ref().unwrap().last().unwrap();
        fake.list(last, &[], Err(Failure::Failed("asleep".into())), &mut screen);
        fake.work(&mut screen);
    }
    assert!(screen.sees("front:a") && !screen.sees("picker"));
}

#[test]
fn a_path_that_is_exactly_there_comes_first() {
    let names = ["src/main.rs", "sub/src/main.rs", "src/my  app.rs", "src/myapp.rs"];
    let (fake, mut screen) = open(&names);
    screen.press("escape");
    go("sub/src/main.rs", &fake, &mut screen);
    go("src/myapp.rs", &fake, &mut screen);
    go("src/main.rs:1", &fake, &mut screen);
    go("sub/src/main.rs", &fake, &mut screen);
    go("src/myapp.rs", &fake, &mut screen);
    for (pasted, chosen) in [
        ("--> src/main.rs:1:3", "main.rs"),
        (" --> ./src/main.rs:1:3\n", "main.rs"),
        ("src/my  app.rs:1:2\r\n", "my  app.rs"),
        ("src\\my  app.rs", "my  app.rs"),
        ("src/myapp.rs", "myapp.rs"),
        // Words before it do not count.
        ("thread 'main' panicked at src/main.rs:1:3:", "main.rs"),
        ("at ./src/my  app.rs:1:3", "my  app.rs"),
        (&format!("  at {}:1:3", path("src/main.rs")), "main.rs"),
    ] {
        screen.cx.write_to_clipboard(gpui::ClipboardItem::new_string(pasted.into()));
        screen.press("ctrl-e ctrl-v");
        fake.work(&mut screen);
        assert!(screen.sees(&format!("chosen:{chosen}:src")), "{pasted:?}");
        screen.press("escape");
    }
}

#[test]
fn the_list_ends_after_the_hundred_best_files() {
    let name = |number| format!("x{number:03}{}", if number < 50 { " and more" } else { "" });
    for (count, last) in [(100, "x049 and more"), (150, "x149")] {
        let names: Vec<_> = (0..count).map(name).collect();
        let (_, mut screen) = open(&names.iter().map(String::as_str).collect::<Vec<_>>());
        screen.type_text("x").press(&vec!["down"; 120].join(" "));
        assert!(screen.sees(&format!("chosen:{last}:")), "{count}");
    }
}

#[test]
fn the_box_leaves_the_same_room_above_and_below_it_in_a_low_window() {
    let names: Vec<_> = (0..12).map(|number| format!("x{number}")).collect();
    let (_, mut screen) = open(&names.iter().map(String::as_str).collect::<Vec<_>>());
    screen.type_text("x");
    let above = px(8.0);
    for height in [200.0, 250.0] {
        screen.cx.simulate_resize(size(px(1000.0), px(height)));
        let place = screen.cx.debug_bounds("picker").unwrap();
        assert_eq!((place.top(), place.bottom()), (above, px(height) - above));
    }
}

/// Such as one of a library, where a definition was.
#[test]
fn a_file_in_another_folder_is_among_the_last_ones() {
    let (fake, mut screen) = open(&["a"]);
    let other = path("").replace("project", "other") + "b.rs";
    fake.state().disk.insert(other.clone(), "b".into());
    screen.type_text("a").press("enter");
    fake.work(&mut screen);
    screen.press("ctrl-b");
    let start = text::Point { line: 0, utf16: 0 };
    fake.answer(Ok(Response::Locations(vec![protocol::Location { path: other, start, end: start }])), &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("front:b.rs"));
    screen.press("ctrl-e enter ctrl-f4 ctrl-e").type_text("other").press("enter");
    fake.work(&mut screen);
    assert!(screen.sees("front:b.rs"));
}

#[test]
fn without_a_folder_or_a_document_there_is_nothing_to_go_to() {
    let fake = Fake::with_files(&[("a", "")]);
    let mut screen = Screen::empty(fake.connect(), &empty_folder("go to"));
    assert!(!screen.press("ctrl-e").sees("picker"));
    let mut screen = fake.open(&empty_folder("go to"));
    assert!(!screen.press("ctrl-g").sees("picker"));
}

#[test]
fn the_keyboard_goes_back_to_where_it_was() {
    let (fake, mut screen) = open(&["a"]);
    screen.type_text("a").press("enter");
    fake.work(&mut screen);
    screen.press("alt-1 ctrl-e ctrl-g escape alt-1"); // In the tree, this key hides it.
    assert!(!screen.sees("tree") && !screen.sees("picker"));
    screen.press("ctrl-e").click("front:a").type_text("!");
    assert!(!screen.sees("picker") && screen.text().contains('!'));
}

#[test]
fn the_document_gets_the_keyboard_after_going_somewhere() {
    let fake = Fake::with_files(&[("a", "one\ntwo")]);
    fake.state().repo = Some(Repo::default());
    let mut screen = fake.open(&empty_folder("go to"));
    fake.settle(&mut screen);
    go("a", &fake, &mut screen);
    screen.press("ctrl-k").type_text("fix").press("ctrl-g escape").type_text("!");
    assert!(screen.sees("commit message:fix!"));
    screen.press("ctrl-g").type_text("2").press("enter").type_text("?");
    assert!(screen.sees("commit message:fix!"));
    screen.shows("one\n?two");
    screen.press("ctrl-k");
    go("a:1", &fake, &mut screen);
    screen.type_text("!").shows("!one\n?two");
    assert!(screen.sees("commit message:fix!"));
}

fn hold(keys: Modifiers, screen: &mut Screen) {
    screen.cx.simulate_modifiers_change(keys);
}

fn press_shift(screen: &mut Screen) {
    hold(Modifiers::shift(), screen);
    hold(Modifiers::none(), screen);
}

/// Whoever writes capitals easily presses it twice.
#[test]
fn shift_leaves_the_open_box_alone() {
    let (_, mut screen) = open(&["ab"]);
    screen.type_text("x");
    press_shift(&mut screen);
    press_shift(&mut screen);
    assert!(screen.sees("picker") && !screen.sees("hint:A part of the path"));
    screen.press("escape");
    press_shift(&mut screen);
    press_shift(&mut screen);
    assert!(screen.sees("hint:A part of the path"));
}

/// Two clicks with Shift select twice, and two turns of the wheel go sideways in long lines.
#[test]
fn shift_held_for_the_mouse_does_not_open_the_box() {
    let (fake, mut screen) = open(&["a"]);
    screen.type_text("a").press("enter");
    fake.work(&mut screen);
    let position = screen.place("text").unwrap();
    let click = |screen: &mut Screen, held| screen.cx.simulate_click(position, held);
    let turn = |screen: &mut Screen, held| {
        let delta = gpui::ScrollDelta::Lines(gpui::point(1.0, 0.0));
        screen.cx.simulate_event(gpui::ScrollEvent { position, delta, modifiers: held, ..Default::default() });
    };
    for use_mouse in [&click as &dyn Fn(&mut Screen, Modifiers), &turn] {
        for last_is_used in [true, false] {
            hold(Modifiers::shift(), &mut screen);
            use_mouse(&mut screen, Modifiers::shift());
            hold(Modifiers::none(), &mut screen);
            hold(Modifiers::shift(), &mut screen);
            if last_is_used {
                use_mouse(&mut screen, Modifiers::shift());
            }
            hold(Modifiers::none(), &mut screen);
            assert!(!screen.sees("picker"));
            screen.wait(2000);
        }
        // What was done before with the mouse does not matter.
        use_mouse(&mut screen, Modifiers::none());
        press_shift(&mut screen);
        press_shift(&mut screen);
        assert!(screen.sees("picker"));
        screen.press("escape").wait(2000);
    }
    // A wheel that still turns by itself does not matter either.
    press_shift(&mut screen);
    turn(&mut screen, Modifiers::none());
    press_shift(&mut screen);
    assert!(screen.sees("picker"));
}

#[test]
fn a_line_alone_is_one_of_the_document_in_front() {
    let (fake, mut screen) = open(&["a", "b"]);
    screen.press("escape");
    go("a", &fake, &mut screen);
    go("b", &fake, &mut screen);
    go(":3", &fake, &mut screen);
    assert!(screen.sees("front:b") && screen.sees("caret:3:1"));
    // Also if that has no file.
    screen.press("alt-insert").type_text("one").press("enter").type_text("two");
    screen.press("ctrl-shift-n").type_text(":1:2");
    assert!(!screen.sees("chosen:b:") && !screen.sees("chosen:a:"));
    screen.press("enter").type_text("!").shows("o!ne\ntwo");
}

#[test]
fn the_box_for_a_line_says_how_many_there_are() {
    for (lines, hint) in [(1, "1 to 1"), (999, "1 to 999"), (1000, "1 to 1,000"), (12_034, "1 to 12,034")] {
        let fake = Fake::with_files(&[("a", &"\n".repeat(lines - 1))]);
        let mut screen = fake.open(&empty_folder("go to"));
        go("a", &fake, &mut screen);
        assert!(screen.press("ctrl-g").sees(&format!("hint:{hint}")), "{hint}");
    }
}

#[test]
fn a_text_with_a_line_ending_stays_a_single_line() {
    let (_, mut screen) = open(&["a b", "c/a b"]);
    screen.cx.write_to_clipboard(gpui::ClipboardItem::new_string("a\n b\n".into()));
    screen.press("ctrl-v");
    assert!(screen.sees("chosen:a b:"));
    assert!(screen.press("home").type_text("c/").sees("chosen:a b:c"));
}

#[test]
fn the_box_and_the_bar_that_finds_take_turns_with_the_keyboard() {
    let (fake, mut screen) = open(&["a"]);
    screen.type_text("a").press("enter");
    fake.work(&mut screen);
    // Escape ends only the box, and the bar has the keyboard again.
    screen.press("ctrl-f").type_text("t");
    for keys in ["ctrl-e", "ctrl-g"] {
        assert!(screen.press(keys).sees("picker"));
        assert!(!screen.press("escape").sees("picker") && screen.sees("Find:t"));
    }
    press_shift(&mut screen);
    press_shift(&mut screen);
    assert!(screen.sees("picker"));
    screen.press("escape").type_text("w");
    assert!(screen.sees("Find:tw"));
    // The bar takes the place of the box.
    screen.press("ctrl-g").type_text("3").press("ctrl-f");
    assert!(!screen.sees("picker") && screen.sees("Find:tw"));
    // The document gets the keyboard, and the bar stays.
    screen.press("ctrl-g").type_text("3").press("enter").type_text("!").shows("one\ntwo\n!three");
    assert!(screen.sees("Find:tw"));
    assert!(!screen.press("escape").sees("find"));
}

#[test]
fn only_a_search_without_a_result_says_that_no_file_fits() {
    let (_, mut screen) = open(&["a"]);
    let nothing_fits = "news:No file fits. Those that Git ignores are not listed.";
    assert!(!screen.sees(nothing_fits), "nothing was typed yet, and no file was open before");
    assert!(screen.type_text("a").sees("chosen:a:") && !screen.sees(nothing_fits));
    assert!(screen.type_text("x").sees(nothing_fits));
}

/// The file may be in a folder that the backend does not read, so the box says what the Search panel says.
#[test]
fn the_box_says_how_many_folders_were_not_read() {
    let fake = Fake::with_files(&[("a1b", "")]);
    fake.state().walks = Some(Vec::new());
    let mut screen = fake.open(&empty_folder("go to"));
    screen.press("ctrl-e").type_text("a");
    let walk = fake.state().walks.clone().unwrap()[0];
    fake.list(walk, &["a1b"], Ok(Response::Paths { more: false, left_out: 2 }), &mut screen);
    assert!(screen.sees("choice:a1b:") || screen.sees("chosen:a1b:"));
    assert!(screen.sees("news:2 folders were not read."));
    screen.type_text("zzz");
    // Nothing fits, and this may be why.
    assert!(screen.sees("news:No file fits. Those that Git ignores are not listed. 2 folders were not read."));

    fake.work(&mut screen);
    let next = fake.state().walks.as_ref().unwrap()[1];
    fake.list(next, &["a1b", "a2b", "a3b"], Ok(Response::Paths { more: true, left_out: 2 }), &mut screen);
    let limited = "news:Only the first 3 files of this folder are listed. 2 folders were not read.";
    assert!(screen.sees(limited));
    screen.press("escape ctrl-e").type_text("a");
    assert!(screen.sees(limited));
    fake.work(&mut screen);
    let last = fake.state().walks.as_ref().unwrap()[2];
    fake.list(last, &[], Err(Failure::Failed("asleep".into())), &mut screen);
    assert!(screen.sees("news:The files cannot be listed: asleep"));
}

/// The list comes from the backend whenever it has it.
#[test]
fn a_new_list_replaces_the_old_one_when_it_is_complete() {
    let fake = Fake::with_files(&[("a1b", ""), ("a2b", "")]);
    fake.state().walks = Some(Vec::new());
    let mut screen = fake.open(&empty_folder("go to"));
    let names = ["a1b", "a2b", "a3b", ".a1.superedit-7"];
    screen.press("ctrl-e").type_text("a");
    assert!(screen.sees("news:Still reading the folder…"));
    let first = fake.state().walks.clone().unwrap();
    assert_eq!(first.len(), 1, "the first list must not begin again");
    fake.list(first[0], &names[1..], Ok(Response::Paths { more: true, left_out: 0 }), &mut screen);
    assert_eq!(listed(&names, &mut screen), ["a2b", "a3b"]);
    assert!(screen.sees("news:Only the first 2 files of this folder are listed."));
    fake.work(&mut screen);
    assert_eq!(fake.state().walks.as_ref().unwrap().len(), 2, "what was made meanwhile can be missing");

    // The old list serves until the new one is there, and the choice stays.
    screen.press("escape ctrl-e escape ctrl-e").type_text("a").press("down");
    fake.work(&mut screen);
    let walks = fake.state().walks.clone().unwrap();
    assert_eq!(walks.len(), 4);
    fake.list(walks[2], &["a9"], COMPLETE, &mut screen);
    assert!(screen.sees("chosen:a3b:") && !screen.sees("choice:a9:"));
    fake.list(walks[3], &names, COMPLETE, &mut screen);
    assert!(
        screen.sees("chosen:a3b:")
            && screen.sees("choice:a1b:")
            && !screen.sees("news:Only the first 2 files of this folder are listed.")
    );
    screen.type_text("b");
    assert!(screen.sees("chosen:a1b:") && screen.sees("choice:a3b:"));
    screen.type_text("x");
    assert!(screen.sees("news:No file fits. Those that Git ignores are not listed."));

    // If it cannot be read, the reason is told, and the old list stays.
    screen.press("escape ctrl-e").type_text("a");
    fake.work(&mut screen);
    let last = *fake.state().walks.as_ref().unwrap().last().unwrap();
    fake.list(last, &[], Err(Failure::Failed("asleep".into())), &mut screen);
    assert!(screen.sees("news:The files cannot be listed: asleep") && screen.sees("chosen:a1b:"));
    screen.press("escape ctrl-e").type_text("a");
    fake.work(&mut screen);
    let last = *fake.state().walks.as_ref().unwrap().last().unwrap();
    fake.list(last, &names, COMPLETE, &mut screen);
    assert!(!screen.sees("news:The files cannot be listed: asleep"));
    fake.state().cannot_start = true;
    fake.end(&mut screen);
    screen.press("escape ctrl-e");
    assert!(screen.sees("news:The files cannot be listed, because the backend ended."));
}

#[test]
fn an_open_box_says_that_no_list_comes() {
    let fake = Fake::with_files(&[("a", "")]);
    fake.state().walks = Some(Vec::new());
    let mut screen = fake.open(&empty_folder("go to"));
    screen.press("ctrl-e").type_text("a");
    assert!(screen.sees("news:Still reading the folder…"));
    fake.state().cannot_start = true;
    fake.end(&mut screen);
    assert!(screen.sees("news:The files cannot be listed, because the backend ended."));
}

#[test]
fn the_next_backend_is_asked_for_the_list_that_did_not_come() {
    let fake = Fake::with_files(&[("a", "")]);
    fake.state().walks = Some(Vec::new());
    let mut screen = fake.open(&empty_folder("go to"));
    screen.press("ctrl-e").type_text("a").press("enter");
    let old = fake.state().walks.as_ref().unwrap().len();
    fake.end(&mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("news:Still reading the folder…"));
    let walks = fake.state().walks.clone().unwrap();
    assert_eq!(walks.len(), old + 1);
    fake.list(walks[old], &["a"], COMPLETE, &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("front:a"));
}
