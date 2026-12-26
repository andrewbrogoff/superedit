//! Renaming: the box for the name, and that all texts change or none.

use crate::fake::{FOLDER, Fake, LARGE, path, stamp};
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, point, px};
use protocol::{Base, Failure, FileEdits, LanguageAsk, Response, TextEdit};
use text::Point;

const A: &str = "def area(): pass\narea()\n";
const B: &str = "from a import area\n";
const C: &str = "import a\na.area()\n";

/// Opens a window with `a.py` in front and `b.py` behind it. `c.py` has no tab.
fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", A), ("b.py", B), ("c.py", C)]);
    let mut screen = fake.open(&empty_folder("rename"));
    for name in ["tree:b.py", "tree:a.py"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    (fake, screen)
}

/// Opens the box at `area`, types the name, and returns the version of the text that the question is about.
fn ask(fake: &Fake, screen: &mut Screen, name: &str) -> u64 {
    screen.press("ctrl-right ctrl-right shift-f6").type_text(name).press("enter");
    let (at, ask) = fake.questions().remove(0);
    assert_eq!((at.path, ask), (path("a.py"), LanguageAsk::Rename { name: name.into() }));
    assert_eq!(at.point.line, 0);
    at.version
}

fn edits(name: &str, base: Base, places: &[(u32, u32)], insert: &str) -> FileEdits {
    let edit = |&(line, utf16): &(u32, u32)| {
        let start = Point { line, utf16 };
        TextEdit { start, end: Point { utf16: utf16 + 4, ..start }, insert: insert.into() }
    };
    FileEdits { path: path(name), base, edits: places.iter().map(edit).collect() }
}

/// What the server answers if all three files are as they were at first.
fn all_files(insert: &str) -> Vec<FileEdits> {
    vec![
        edits("a.py", Base::Version(0), &[(0, 4), (1, 0)], insert),
        edits("b.py", Base::Version(0), &[(0, 14)], insert),
        edits("c.py", Base::Disk(stamp(C)), &[(1, 2)], insert),
    ]
}

fn renamed(files: Vec<FileEdits>) -> Result<Response, Failure> {
    Ok(Response::Rename { files, warning: None })
}

/// Fails if any text on the screen or on the disk is not as it was at first, or if the user was not told.
#[track_caller]
fn nothing_was_changed(fake: &Fake, screen: &mut Screen, reason: &str) {
    assert_eq!([fake.read("a.py"), fake.read("b.py"), fake.read("c.py")].map(Option::unwrap), [A, B, C]);
    assert!(!screen.sees("button:Save all"));
    let line = format!("notice:area was not renamed, and nothing was changed: {reason}");
    assert!(screen.sees(&line), "{line}");
}

#[test]
fn a_file_gets_no_new_name_while_a_name_in_the_code_changes() {
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    screen.click("tree:c.py").press("shift-f6 d enter");
    assert!(screen.sees("notice:Wait for the last rename to finish."));
    fake.work(&mut screen);
    assert!(fake.read("c.py").is_some());
}

/// Shift is often still held after a capital letter.
#[test]
fn enter_confirms_the_name_also_with_shift() {
    let (fake, mut screen) = open();
    screen.press("ctrl-right ctrl-right shift-f6").type_text("AREA").press("shift-enter");
    assert_eq!(fake.questions().remove(0).1, LanguageAsk::Rename { name: "AREA".into() });
}

/// The box has no line numbers, so its text starts at its edge.
#[test]
fn a_click_in_the_box_goes_to_that_letter() {
    let (fake, mut screen) = open();
    screen.press("ctrl-right ctrl-right shift-f6");
    let field = screen.cx.debug_bounds("new name").unwrap();
    screen.cx.simulate_click(field.origin + point(px(1.1 * 7.8), px(10.0)), Modifiers::none());
    screen.type_text("X").press("enter");
    assert_eq!(fake.questions().remove(0).1, LanguageAsk::Rename { name: "aXrea".into() });
}

