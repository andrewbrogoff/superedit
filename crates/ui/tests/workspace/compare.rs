//! Comparing the file on disk with the text in the window: taking single changes, all of them, or saving the own text.

use crate::buttons::hears;
use crate::command_list::{run, why_not};
use crate::fake::{Fake, LARGE, NOT_TEXT, Repo, hunk, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, MouseButton};
use proptest::prelude::*;
use protocol::{ChangeKind, Failure, FileStatus, Side};

const THEIRS: &str = "one\nTWO\nthree\nfour\nfive\nsix\n";
const MINE: &str = "one\ntwo\nthree\nfour\nfive\n6\n";

/// Opens `a.rs` with an unsaved `mine`, while another program has written `theirs`.
fn clash(theirs: &str, mine: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.rs", "x"), ("b.rs", "b")]);
    let mut screen = fake.open(&empty_folder("compare"));
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    // Pasted, because typing brings brackets and indentation.
    screen.cx.write_to_clipboard(gpui::ClipboardItem::new_string(mine.into()));
    screen.press(if mine.is_empty() { "ctrl-a backspace" } else { "ctrl-a ctrl-v" });
    fake.write("a.rs", Some(theirs));
    fake.work(&mut screen);
    (fake, screen)
}

/// The same, and compares both.
fn compare(theirs: &str, mine: &str) -> (Fake, Screen) {
    let (fake, mut screen) = clash(theirs, mine);
    screen.click("button:Compare");
    fake.work(&mut screen);
    (fake, screen)
}

#[track_caller]
fn sees(screen: &mut Screen, names: &[&str]) {
    for name in names {
        assert!(screen.sees(name), "{name}");
    }
}

const SAME: &str = "instead:The file on disk and your text are the same.";

#[test]
fn it_shows_the_file_against_the_text_and_takes_single_changes() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    sees(
        &mut screen,
        &[
            "front:a.rs (on disk)",
            "compared:- on disk, + your text: a.rs",
            "keyboard:Change 1 of 2, line 2",
            "row:line 1: one",
            "row:their line 2: TWO",
            "row:your line 2: two",
            "row:line 3: three",
            "row:Change 2 of 2, line 6",
            "row:their line 6: six",
            "row:your line 6: 6",
        ],
    );
    // Only Git goes by single lines. Here the button and its key are about the chosen change, whatever is marked.
    screen.press("down shift-down shift-down space");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [MINE.replace("two", "TWO")]);
    sees(&mut screen, &["keyboard:Change 1 of 1, line 6", "changed on disk:a.rs", "row:line 3: three"]);
    screen.click("button:Take theirs");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [THEIRS]);
    // Now nothing is left to choose.
    sees(&mut screen, &[SAME, "button:Open file"]);
    for name in ["changed on disk:a.rs", "●:a.rs", "button:Save mine", "button:Use all of theirs", "button:Take theirs"]
    {
        assert!(!screen.sees(name), "{name}");
    }
    screen.check_keyboard();
    assert!(fake.saves().is_empty());
}

/// As from what Git says. The marks are apart from the chosen change.
#[test]
fn their_lines_and_mine_can_be_copied() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    let copied = |screen: &mut Screen, keys| {
        screen.press(keys).press("ctrl-c");
        screen.cx.read_from_clipboard().and_then(|item| item.text()).unwrap()
    };
    assert_eq!(copied(&mut screen, "down down"), "TWO\n");
    assert_eq!(copied(&mut screen, "shift-up"), "one\nTWO\n");
    assert_eq!(copied(&mut screen, "shift-down shift-down shift-down"), "TWO\nthree\n");
    assert_eq!(copied(&mut screen, "up up up shift-down shift-down"), "one\ntwo\n");
    screen.press("space");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [MINE.replace("two", "TWO")]);
}

#[test]
fn each_step_can_be_undone_right_there() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.press("space");
    fake.work(&mut screen);
    screen.press("ctrl-z");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [MINE]);
    sees(&mut screen, &["row:your line 2: two"]);
    screen.press("ctrl-shift-z");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [MINE.replace("two", "TWO")]);
    assert!(!screen.sees("row:your line 2: two"));

    screen.click("button:Use all of theirs");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [THEIRS]);
    sees(&mut screen, &[SAME]);
    screen.press("ctrl-z");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [MINE.replace("two", "TWO")]);
    sees(&mut screen, &["row:your line 6: 6", "●:a.rs"]);
}

