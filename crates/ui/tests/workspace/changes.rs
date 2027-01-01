//! What other programs do to open files.

use crate::fake::{FOLDER, Fake, NOT_TEXT, path, stamp};
use crate::screen::{Screen, empty_folder};
use protocol::{Event, Request, ToBackend};

fn open_file(text: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("src/a.txt", text)]);
    let mut screen = fake.open(&empty_folder("changes"));
    screen.double_click("tree:src");
    fake.work(&mut screen);
    screen.double_click("tree:a.txt");
    fake.work(&mut screen);
    (fake, screen)
}

#[test]
fn a_document_without_edits_follows_its_file_and_undo_goes_back() {
    let (fake, mut screen) = open_file("one\ntwo\nthree\n");
    screen.press("down end");
    fake.write("src/a.txt", Some("zero\none\ntwo\nthree\n"));
    fake.work(&mut screen);
    screen.shows("zero\none\ntwo\nthree\n");
    assert!(!screen.sees("●:a.txt"));
    screen.type_text("!").shows("zero\none\ntwo!\nthree\n").press("ctrl-z ctrl-z").shows("one\ntwo\nthree\n");
    assert!(screen.sees("●:a.txt"), "this text is not on disk any more");
}

#[test]
fn a_caret_stays_with_its_text_or_at_the_end_of_what_replaced_it() {
    let (fake, mut screen) = open_file("a\nlong line\nb");
    screen.press("ctrl-end");
    fake.write("src/a.txt", Some("a\nx\nb"));
    fake.work(&mut screen);
    screen.type_text("|").shows("a\nx\nb|");

    let (fake, mut screen) = open_file("a\nb\nc\nd");
    screen.press("down down");
    fake.write("src/a.txt", Some("a\nx"));
    fake.work(&mut screen);
    screen.type_text("|").shows("a\nx|");
}

#[test]
fn the_backend_and_the_colours_follow_too() {
    let fake = Fake::with_files(&[("a.rs", "let a = 1;")]);
    let mut screen = fake.open(&empty_folder("changes"));
    screen.double_click("tree:a.rs");
    fake.work(&mut screen);
    let text = "// All of this is a comment now.";
    fake.write("a.rs", Some(text));
    fake.work(&mut screen);
    fake.state().received.clear();
    screen.wait(50);
    fake.take_messages();
    let is_new = |message: &ToBackend| matches!(message, ToBackend::Sync(snapshot) if snapshot.text == text);
    assert!(fake.state().received.iter().any(is_new));
    let colours = screen.cx.read(|cx| screen.workspace.read(cx).editor().unwrap().read(cx).syntax(0..text.len()));
    assert!(colours.iter().all(|colour| *colour == colours[0]));
}

/// As after a formatter, which may change something above the caret and something below.
#[test]
fn a_caret_in_the_middle_of_a_change_keeps_its_line_and_column() {
    let (fake, mut screen) = open_file("a\nb\nmiddle\nc\nd");
    screen.press("down down right right");
    fake.write("src/a.txt", Some("A\nb\nmiddle\nc\nD"));
    fake.work(&mut screen);
    screen.type_text("|").shows("A\nb\nmi|ddle\nc\nD");
}

/// A file is read a second time right after it was opened, in case it changed in between.
#[test]
fn typing_at_once_in_a_new_tab_is_no_conflict() {
    let fake = Fake::with_files(&[("a.txt", "old")]);
    let mut screen = fake.open(&empty_folder("changes"));
    screen.double_click("tree:a.txt");
    fake.take_messages();
    fake.do_file_work();
    fake.tell(true);
    screen.cx.run_until_parked();
    screen.type_text("1");
    fake.work(&mut screen);
    assert!(!screen.shows("1old").sees("changed on disk:a.txt"));
    fake.write("a.txt", Some("theirs"));
    fake.work(&mut screen);
    assert!(screen.sees("changed on disk:a.txt"));
}