#[test]
fn all_files_change_and_none_is_saved_before_the_user_wants_it() {
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    assert!(screen.sees("work:Renaming area…"));
    fake.answer(renamed(all_files("size")), &mut screen);
    fake.work(&mut screen);
    let new = [A, B, C].map(|text| text.replace("area", "size"));
    // The file without a tab got one, and the user is still where they were.
    assert_eq!(screen.texts(), [&*new[1], &*new[0], &*new[2]]);
    assert!(screen.sees("front:a.py") && screen.sees("●:c.py") && !screen.sees("work:Renaming area…"));
    nothing_is_saved(&fake);
    assert!(screen.sees("notice:The rename is not saved yet in 3 files."));

    // It is one step for Undo, and typing goes on behind the name.
    screen.type_text("!").shows("def size!(): pass\nsize()\n").press("ctrl-z").shows(&new[0]);
    screen.press("ctrl-z").shows(A).press("ctrl-shift-z").shows(&new[0]);

    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert!(screen.sees("notice:The rename is not saved yet in 2 files."));
    screen.click("button:Save all");
    fake.work(&mut screen);
    assert_eq!(["a.py", "b.py", "c.py"].map(|name| fake.read(name).unwrap()), new);
    // What the user writes there later has nothing to do with the rename.
    screen.type_text("!");
    assert!(!screen.sees("button:Save all"));
}

fn nothing_is_saved(fake: &Fake) {
    assert_eq!(["a.py", "b.py", "c.py"].map(|name| fake.read(name).unwrap()), [A, B, C]);
    assert!(fake.saves().is_empty());
}

#[test]
fn the_keyboard_stays_where_the_user_went_meanwhile() {
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    screen.press("alt-1");
    fake.answer(renamed(all_files("size")), &mut screen);
    fake.work(&mut screen);
    screen.press("x").press("alt-1");
    assert_eq!(screen.text(), A.replace("area", "size"));
    assert!(!screen.sees("tree"), "the key hides the tree only if the tree has the keyboard");
}

/// The largest document grows. The text of its tab stays the same, but it is only the start of the file now.
#[test]
fn a_file_that_grows_too_large_while_the_question_waits_stops_the_rename() {
    let large = format!("{LARGE}more");
    let only_the_start = "big.py cannot be changed here: it is larger than 8 MiB, and only the first 8 MiB are shown";
    let too_large = "the file is larger than 8 MiB, which is the most superedit can change";
    for (is_open, base, reason) in
        [(true, Base::Version(0), only_the_start), (false, Base::Disk(stamp(&large)), too_large)]
    {
        let (fake, mut screen) = open();
        fake.write("big.py", Some(LARGE));
        fake.settle(&mut screen);
        if is_open {
            screen.double_click("tree:big.py");
            fake.work(&mut screen);
            screen.click("tab:a.py");
        }
        ask(&fake, &mut screen, "size");
        let mut files = all_files("size");
        files.push(edits("big.py", base, &[(0, 0)], "size"));
        fake.answer(Ok(Response::Rename { files, warning: Some("Look.".into()) }), &mut screen);
        fake.write("big.py", Some(&large));
        fake.settle(&mut screen);
        let texts = screen.texts();
        screen.click("button:Rename");
        fake.settle(&mut screen);
        assert_eq!(screen.texts(), texts);
        nothing_was_changed(&fake, &mut screen, reason);
    }
}

/// Another program writes the file while the renamed text waits to be saved. The normal save notices that.
#[test]
fn a_file_that_changed_after_the_rename_is_not_overwritten() {
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    fake.answer(renamed(all_files("size")), &mut screen);
    // The files are read, and the texts change. The watcher has not said anything yet.
    while fake.take_messages() | fake.do_file_work() | fake.tell(true) {
        screen.cx.run_until_parked();
    }
    fake.write("c.py", Some("other work"));
    screen.click("button:Save all");
    fake.work(&mut screen);
    assert_eq!(fake.read("c.py").unwrap(), "other work");
    assert_eq!(fake.read("b.py").unwrap(), B.replace("area", "size"));
    assert!(screen.sees("changed on disk:c.py"));
}

#[test]
fn a_rename_in_one_file_needs_no_line() {
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    let mut files = all_files("size");
    files[1].edits.clear();
    fake.answer(renamed(files[..2].to_vec()), &mut screen);
    screen.shows(&A.replace("area", "size"));
    assert!(!screen.sees("button:Save all") && !screen.sees("●:b.py"));
}