#[test]
fn my_text_is_saved_and_the_view_says_so() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.press("space");
    fake.work(&mut screen);
    screen.click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), MINE.replace("two", "TWO"));
    sees(&mut screen, &[SAME]);
    assert!(!screen.sees("●:a.rs") && !screen.sees("changed on disk:a.rs"));
}

/// The second press is about something that the user has not seen yet.
#[test]
fn a_press_counts_only_for_the_text_that_was_compared() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.press("space space").click("button:Use all of theirs").click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [MINE.replace("two", "TWO")]);
    assert!(fake.saves().is_empty());
    screen.press("space");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [THEIRS]);
}

#[test]
fn it_follows_the_file_and_a_later_one_is_not_overwritten() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    // The window does not know of it yet.
    let later = THEIRS.replace("TWO", "later");
    fake.write("a.rs", Some(&later));
    screen.click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), later);
    sees(&mut screen, &["row:their line 2: later", "changed on disk:a.rs"]);

    // It arrives while the button is down.
    for button in ["button:Save mine", "button:Take theirs", "button:Use all of theirs"] {
        let newest = format!("{button}\n{later}");
        screen.click_during(button, |screen| {
            fake.write("a.rs", Some(&newest));
            fake.work(screen);
        });
        fake.work(&mut screen);
        assert_eq!((fake.read("a.rs").unwrap(), screen.texts()), (newest, vec![MINE.into()]));
    }
}

/// An agent writes the same text again, or Git asks for something. That is no reason to miss a click.
#[test]
fn a_click_counts_if_nothing_has_changed() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.click_during("button:Take theirs", |screen| {
        fake.write("a.rs", Some("something else"));
        fake.write("a.rs", Some(THEIRS));
        fake.end(screen); // The new backend has everything read again.
        fake.work(screen);
    });
    assert_eq!(screen.texts(), [MINE.replace("6", "six")]);
}

#[test]
fn it_shows_what_was_typed_since_and_leads_to_the_line() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.press("f7 down down down down enter");
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs", "caret:6:1", "behind:a.rs (on disk)"]);
    screen.type_text("new ").press("ctrl-tab");
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs (on disk)", "row:your line 6: new 6"]);
    // The same button leads to the same view, where the same line is chosen.
    screen.press("pageup down").click("tab:a.rs").click("button:Compare");
    sees(&mut screen, &["keyboard:line 1: one"]);
    fake.work(&mut screen);
    sees(&mut screen, &["keyboard:line 1: one", "row:your line 6: new 6"]);
}

#[test]
fn a_file_that_is_gone_can_only_be_written_again() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    fake.write("a.rs", None);
    fake.work(&mut screen);
    let reason = format!("{}: no such file", path("a.rs"));
    sees(&mut screen, &[&format!("instead:There is nothing to compare, because the file cannot be read: {reason}")]);
    assert!(!screen.sees("button:Use all of theirs"));
    screen.click("tab:a.rs");
    assert!(screen.sees("button:Choose") && !screen.sees("button:Compare"));
    screen.click("tab:a.rs (on disk)");
    fake.work(&mut screen);
    screen.click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), MINE);
    sees(&mut screen, &[SAME]);
}

#[test]
fn the_question_leads_there_too_and_the_window_stays_open() {
    let (fake, mut screen) = clash(THEIRS, MINE);
    assert!(!screen.cx.simulate_close());
    screen.cx.run_until_parked();
    screen.click("button:Save").click("button:Compare");
    fake.work(&mut screen);
    sees(&mut screen, &["keyboard:Change 1 of 2, line 2"]);
    screen.click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), MINE);
    assert!(screen.is_open(), "the user has gone on");
}

/// The text is being saved, and then the window would close.
#[test]
fn using_all_of_theirs_ends_a_pending_close() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.click("button:Save mine");
    assert!(!screen.cx.simulate_close());
    screen.cx.run_until_parked();
    screen.click("button:Use all of theirs");
    fake.work(&mut screen);
    assert!(screen.is_open());
}