#[test]
fn unsaved_text_is_kept_and_the_user_chooses() {
    let (fake, mut screen) = open_file("old");
    screen.type_text("1");
    fake.write("src/a.txt", Some("theirs"));
    fake.work(&mut screen);
    let warning = "notice:Another program changed a.txt. Your text here is not saved.";
    assert!(screen.shows("1old").sees(warning) && screen.sees("changed on disk:a.txt"));

    screen.press("ctrl-s escape").click("button:Choose").click("button:Cancel");
    fake.work(&mut screen);
    assert!(screen.sees(warning) && fake.saves().is_empty(), "no choice, so nothing happens");

    screen.press("ctrl-s").click("button:Use theirs");
    fake.work(&mut screen);
    assert!(!screen.shows("theirs").sees(warning) && !screen.sees("●:a.txt"));
    screen.press("ctrl-z").shows("1old");

    fake.write("src/a.txt", Some("theirs again"));
    fake.work(&mut screen);
    screen.click("button:Choose").click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(fake.read("src/a.txt").unwrap(), "1old");
    assert!(!screen.sees("●:a.txt") && !screen.sees(warning));
}

/// The user agreed to replace what they knew, not what came after that.
#[test]
fn a_choice_does_not_count_for_a_later_change() {
    let (fake, mut screen) = open_file("old");
    screen.type_text("1");
    fake.write("src/a.txt", Some("theirs"));
    fake.work(&mut screen);
    screen.press("ctrl-s");
    fake.write("src/a.txt", Some("later"));
    fake.work(&mut screen);
    screen.click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(fake.read("src/a.txt").unwrap(), "later");
    assert!(screen.shows("1old").sees("changed on disk:a.txt"));
}

#[test]
fn what_is_typed_after_choosing_theirs_is_kept() {
    let (fake, mut screen) = open_file("old");
    screen.type_text("1");
    fake.write("src/a.txt", Some("theirs"));
    fake.work(&mut screen);
    screen.press("ctrl-s").click("button:Use theirs").type_text("2");
    fake.work(&mut screen);
    assert!(screen.shows("12old").sees("changed on disk:a.txt"));
}

/// The second question was still open when their text arrived.
#[test]
fn a_choice_does_not_count_after_the_conflict() {
    let (fake, mut screen) = open_file("old");
    screen.type_text("1");
    fake.write("src/a.txt", Some("theirs"));
    fake.work(&mut screen);
    screen.press("ctrl-s").click("button:Use theirs").press("ctrl-s");
    fake.work(&mut screen);
    screen.click("button:Save mine");
    fake.work(&mut screen);
    assert!(!screen.shows("theirs").sees("●:a.txt") && fake.saves().is_empty());
}

#[test]
fn a_conflict_ends_when_the_file_is_as_before() {
    let (fake, mut screen) = open_file("old");
    screen.type_text("1");
    for text in [None, Some("theirs")] {
        fake.write("src/a.txt", text);
        fake.work(&mut screen);
        assert!(screen.sees("button:Choose"));
        fake.write("src/a.txt", Some("old"));
        fake.work(&mut screen);
        assert!(!screen.sees("button:Choose"));
    }
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("src/a.txt").unwrap(), "1old");
}

#[test]
fn news_during_a_save_waits_for_its_answer() {
    let (fake, mut screen) = open_file("old");
    screen.type_text("1").press("ctrl-s");
    fake.take_messages();
    fake.do_file_work();
    fake.write("src/a.txt", Some("theirs"));
    fake.look_for_changes();
    while fake.tell(false) {
        screen.cx.run_until_parked();
    }
    // Our own save was on disk, but is not answered yet.
    assert!(!screen.sees("button:Choose"));
    fake.state().received.clear();
    fake.take_messages();
    let reads = |message: &ToBackend| matches!(message, ToBackend::Request { body: Request::ReadFile { .. }, .. });
    assert!(!fake.state().received.iter().any(reads), "the file is read only after the answer");
    fake.work(&mut screen);
    assert!(!screen.shows("theirs").sees("button:Choose") && !screen.sees("●:a.txt"));
}