#[test]
fn nothing_changes_if_any_text_is_another_one() {
    let reason = "a text was changed in the meantime";
    // The user types in a document that the answer does not even name.
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    screen.press("ctrl-tab").type_text("x").press("ctrl-z");
    fake.answer(renamed(vec![all_files("size").remove(0)]), &mut screen);
    fake.work(&mut screen);
    nothing_was_changed(&fake, &mut screen, reason);
    assert_eq!(screen.texts(), [B, A]);

    // Another program writes the file without a tab.
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    let mut files = all_files("size");
    files[2].base = Base::Disk(stamp("what it held before"));
    fake.answer(renamed(files), &mut screen);
    fake.work(&mut screen);
    nothing_was_changed(&fake, &mut screen, reason);
    assert_eq!(screen.texts(), [B, A]);

    // The server knew other texts of the documents.
    for (index, base) in [(0, Base::Version(7)), (1, Base::Disk(stamp(B))), (2, Base::Version(0))] {
        let (fake, mut screen) = open();
        ask(&fake, &mut screen, "size");
        let mut files = all_files("size");
        files[index].base = base;
        fake.answer(renamed(files), &mut screen);
        fake.work(&mut screen);
        nothing_was_changed(&fake, &mut screen, reason);
        assert_eq!(screen.texts(), [B, A], "file {index}");
    }

    // The user opens or closes the tab of a file that the answer names.
    for keys in ["alt-1 down down enter", "ctrl-tab ctrl-f4"] {
        let (fake, mut screen) = open();
        ask(&fake, &mut screen, "size");
        screen.press(keys);
        fake.work(&mut screen);
        fake.answer(renamed(all_files("size")), &mut screen);
        fake.work(&mut screen);
        nothing_was_changed(&fake, &mut screen, reason);
        assert!(screen.texts().iter().all(|text| [A, B, C].contains(&&**text)), "{keys}");
    }
}

#[test]
fn opening_and_closing_other_tabs_does_not_matter() {
    const RENAMED: &str = "def size(): pass\nsize()\n";
    let cases: [(&str, &[&str]); 4] = [
        ("ctrl-tab ctrl-f4", &[RENAMED]),
        ("alt-1 down down enter", &[B, RENAMED, C]),
        ("alt-insert x", &[B, RENAMED, "x"]), // No server knows a text without a file.
        ("alt-1", &[B, RENAMED]),
    ];
    for (keys, texts) in cases {
        let (fake, mut screen) = open();
        ask(&fake, &mut screen, "size");
        screen.press(keys);
        fake.work(&mut screen);
        fake.answer(renamed(vec![all_files("size").remove(0)]), &mut screen);
        fake.work(&mut screen);
        assert_eq!(screen.texts(), texts, "{keys}");
    }
}

/// The server knew what was typed there, and that text is gone now or is another one.
#[test]
fn closing_a_tab_that_was_edited_changes_nothing() {
    for is_discarded in [true, false] {
        let (fake, mut screen) = open();
        if is_discarded {
            screen.press("ctrl-tab").type_text("+").press("ctrl-tab");
        }
        ask(&fake, &mut screen, "size");
        screen.press("ctrl-tab");
        if is_discarded {
            screen.press("ctrl-f4").click("button:Discard");
        } else {
            screen.type_text("+").press("ctrl-s");
            fake.work(&mut screen);
            screen.press("ctrl-f4");
        }
        assert_eq!(screen.texts(), [A], "the tab is closed");
        fake.answer(renamed(vec![all_files("size").remove(0)]), &mut screen);
        fake.work(&mut screen);
        assert_eq!(screen.texts(), [A], "discarded: {is_discarded}");
        assert!(
            screen.sees("notice:area was not renamed, and nothing was changed: a text was changed in the meantime")
        );
    }
}