/// Three lines above and below each change, and none twice.
#[test]
fn it_shows_a_few_lines_around_each_change() {
    let text = |changed: &[u32]| -> String {
        (1..=20).map(|line| if changed.contains(&line) { "x\n".into() } else { format!("{line}\n") }).collect()
    };
    let (_, mut screen) = compare(text(&[]).trim_end(), &text(&[2, 7]));
    let rows = hears(&mut screen, "ListBoxOption");
    let rows: Vec<_> = rows.iter().map(|row| row["label"].as_str().unwrap()).collect();
    let change = |line: u32| vec![format!("their line {line}: {line}"), format!("your line {line}: x")];
    let same = |lines: std::ops::RangeInclusive<u32>| lines.map(|line| format!("line {line}: {line}")).collect();
    let expected = [
        vec!["Change 1 of 3, line 2".into()],
        same(1..=1),
        change(2),
        same(3..=5),
        vec!["Change 2 of 3, line 7".into()],
        same(6..=6),
        change(7),
        same(8..=10),
        vec!["Change 3 of 3, line 20".into()],
        same(17..=19),
        vec!["their line 20: 20".into(), "The file ends here, without a line ending".into(), "your line 20: 20".into()],
    ];
    assert_eq!(rows, expected.concat());
}

#[test]
fn other_documents_do_not_touch_it() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.double_click("tree:b.rs");
    fake.work(&mut screen);
    screen.type_text("1").click("tab:a.rs (on disk)");
    fake.write("b.rs", Some("newer"));
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [MINE, "1b"]);
    sees(&mut screen, &["row:their line 2: TWO", "changed on disk:b.rs"]);
    screen.click("close:b.rs").click("button:Discard");
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs (on disk)", "row:their line 2: TWO"]);
}

/// Two unsaved documents, and the buttons are only about the one that is compared.
#[test]
fn saving_or_giving_up_a_text_leaves_the_other_documents_alone() {
    for (button, first) in [("Use all of theirs", THEIRS), ("Save mine", MINE)] {
        let (fake, mut screen) = compare(THEIRS, MINE);
        screen.double_click("tree:b.rs");
        fake.work(&mut screen);
        screen.type_text("1").click("tab:a.rs (on disk)").click(&format!("button:{button}"));
        fake.work(&mut screen);
        assert_eq!([fake.read("a.rs").unwrap(), fake.read("b.rs").unwrap()], [first, "b"]);
        fake.write("b.rs", Some("newer"));
        fake.work(&mut screen);
        assert_eq!(screen.texts(), [first, "1b"]);
        sees(&mut screen, &["changed on disk:b.rs"]);
    }
}

#[test]
fn it_closes_with_its_document() {
    let (_, mut screen) = compare(THEIRS, MINE);
    screen.click("tab:a.rs").press("ctrl-f4").click("button:Discard");
    assert!(!screen.sees("behind:a.rs (on disk)") && !screen.sees("front:a.rs (on disk)"));
    screen.check_keyboard();

    // From the view itself, with other documents. The next one takes the place, as if the document had been in front.
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.double_click("tree:b.rs");
    fake.work(&mut screen);
    screen.press("alt-insert ctrl-tab").click("close:a.rs").click("button:Discard");
    sees(&mut screen, &["front:b.rs", "behind:Untitled"]);
    assert!(!screen.sees("differences"));
    screen.check_keyboard();
    screen.type_text("1").shows("1b");
}

/// Ctrl+S does what it does in the document itself, as long as the view shows the file that would be replaced.
#[test]
fn the_shortcut_saves_the_text_that_is_compared() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.press("ctrl-s");
    sees(&mut screen, &["question:Another program changed a.rs"]);
    screen.click("button:Cancel").click("tab:a.rs");
    fake.write("a.rs", Some("x")); // As it was opened, so the conflict is over.
    fake.work(&mut screen);
    screen.click("tab:a.rs (on disk)").press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), "x", "the view has still shown another file");
    sees(&mut screen, &["row:their line 1: x"]);
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), MINE);
    sees(&mut screen, &["front:a.rs (on disk)", SAME]);
}

#[test]
fn the_list_of_commands_saves_it_too() {
    let (_, mut screen) = compare(THEIRS, MINE);
    assert_eq!(why_not(&mut screen, "Go to a line…"), "No text is in front.");
    run(&mut screen, "Save");
    sees(&mut screen, &["question:Another program changed a.rs"]);
}