#[test]
fn a_deleted_file_leaves_its_text_and_can_be_saved_again() {
    let (fake, mut screen) = open_file("old");
    fake.write("src/a.txt", None);
    fake.work(&mut screen);
    assert!(screen.shows("old").sees("not on disk:a.txt"));
    screen.press("ctrl-s").click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(fake.read("src/a.txt").unwrap(), "old");
    assert!(!screen.sees("not on disk:a.txt"));

    fake.write("src/a.txt", None);
    fake.work(&mut screen);
    screen.click("button:Choose").click("button:Close the tab");
    assert!(screen.texts().is_empty());
}

#[test]
fn a_file_that_stopped_being_text_is_not_overwritten() {
    let (fake, mut screen) = open_file("old");
    fake.write("src/a.txt", Some(NOT_TEXT));
    fake.work(&mut screen);
    assert!(screen.sees("notice:The file of a.txt cannot be read: only text can be opened"));
    screen.click("button:Choose");
    assert!(!screen.sees("button:Save mine"), "it would be refused");
    screen.click("button:Close the tab");
    assert!(screen.texts().is_empty());
    assert_eq!(fake.read("src/a.txt").unwrap(), NOT_TEXT);
}

/// If a folder is renamed or replaced, only the folder is named, on a Mac even with the stamp of a file in its place.
#[test]
fn news_about_a_folder_is_news_about_the_files_in_it() {
    for stamp in [None, Some(stamp("a file now"))] {
        let (fake, mut screen) = open_file("old");
        screen.type_text("1");
        fake.state().disk.clear();
        fake.say(Event::FileChanged { path: path("src"), stamp }, &mut screen);
        fake.work(&mut screen);
        assert!(screen.sees("not on disk:a.txt"));
    }
}

/// The news of a swapped folder comes in pieces: first the folder is gone, then its files are there. Nothing may flicker meanwhile.
#[test]
fn a_file_that_comes_back_the_same_changes_nothing() {
    let (fake, mut screen) = open_file("old");
    let version =
        |screen: &Screen| screen.cx.read(|cx| screen.workspace.read(cx).editor().unwrap().read(cx).buffer().version());
    for text in ["old", "1old"] {
        let before = version(&screen);
        for folder in ["src", "src/a.txt"] {
            fake.say(Event::FileChanged { path: path(folder), stamp: None }, &mut screen);
            assert!(!screen.sees("not on disk:a.txt"));
        }
        fake.say(Event::FileChanged { path: path("src/a.txt"), stamp: Some(stamp("old")) }, &mut screen);
        fake.work(&mut screen);
        assert!(!screen.shows(text).sees("button:Choose") && version(&screen) == before);
        screen.type_text("1");
    }
}

#[test]
fn news_that_says_nothing_new_is_not_followed() {
    let (fake, mut screen) = open_file("old");
    fake.state().received.clear();
    fake.say(Event::FileChanged { path: path("src/a.txt"), stamp: Some(stamp("old")) }, &mut screen);
    fake.say(Event::FileChanged { path: path("src/a"), stamp: None }, &mut screen); // Not a folder above it.
    fake.say(Event::FileChanged { path: path("other"), stamp: None }, &mut screen);
    fake.say(Event::DirChanged { path: path("other") }, &mut screen);
    fake.work(&mut screen);
    assert!(fake.state().received.is_empty());
}

/// Otherwise a file that grows all the time, such as a log, would fill the queue faster than the backend can work.
#[test]
fn a_file_is_read_only_once_at_a_time() {
    let (fake, mut screen) = open_file("old");
    fake.state().received.clear();
    for number in 0..10 {
        fake.write("src/a.txt", Some(&number.to_string()));
        fake.look_for_changes();
        while fake.tell(false) {
            screen.cx.run_until_parked();
        }
        fake.take_messages();
    }
    fake.work(&mut screen);
    screen.shows("9");
    let reads = |message: &&ToBackend| matches!(message, ToBackend::Request { body: Request::ReadFile { .. }, .. });
    assert_eq!(fake.state().received.iter().filter(reads).count(), 2);
}