/// The user opens a file that had no tab, and types in it. The answer does not name it.
#[test]
fn typing_in_a_file_that_was_opened_since_changes_nothing() {
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    screen.press("alt-1 down down enter");
    fake.work(&mut screen);
    screen.type_text("x");
    fake.answer(renamed(vec![all_files("size").remove(0)]), &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("notice:area was not renamed, and nothing was changed: a text was changed in the meantime"));
    assert!(screen.texts().iter().any(|text| text == A), "{:?}", screen.texts());
    // Also if it is saved and closed again before the answer comes.
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    screen.press("alt-1 down down enter");
    fake.work(&mut screen);
    screen.type_text("x").press("ctrl-s");
    fake.work(&mut screen);
    screen.press("ctrl-f4");
    fake.answer(renamed(vec![all_files("size").remove(0)]), &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("notice:area was not renamed, and nothing was changed: a text was changed in the meantime"));
    assert_eq!(screen.texts(), [B, A]);
    // The next rename is a new start.
    fake.answer(Ok(Response::Completions(vec![])), &mut screen); // The letter had asked for this.
    screen.press("ctrl-home");
    ask(&fake, &mut screen, "size");
    fake.answer(renamed(vec![all_files("size").remove(0)]), &mut screen);
    screen.shows(&A.replace("area", "size"));
}

/// The new tab has another text, but it starts to count its versions from 0 again.
#[test]
fn a_file_that_was_closed_and_opened_again_is_another_text() {
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    screen.press("ctrl-tab ctrl-f4");
    let new = format!("import other\n{B}");
    fake.write("b.py", Some(&new));
    fake.work(&mut screen);
    screen.double_click("tree:b.py");
    fake.work(&mut screen);
    fake.answer(renamed(all_files("size")), &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("notice:area was not renamed, and nothing was changed: a text was changed in the meantime"));
    assert_eq!(screen.texts(), [A, &new]);
}

/// Renames in all three files, and saves none of them.
fn rename_all(fake: &Fake, screen: &mut Screen) {
    ask(fake, screen, "size");
    fake.answer(renamed(all_files("size")), screen);
    fake.work(screen);
}

#[test]
fn a_rename_can_be_undone_in_all_files() {
    let (fake, mut screen) = open();
    rename_all(&fake, &mut screen);
    // A letter that was typed and taken back does not matter, and neither does a save.
    screen.type_text("!").press("ctrl-z ctrl-s");
    fake.work(&mut screen);
    assert!(screen.sees("notice:The rename is not saved yet in 2 files."));
    screen.click("button:Undo in 3 files");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [B, A, C]);
    assert!(!screen.sees("button:Save all") && !screen.sees("button:Dismiss"));
    assert!(screen.sees("●:a.py") && !screen.sees("●:b.py"));
}

#[test]
fn what_was_changed_after_the_rename_is_not_undone() {
    let (fake, mut screen) = open();
    rename_all(&fake, &mut screen);
    screen.type_text("!").press("ctrl-tab ctrl-tab ctrl-z");
    let texts = screen.texts();
    screen.click("button:Undo in 3 files");
    // The user has undone one file already, and has gone on in another.
    let a = A.replace("area", "size").replacen("size", "size!", 1);
    assert_eq!(screen.texts(), [B, &*a, C], "{texts:?}");
    assert!(screen.sees("notice:Nothing was undone in 1 file: changed or closed since the rename"));
    assert!(screen.sees("notice:The rename is not saved yet in 1 file.") && !screen.sees("button:Undo in 3 files"));
}

/// The text of a file was unsaved before the rename, and still is after Undo. But that has nothing to do with the rename.
#[test]
fn undoing_a_rename_leaves_nothing_to_save() {
    let (fake, mut screen) = open();
    screen.press("ctrl-end").type_text("#").press("ctrl-home");
    let version = ask(&fake, &mut screen, "size");
    let mut files = all_files("size");
    files[0].base = Base::Version(version);
    fake.answer(renamed(files), &mut screen);
    fake.work(&mut screen);
    screen.click("button:Undo in 3 files").shows(&format!("{A}#"));
    assert!(screen.sees("●:a.py") && !screen.sees("button:Save all"));
}

/// The save has the old name, so there is still something to save.
#[test]
fn a_save_that_began_before_the_rename_does_not_count() {
    let (fake, mut screen) = open();
    screen.press("ctrl-end").type_text("#").press("ctrl-home");
    let version = ask(&fake, &mut screen, "size");
    screen.press("ctrl-s");
    fake.take_messages();
    let mut files = all_files("size");
    files[0].base = Base::Version(version);
    files.truncate(2);
    fake.answer(renamed(files), &mut screen);
    fake.work(&mut screen);
    assert_eq!(fake.read("a.py").unwrap(), format!("{A}#"));
    assert!(screen.sees("notice:The rename is not saved yet in 2 files."));
}