#[test]
fn closing_the_comparison_leads_to_its_document() {
    let closes: [fn(&mut Screen); 2] =
        [|screen| _ = screen.press("ctrl-f4"), |screen| _ = screen.click("close:a.rs (on disk)")];
    for close in closes {
        let (fake, mut screen) = compare(THEIRS, MINE);
        screen.double_click("tree:b.rs");
        fake.work(&mut screen);
        screen.click("tab:a.rs (on disk)");
        close(&mut screen);
        assert!(screen.sees("front:a.rs") && !screen.sees("behind:a.rs (on disk)"));
        screen.check_keyboard();
    }
}

/// The place of a new document can be taken. It can be compared with what is there, until the user takes another place.
#[test]
fn a_new_document_is_compared_as_long_as_it_wants_that_place() {
    let fake = Fake::with_files(&[]);
    let mut screen = fake.open(&empty_folder("compare"));
    fake.write("b.txt", Some("theirs"));
    screen.press("shift-escape alt-insert").type_text("new").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("b.txt").into()));
    fake.work(&mut screen);
    screen.click("button:Compare");
    fake.work(&mut screen);
    sees(&mut screen, &["row:their line 1: theirs", "row:your line 1: new", "name taken:b.txt"]);
    screen.click("tab:b.txt").click("button:Choose").click("button:Cancel");
    fake.work(&mut screen);
    sees(&mut screen, &["front:Untitled"]);
    assert!(!screen.sees("tab:b.txt (on disk)"));
}

/// Undo reads the file again, because the view shows the text. The text as it was opened must not be replaced by that.
#[test]
fn what_was_undone_can_be_made_again() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    let still_differs = |screen: &mut Screen, theirs: &str| {
        let line = format!("row:their line {theirs}");
        sees(screen, &["changed on disk:a.rs", &line, "row:your line 1: x", "button:Take theirs"]);
        assert_eq!(screen.texts(), ["x"]);
    };
    screen.press("ctrl-z");
    fake.work(&mut screen);
    still_differs(&mut screen, "2: TWO");
    // Another program goes on, and the user has still not chosen.
    fake.write("a.rs", Some("later"));
    fake.work(&mut screen);
    still_differs(&mut screen, "1: later");
    screen.press("ctrl-shift-z");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [MINE]);

    // The text as it was opened is not in the file, so closing asks.
    screen.press("ctrl-z").click("close:a.rs");
    sees(&mut screen, &["question:Save the changes in a.rs?"]);
    screen.click("button:Cancel");
    fake.work(&mut screen);
    screen.click("button:Use all of theirs");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["later"]);
    sees(&mut screen, &[SAME]);

    // Without a conflict, the text follows its file again.
    fake.write("a.rs", Some("last"));
    fake.work(&mut screen);
    assert!(!screen.sees("changed on disk:a.rs") && screen.texts() == ["last"]);
}

/// Then nothing is left to choose, and what was undone is still not lost.
#[test]
fn undo_can_end_the_conflict_and_redo_goes_on() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.press("ctrl-z");
    fake.write("a.rs", Some("x"));
    fake.work(&mut screen);
    sees(&mut screen, &[SAME]);
    assert!(!screen.sees("changed on disk:a.rs") && !screen.sees("●:a.rs"));
    screen.press("ctrl-shift-z");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [MINE]);
    sees(&mut screen, &["●:a.rs", "row:their line 1: x"]);
}

/// The view was behind while the file went back to what it was when it was opened. So there is no conflict any more that would stop
/// a save.
#[test]
fn my_text_replaces_only_the_file_that_is_shown() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.click("tab:a.rs");
    fake.write("a.rs", Some("x"));
    fake.work(&mut screen);
    screen.click("tab:a.rs (on disk)");
    sees(&mut screen, &["row:their line 2: TWO"]);
    screen.click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), "x");
    sees(&mut screen, &["row:their line 1: x"]);
    screen.click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), MINE);
}

/// The view was behind when a third version arrived, and the user saves before it shows that one.
#[test]
fn my_text_does_not_replace_a_version_that_was_never_shown() {
    let saves: [fn(&mut Screen); 2] =
        [|screen| _ = screen.click("button:Save mine"), |screen| _ = screen.press("ctrl-s")];
    for save in saves {
        let (fake, mut screen) = compare(THEIRS, MINE);
        screen.click("tab:a.rs");
        fake.write("a.rs", Some("third"));
        fake.work(&mut screen);
        screen.click("tab:a.rs (on disk)");
        sees(&mut screen, &["row:their line 2: TWO"]);
        save(&mut screen);
        assert!(!screen.sees("question:Another program changed a.rs"), "it would be about what the view does not show");
        fake.work(&mut screen);
        assert_eq!((fake.read("a.rs").unwrap(), fake.saves().len()), ("third".into(), 0));
        sees(&mut screen, &["row:their line 1: third", "changed on disk:a.rs"]);
    }
}

