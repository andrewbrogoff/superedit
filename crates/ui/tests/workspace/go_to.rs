//! Going to a file by a part of its path, and to a line by its number.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use proptest::prelude::*;
use protocol::{Failure, Response};

const COMPLETE: Result<Response, Failure> = Ok(Response::Paths { more: false });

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

#[test]
fn the_best_file_comes_first() {
    for (typed, best_first) in [
        // Letters that follow each other, that start words, and that are in the name.
        ("ree", &["ui/trees_and_more.rs", "ui/xrxexe.rs"][..]),
        ("gtf", &["src/go_to_file.rs", "src/xgxtxf.rs"]),
        ("gtf", &["src/GoToFile.java", "src/digestfile.java"]),
        ("tree", &["ui/tree.rs", "tree/ui.rs"]),
        ("m", &["main_xm.rs", "xm.rs"]),
        ("tree", &["tree_b.rs", "tree_ab_c.rs"]),
        ("mn", &["a/mn", "b/mn"]),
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
    let names = ["a", "b", "src/c"];
    let (fake, mut screen) = open(&names);
    screen.press("escape");
    for name in names {
        go(name, &fake, &mut screen);
    }
    for front in ["b", "c", "b"] {
        screen.press("ctrl-e enter");
        assert!(screen.sees(&format!("front:{front}")) && !screen.sees("picker"));
    }
    screen.press("ctrl-e");
    assert_eq!(listed(&names, &mut screen), ["src/c", "a"]);
    screen.press("up down enter");
    assert!(screen.sees("front:a"));
    // They also win if others fit as well.
    screen.press("ctrl-tab ctrl-tab ctrl-f4 ctrl-e").type_text("c");
    fake.write("c", Some(""));
    fake.work(&mut screen);
    assert_eq!(listed(&["c", "src/c"], &mut screen), ["src/c", "c"]);
    assert!(screen.press("down down").sees("chosen:c:"), "a file is there twice");
    // One that is gone is not offered again.
    fake.write("src/c", None);
    screen.press("escape");
    go("src/c", &fake, &mut screen);
    screen.press("ctrl-e");
    assert_eq!(listed(&names, &mut screen), ["a"]);
}

#[test]
fn the_line_behind_a_file_is_gone_to() {
    for (place, caret) in
        [(":2", "2:1"), (":3:4", "3:4"), (":2:99", "2:4"), (":0:0", "1:1"), (":99999999999999999999:2", "3:2")]
    {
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
    // The other threads get no time between the two keys.
    for key in ["b", "enter"] {
        screen.cx.update(|window, cx| window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx));
    }
    fake.work(&mut screen);
    assert!(screen.sees("front:b"));
    screen.press("ctrl-e").type_text("a").click("chosen:a:");
    fake.work(&mut screen);
    assert!(screen.sees("front:a"));
    // The line under the mouse is another one by now, and nobody has seen that.
    screen.press("ctrl-e").type_text("a").press_and_click("backspace", "chosen:a:");
    assert!(screen.sees("front:a") && screen.sees("chosen:b:"));
    // Whoever types on does not want the first file any more.
    for key in ["b", "enter", "a"] {
        screen.cx.update(|window, cx| window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx));
    }
    fake.work(&mut screen);
    assert!(screen.sees("front:a") && screen.sees("picker"));
}

#[test]
fn the_list_ends_after_the_hundred_best_files() {
    let name = |number| format!("x{number:03}{}", if number < 50 { " and more" } else { "" });
    let names: Vec<_> = (0..150).map(name).collect();
    let (_, mut screen) = open(&names.iter().map(String::as_str).collect::<Vec<_>>());
    screen.type_text("x").press(&vec!["down"; 120].join(" "));
    assert!(screen.sees("chosen:x149:"));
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
fn a_text_with_a_line_ending_stays_a_single_line() {
    let (_, mut screen) = open(&["a b", "c/a b"]);
    screen.cx.write_to_clipboard(gpui::ClipboardItem::new_string("a\n b\n".into()));
    screen.press("ctrl-v");
    assert!(screen.sees("chosen:a b:"));
    assert!(screen.press("home").type_text("c/").sees("chosen:a b:c"));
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
    fake.list(first[0], &names[1..], Ok(Response::Paths { more: true }), &mut screen);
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