/// Only the last rename is undone. The first one is still there and still not saved, in all of its files.
#[test]
fn a_second_rename_does_not_forget_the_files_of_the_first() {
    for is_saved_between in [false, true] {
        let (fake, mut screen) = open();
        rename_all(&fake, &mut screen);
        screen.press("shift-f6").type_text("area").press("enter");
        let version = fake.questions()[0].0.version;
        fake.answer(renamed(vec![edits("a.py", Base::Version(version), &[(0, 4), (1, 0)], "area")]), &mut screen);
        fake.work(&mut screen);
        if is_saved_between {
            screen.press("ctrl-s");
            fake.work(&mut screen);
        }
        let unsaved = if is_saved_between { 2 } else { 3 };
        assert!(screen.sees(&format!("notice:The rename is not saved yet in {unsaved} files.")));
        screen.click("button:Undo in 1 file");
        assert!(screen.sees("notice:The rename is not saved yet in 3 files.") && !screen.sees("button:Undo in 1 file"));
        screen.click("button:Save all");
        fake.work(&mut screen);
        let saved = ["a.py", "b.py", "c.py"].map(|name| fake.read(name).unwrap());
        assert_eq!(saved, [A, B, C].map(|text| text.replace("area", "size")));
        assert!(!screen.sees("button:Save all"));
    }
}

/// A server can name a file and change nothing in it. Undoing the rename must not take back what the user did there before.
#[test]
fn a_file_in_which_nothing_changes_is_no_part_of_the_rename() {
    for (length, insert) in [(0, ""), (4, "area")] {
        let (fake, mut screen) = open();
        screen.press("ctrl-end").type_text("#").press("ctrl-home");
        let version = ask(&fake, &mut screen, "size");
        let mut files = all_files("size");
        files[0] = edits("a.py", Base::Version(version), &[(0, 4)], insert);
        files[0].edits[0].end.utf16 = 4 + length;
        fake.answer(renamed(files), &mut screen);
        fake.work(&mut screen);
        assert!(screen.sees("notice:The rename is not saved yet in 2 files."));
        screen.click("button:Undo in 2 files");
        assert_eq!(screen.texts(), [B, &format!("{A}#"), C]);
    }
}

/// The last of the files is the one with the wrong edits.
#[test]
fn edits_that_cannot_be_made_change_nothing() {
    let too_large = "the file is larger than 8 MiB, which is the most superedit can change";
    let stale = "a text was changed in the meantime";
    let huge = "x".repeat(text::MAX_BYTES);
    for (place, insert, reason) in [((9, 0), "size", stale), ((1, 2), &*huge, too_large)] {
        let (fake, mut screen) = open();
        ask(&fake, &mut screen, "size");
        let mut files = all_files("size");
        files[2] = edits("c.py", Base::Disk(stamp(C)), &[place], insert);
        fake.answer(renamed(files), &mut screen);
        fake.work(&mut screen);
        nothing_was_changed(&fake, &mut screen, reason);
        assert_eq!(screen.texts(), [B, A]);
    }
}

#[test]
fn a_failure_is_told_and_changes_nothing() {
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    fake.answer(Err(Failure::Failed("this name is taken".into())), &mut screen);
    nothing_was_changed(&fake, &mut screen, "this name is taken");
    // The file cannot be read any more.
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    fake.write("c.py", None);
    fake.answer(renamed(all_files("size")), &mut screen);
    fake.work(&mut screen);
    assert_eq!(screen.texts(), [B, A]);
    // The backend dies while the files are read.
    let (fake, mut screen) = open();
    ask(&fake, &mut screen, "size");
    fake.answer(renamed(all_files("size")), &mut screen);
    fake.end(&mut screen);
    fake.work(&mut screen);
    nothing_was_changed(&fake, &mut screen, "the backend ended");
    assert!(!screen.sees("work:Renaming area…"));
}