/// Without the file, "Save mine" takes the place of the button that has the keyboard.
#[test]
fn the_keyboard_does_not_go_from_one_button_to_another() {
    for (is_gone, expected) in [(false, THEIRS), (true, MINE)] {
        let (fake, mut screen) = compare(THEIRS, MINE);
        screen.press("tab tab tab"); // "Use all of theirs" is behind the two arrows.
        if is_gone {
            fake.write("a.rs", None);
            fake.work(&mut screen);
            sees(&mut screen, &["button:Save mine"]);
        }
        screen.press_button();
        fake.work(&mut screen);
        assert_eq!((screen.texts(), fake.saves().len()), (vec![expected.to_owned()], 0));
        screen.check_keyboard();
    }
}

/// The document of a file belongs there, whatever the user answers.
#[test]
fn no_answer_leaves_the_comparison_as_it_is() {
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.click("tab:a.rs").click("button:Choose").click("button:Cancel").click("tab:a.rs (on disk)");
    fake.work(&mut screen);
    sees(&mut screen, &["front:a.rs (on disk)", "row:their line 2: TWO", "changed on disk:a.rs"]);
}

/// Another document can have the same line at the same place when the mouse button goes up.
#[test]
fn a_click_compares_only_the_document_on_which_it_began() {
    let (fake, mut screen) = clash(THEIRS, MINE);
    screen.double_click("tree:b.rs");
    fake.work(&mut screen);
    screen.type_text("1");
    fake.write("b.rs", Some("newer"));
    fake.work(&mut screen);
    screen.click_during("button:Compare", |screen| {
        screen.press("ctrl-tab");
        sees(screen, &["front:a.rs", "button:Compare"]);
        // After a key, GPUI counts a release only once the mouse has moved.
        let place = screen.place("button:Compare").unwrap();
        screen.cx.simulate_mouse_move(place, MouseButton::Left, Modifiers::none());
    });
    fake.work(&mut screen);
    assert!(screen.sees("front:a.rs") && !screen.sees("differences"));
}

/// Compares a text while the dialog is open in which the user chooses another place for it.
fn compare_while_choosing_a_place() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.rs", "old")]);
    let mut screen = fake.open(&empty_folder("compare"));
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.type_text("1").press("ctrl-s");
    fake.work(&mut screen);
    fake.state().save_failure = None;
    screen.click("button:Save as");
    for name in ["a.rs", "b.rs"] {
        fake.write(name, Some("theirs"));
    }
    fake.work(&mut screen);
    screen.click("button:Compare");
    fake.work(&mut screen);
    (fake, screen)
}

#[test]
fn my_text_is_not_saved_while_another_place_is_chosen() {
    let (fake, mut screen) = compare_while_choosing_a_place();
    let saves = fake.saves().len();
    screen.click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!((fake.saves().len(), fake.read("a.rs").unwrap()), (saves, "theirs".into()));
    let line = "notice:a.rs was not saved: the disk is full";
    sees(&mut screen, &[&format!("{line}. Choose a place for it in the dialog that is open, or close the dialog.")]);

    screen.cx.simulate_new_path_selection(|_| None);
    screen.cx.run_until_parked();
    sees(&mut screen, &[line, "row:their line 1: theirs"]);
    screen.click("button:Save mine");
    assert!(!screen.sees("button:Save as"), "no dialog opens during a save");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.rs").unwrap(), "1old");
    sees(&mut screen, &[SAME]);
}

/// Both places hold the same text, so only the path tells them apart.
#[test]
fn the_comparison_does_not_go_along_to_another_place() {
    let (fake, mut screen) = compare_while_choosing_a_place();
    screen.press("alt-insert").click("tab:a.rs (on disk)"); // The tab beside the comparison is another one.
    fake.work(&mut screen);
    screen.click_during("button:Save mine", |screen| {
        screen.cx.simulate_new_path_selection(|_| Some(path("b.rs").into()));
        fake.work(screen);
    });
    fake.work(&mut screen);
    sees(&mut screen, &["front:b.rs", "name taken:b.rs"]);
    assert!(!screen.sees("differences"));
    assert_eq!([fake.read("a.rs"), fake.read("b.rs")], [Some("theirs".into()), Some("theirs".into())]);
    assert_eq!(screen.texts(), ["1old", ""]);
    screen.check_keyboard();
}