#[test]
fn an_answer_for_a_closed_document_is_dropped() {
    let (fake, mut screen) = open_file("old");
    screen.type_text("1").press("ctrl-s ctrl-z").press("ctrl-f4").click("button:Discard");
    screen.double_click("tree:a.txt");
    fake.work(&mut screen);
    screen.shows("1old");
    assert!(!screen.sees("●:a.txt"));
    assert!(!screen.sees(&format!("tab:{FOLDER}")));
}

/// The save finds a third text there, so the file is read once more.
#[test]
fn saving_mine_takes_back_the_choice_of_theirs() {
    let (fake, mut screen) = open_file("old");
    screen.type_text("1");
    fake.write("src/a.txt", Some("theirs"));
    fake.work(&mut screen);
    screen.press("ctrl-s").click("button:Use theirs").press("ctrl-s").click("button:Save mine");
    fake.take_messages();
    fake.do_file_work();
    fake.write("src/a.txt", Some("later"));
    fake.work(&mut screen);
    assert!(screen.shows("1old").sees("changed on disk:a.txt"));
}

/// The last text of the file is the one that our save was based on, but the save came between.
#[test]
fn a_file_that_is_put_back_right_after_our_save_is_followed() {
    let (fake, mut screen) = open_file("old");
    screen.type_text("1").press("ctrl-s");
    fake.take_messages();
    fake.do_file_work();
    fake.write("src/a.txt", Some("old"));
    fake.look_for_changes();
    while fake.tell(false) {
        screen.cx.run_until_parked();
    }
    fake.work(&mut screen);
    assert!(!screen.shows("old").sees("●:a.txt"));
}

/// The text in between was already read, but has not arrived.
#[test]
fn a_file_that_is_put_back_while_it_is_read_is_followed() {
    let (fake, mut screen) = open_file("old");
    for text in ["between", "old"] {
        fake.write("src/a.txt", Some(text));
        fake.look_for_changes();
        while fake.tell(false) {
            screen.cx.run_until_parked();
        }
        fake.take_messages();
        while fake.do_file_work() {}
    }
    fake.work(&mut screen);
    screen.shows("old");
}

#[test]
fn a_change_while_the_file_is_opened_is_followed() {
    let fake = Fake::with_files(&[("a.txt", "old")]);
    let mut screen = fake.open(&empty_folder("changes"));
    screen.double_click("tree:a.txt");
    fake.take_messages();
    fake.do_file_work();
    fake.write("a.txt", Some("theirs"));
    fake.look_for_changes();
    while fake.tell(false) {
        screen.cx.run_until_parked();
    }
    fake.tell(true);
    screen.cx.run_until_parked();
    screen.shows("old");
    fake.work(&mut screen);
    screen.shows("theirs");
}

/// The file is being read when the user saves and undoes. What was read is the text on the screen, but soon not the one on disk.
#[test]
fn a_read_from_before_a_save_does_not_make_text_safe() {
    let fake = Fake::with_files(&[("a.txt", "old")]);
    let state_dir = empty_folder("changes");
    let mut screen = fake.open(&state_dir);
    screen.double_click("tree:a.txt");
    fake.work(&mut screen);
    fake.say(Event::FileChanged { path: path("a.txt"), stamp: None }, &mut screen);
    screen.type_text("1").press("ctrl-s ctrl-z").shows("old");
    fake.take_messages();
    fake.do_file_work();
    fake.tell(true);
    screen.cx.run_until_parked();
    fake.do_file_work(); // Now the save is on disk.
    assert_eq!(fake.read("a.txt").unwrap(), "1old");
    screen.kill();
    fake.open(&state_dir).shows("old");
}

#[test]
fn a_line_added_below_the_caret_leaves_it_on_its_line() {
    let (fake, mut screen) = open_file("one\ntest('old');\n");
    screen.press("end");
    fake.write("src/a.txt", Some("one\ntest('new');\ntest('old');\n"));
    fake.work(&mut screen);
    assert_eq!(screen.caret(), 3);
}