#[test]
fn the_user_hears_the_warning_before_anything_changes() {
    for (keys, is_done) in [("enter", false), ("escape", false), ("tab enter", true)] {
        let (fake, mut screen) = open();
        ask(&fake, &mut screen, "size");
        let warning = Some("Some files may have been missed.".into());
        fake.answer(Ok(Response::Rename { files: all_files("size"), warning }), &mut screen);
        fake.work(&mut screen);
        assert!(screen.sees("question:Rename area to size anyway?"));
        assert!(screen.sees("detail:Some files may have been missed."));
        assert_eq!(screen.texts(), [B, A]);
        if keys == "escape" {
            screen.press(keys);
        } else {
            screen.press(keys.strip_suffix("enter").unwrap_or_default().trim_end()).press_button();
        }
        fake.work(&mut screen);
        assert_eq!(screen.texts().len(), if is_done { 3 } else { 2 });
        assert_eq!(screen.text(), if is_done { A.replace("area", "size") } else { A.into() });
        assert!(!screen.sees("work:Renaming area…") && !screen.sees("popup"));
    }
}

#[test]
fn the_box_starts_with_the_old_name_and_needs_a_new_one() {
    let (fake, mut screen) = open();
    // Beside the name, and in the middle of it.
    for keys in ["ctrl-right shift-f6", "right right shift-f6"] {
        screen.press(keys);
        let field = screen.cx.debug_bounds("new name").unwrap();
        let text = screen.cx.debug_bounds("tab:a.py").unwrap();
        assert!(field.top() > text.bottom() && field.left() > text.left());
        // Enter without a change asks nothing, and the keyboard is in the text again.
        screen.press("enter").type_text("!").press("ctrl-z").shows(A);
    }
    screen
        .press("shift-f6 delete enter shift-f6")
        .type_text("x")
        .press("escape")
        .type_text("!")
        .press("ctrl-z")
        .shows(A);
    assert!(fake.questions().is_empty() && !screen.sees("popup"));

    // What is typed replaces the name, and can be edited. The document gets nothing of it.
    screen.press("shift-f6").type_text("sizes").press("backspace left right ctrl-z ctrl-shift-z tab").shows(A);
    assert_eq!(fake.questions()[0].1, LanguageAsk::Rename { name: "size".into() });
    // One after the other.
    screen.press("shift-f6");
    assert!(screen.sees("note:The last rename is still going on.") && !screen.sees("new name"));
}

#[test]
fn a_box_closes_with_its_place() {
    let (fake, mut screen) = open();
    screen.press("ctrl-right ctrl-right shift-f6").type_text("size");
    screen.click("tree:c.py");
    assert!(!screen.sees("new name"));
    screen.press("escape shift-f6");
    assert!(screen.sees("new name"));
    // Another program writes the file, so the name may be elsewhere.
    fake.write("a.py", Some(&format!("# new\n{A}")));
    fake.work(&mut screen);
    assert!(!screen.sees("new name"));
    screen.type_text("!");
    assert!(screen.text().contains("area!()"));
    assert!(fake.questions().is_empty());
}

#[test]
fn there_is_no_box_where_nothing_can_be_renamed() {
    let (_, mut screen) = open();
    screen.press("ctrl-end shift-f6");
    assert!(screen.sees("note:There is no name here.") && !screen.sees("new name"));
    screen.press("alt-insert").type_text("name").press("shift-f6");
    assert!(!screen.sees("popup"), "it has no file yet");

    let fake = Fake::with_files(&[("a.py", A)]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("rename"), FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("shift-f6");
    assert!(!screen.sees("popup"));
}

/// The unsaved text of a file that the user never opened comes back after a crash, like any other.
#[test]
fn renamed_text_survives_a_crash() {
    let state = empty_folder("rename");
    let fake = Fake::with_files(&[("a.py", A), ("b.py", B), ("c.py", C)]);
    let mut screen = fake.open(&state);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    ask(&fake, &mut screen, "size");
    let mut files = all_files("size");
    files[1].base = Base::Disk(stamp(B));
    fake.answer(renamed(files), &mut screen);
    fake.work(&mut screen);
    screen.kill();
    let screen = fake.open(&state);
    let mut texts = screen.texts();
    texts.sort();
    let mut expected = [A, B, C].map(|text| text.replace("area", "size"));
    expected.sort();
    assert_eq!(texts, expected);
}