/// Such a file is there, but it cannot be taken, and a save would cut or replace what nobody has seen.
#[test]
fn a_file_that_is_no_whole_text_any_more_is_not_compared() {
    let large = format!("{LARGE}more");
    let line = |reason: &str| format!("notice:The file of a.rs cannot be read: {reason}");
    let too_large = line("the file is larger than 8 MiB, which is the most superedit can change");
    let only_the_start =
        "notice:a.rs cannot be changed here: it is larger than 8 MiB, and only the first 8 MiB are shown.".to_owned();
    let not_text = line("only text can be opened");
    for (mine, now, reason, left) in [
        (MINE, &*large, too_large, MINE),
        (MINE, NOT_TEXT, not_text, MINE),
        (THEIRS, &*large, only_the_start, LARGE), // Nothing was unsaved, so the document follows the file.
    ] {
        let (fake, mut screen) = compare(THEIRS, MINE);
        if mine == THEIRS {
            screen.click("button:Use all of theirs");
            fake.work(&mut screen);
        }
        // The tab beside the comparison is another one.
        screen.double_click("tree:b.rs");
        fake.work(&mut screen);
        screen.click("tab:a.rs (on disk)");
        fake.work(&mut screen);
        fake.write("a.rs", Some(now));
        fake.work(&mut screen);
        sees(&mut screen, &["front:a.rs", &reason]);
        assert!(!screen.sees("differences") && !screen.sees("button:Compare"), "{reason}");
        screen.check_keyboard();
        screen.press("ctrl-s");
        fake.work(&mut screen);
        assert_eq!((screen.texts(), fake.saves().len()), (vec![left.to_owned(), "b".into()], 0));
        assert_eq!(fake.read("a.rs").unwrap(), now);
    }
}

/// The view was behind, or a question was open, when the file grew. A press comes before the file was read again.
#[test]
fn a_file_that_grew_unseen_is_neither_compared_nor_replaced() {
    let large = format!("{LARGE}more");
    let grown = |screen: &mut Screen, fake: &Fake| {
        fake.write("a.rs", Some(&large));
        fake.work(screen);
    };
    let (fake, mut screen) = compare(THEIRS, MINE);
    screen.click("tab:a.rs");
    grown(&mut screen, &fake);
    screen.click("tab:a.rs (on disk)").click("button:Save mine");
    fake.work(&mut screen);
    assert!(screen.sees("front:a.rs") && !screen.sees("differences"));
    screen.check_keyboard();

    let (other, mut screen) = clash(THEIRS, MINE);
    screen.click("button:Choose");
    grown(&mut screen, &other);
    screen.click("button:Compare");
    other.work(&mut screen);
    assert!(screen.sees("front:a.rs") && !screen.sees("differences"));
    for fake in [fake, other] {
        assert_eq!((fake.saves().len(), fake.read("a.rs").unwrap()), (0, large.clone()));
    }
    assert_eq!(screen.texts(), [MINE]);
}

/// There is one view for both.
#[test]
fn what_git_says_and_the_comparison_take_turns() {
    let (fake, mut screen) = clash(THEIRS, MINE);
    fake.change_repo(&mut screen, |repo: &mut Repo| {
        repo.files.push(FileStatus { path: path("a.rs"), staged: None, unstaged: Some(ChangeKind::Modified) });
        *repo.hunks(&path("a.rs"), Side::Unstaged) = vec![hunk(0, 0, "-git\n+GIT")];
    });
    screen.press("alt-0").double_click("change:Changes:a.rs:M");
    fake.settle(&mut screen);
    sees(&mut screen, &["front:a.rs (changes)", "row:new line 1: GIT"]);
    screen.press("ctrl-z ctrl-s"); // Nothing to undo or to save there.
    assert!(!screen.sees("button:Save mine"));
    assert_eq!(screen.texts(), [MINE]);

    screen.click("tab:a.rs").click("button:Compare");
    fake.settle(&mut screen);
    sees(&mut screen, &["front:a.rs (on disk)", "row:their line 2: TWO"]);
    assert!(!screen.sees("tab:a.rs (changes)"));
    screen.double_click("change:Changes:a.rs:M");
    fake.settle(&mut screen);
    sees(&mut screen, &["front:a.rs (changes)", "row:new line 1: GIT"]);
}

#[test]
fn a_very_large_difference_still_has_the_buttons_for_everything() {
    let (fake, mut screen) = compare(&"a\n".repeat(50_000), &"b\n".repeat(50_000));
    sees(&mut screen, &["row:their line 1: a"]);
    let theirs = "a\n".repeat(50_001);
    fake.write("a.rs", Some(&theirs));
    fake.work(&mut screen);
    let text = "This is more than 100000 lines, too much to show. The buttons above still work.";
    sees(&mut screen, &[&format!("instead:{text}")]);
    screen.press("space"); // There is no change to choose.
    screen.click("button:Use all of theirs");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [theirs]);
}

/// A few lines that are often the same, with every kind of ending. The last one can be without.
fn text() -> impl Strategy<Value = String> {
    let line = (prop::sample::select(vec!["", "a", "b", "é", "a\rb"]), prop::sample::select(vec!["\n", "\r\n", "\r"]));
    (prop::collection::vec(line, 0..6), prop::sample::select(vec!["", "a", "b\r"])).prop_map(|(lines, last)| {
        let lines: String = lines.into_iter().map(|(line, ending)| format!("{line}{ending}")).collect();
        lines + last
    })
}

/// The lines of a text, as the view names them. They are those of the editor, so the view can lead to one.
fn lines(text: &str) -> Vec<String> {
    text.replace("\r\n", "\n").replace('\r', "\n").split_terminator('\n').map(String::from).collect()
}

/// Without the shown changes, both texts must be the same, and every shown line must be where the view says it is.
fn check_rows(screen: &mut Screen, theirs: &str, mine: &str) -> usize {
    let [mut theirs, mut mine] = [theirs, mine].map(|text| lines(text).into_iter().map(Some).collect::<Vec<_>>());
    let mut changes = 0;
    for row in hears(screen, "ListBoxOption") {
        let row = row["label"].as_str().unwrap().trim_end_matches('␍').to_owned();
        changes += usize::from(row.starts_with("Change "));
        let Some((which, (number, line))) =
            row.split_once("line ").and_then(|(which, rest)| Some((which, rest.split_once(": ")?)))
        else {
            continue;
        };
        let place = number.parse::<usize>().unwrap() - 1;
        match which {
            "their " => assert_eq!(theirs[place].take().as_deref(), Some(line)),
            "your " => assert_eq!(mine[place].take().as_deref(), Some(line)),
            _ => assert_eq!(mine[place].as_deref(), Some(line)),
        }
    }
    let left = |lines: Vec<Option<String>>| lines.into_iter().flatten().collect::<Vec<_>>();
    assert_eq!(left(theirs), left(mine));
    changes
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 60, failure_persistence: None, ..ProptestConfig::default() })]

    /// However the changes are taken, in the end the text is that of the file, and the conflict is over.
    #[test]
    fn taking_all_changes_in_any_order_gives_the_file(
        theirs in text(), mine in text(), order in prop::collection::vec(0..6_usize, 12),
    ) {
        prop_assume!(theirs != mine);
        // The editor writes one kind of ending when it pastes. So the texts change places, and Undo brings the first back.
        let (fake, mut screen) = clash(&mine, "x y");
        screen.press("ctrl-s").click("button:Use theirs");
        fake.work(&mut screen);
        prop_assert_eq!(screen.texts(), [mine.clone()]);
        screen.press("ctrl-end").type_text("1").press("backspace");
        fake.write("a.rs", Some(&theirs));
        fake.work(&mut screen);
        screen.click("button:Compare");
        fake.work(&mut screen);
        for choice in order {
            let mine = screen.texts().remove(0);
            if mine == theirs {
                break;
            }
            let changes = check_rows(&mut screen, &theirs, &mine);
            screen.press("pageup pageup").press("f7 ".repeat(choice % changes).trim_end());
            screen.press("space");
            fake.work(&mut screen);
        }
        sees(&mut screen, &[SAME]);
        prop_assert_eq!(screen.texts(), [theirs]);
        prop_assert!(!screen.sees("changed on disk:a.rs") && !screen.sees("●:a.rs"));
    }
}
