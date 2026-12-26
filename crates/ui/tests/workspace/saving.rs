//! Saving: what is sent, what the tab says, and typing meanwhile.

use crate::fake::{Fake, path, stamp};
use crate::screen::{Screen, empty_folder};
use protocol::{Failure, Request, ToBackend};
use std::path::Path;

/// Opens a window with the open file `a.txt`, which holds `old`.
fn open_file() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.txt", "old")]);
    let mut screen = fake.open(&empty_folder("saving"));
    screen.double_click("tree:a.txt");
    fake.work(&mut screen);
    (fake, screen)
}

#[test]
fn a_save_writes_the_text_and_the_mark_goes_away() {
    let (fake, mut screen) = open_file();
    screen.press("ctrl-s");
    assert!(fake.saves().is_empty(), "nothing was changed");

    screen.type_text("1");
    assert!(screen.sees("●:a.txt"));
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "1old");
    assert!(!screen.sees("●:a.txt"));

    // Undo goes back to a text that is no longer on disk.
    screen.press("ctrl-z").shows("old");
    assert!(screen.sees("●:a.txt"));
    screen.press("ctrl-shift-z");
    assert!(!screen.sees("●:a.txt"));
}

#[test]
fn what_is_typed_during_a_save_stays_unsaved() {
    let (fake, mut screen) = open_file();
    screen.type_text("1").press("ctrl-s").type_text("2");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "1old");
    assert!(screen.sees("●:a.txt"));
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "12old");
    assert!(!screen.sees("●:a.txt"));
}

/// The text from before the save is no longer on disk, so going back to it is a change.
#[test]
fn undo_during_a_save_is_unsaved_text() {
    let (fake, mut screen) = open_file();
    screen.type_text("1").press("ctrl-s ctrl-z");
    assert!(screen.sees("●:a.txt"));
    fake.work(&mut screen);
    assert!(screen.sees("●:a.txt"));
    assert_eq!((screen.text().as_str(), fake.read("a.txt").unwrap().as_str()), ("old", "1old"));
}

#[test]
fn only_one_save_is_under_way_and_the_last_one_wins() {
    let (fake, mut screen) = open_file();
    screen.type_text("1").press("ctrl-s").type_text("2").press("ctrl-s").type_text("3").press("ctrl-s");
    assert_eq!(fake.saves().len(), 1);
    fake.work(&mut screen);
    let saves = fake.saves();
    let texts: Vec<_> = saves.iter().map(|(snapshot, expected)| (snapshot.text.as_str(), *expected)).collect();
    assert_eq!(texts, [("1old", Some(stamp("old"))), ("123old", Some(stamp("1old")))]);
    assert!(!screen.sees("●:a.txt"));
}

/// It does not matter whether the save before it was answered already.
#[test]
fn undo_stops_at_each_text_that_was_saved() {
    for is_slow in [true, false] {
        let (fake, mut screen) = open_file();
        for letter in ["1", "2"] {
            screen.type_text(letter).press("ctrl-s");
            if !is_slow {
                fake.work(&mut screen);
            }
        }
        screen.type_text("3");
        fake.work(&mut screen);
        assert_eq!(fake.read("a.txt").unwrap(), "12old");
        screen.press("ctrl-z").shows("12old").press("ctrl-z").shows("1old");
    }
}

/// Opens `a.txt`, which holds `old`. The first save, of `1old`, is not answered yet when `1old2` is to be saved too.
fn save_twice(state_dir: &Path) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.txt", "old")]);
    let mut screen = fake.open(state_dir);
    screen.double_click("tree:a.txt");
    fake.work(&mut screen);
    screen.type_text("1").press("ctrl-s end").type_text("2").press("ctrl-s");
    (fake, screen)
}

fn answer_one_save(fake: &Fake, screen: &mut Screen) {
    fake.take_messages();
    assert!(fake.do_file_work() && fake.tell(true));
    screen.cx.run_until_parked();
}

#[test]
fn a_save_that_waits_for_another_one_keeps_its_text() {
    let state_dir = empty_folder("saving");
    let (fake, mut screen) = save_twice(&state_dir);
    screen.press("ctrl-a backspace");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "1old2");
    assert!(screen.shows("").sees("●:a.txt"));
    screen.kill();
    assert!(fake.open(&state_dir).shows("").sees("●:a.txt"));
}

/// After the first save, the text on the screen is what the file holds, but not for long.
#[test]
fn between_two_saves_the_text_is_still_safe() {
    let state_dir = empty_folder("saving");
    let (fake, mut screen) = save_twice(&state_dir);
    screen.press("ctrl-z").shows("1old");
    answer_one_save(&fake, &mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "1old");
    fake.take_messages();
    fake.do_file_work();
    screen.kill();
    assert_eq!(fake.read("a.txt").unwrap(), "1old2");
    assert!(fake.open(&state_dir).shows("1old").sees("changed on disk:a.txt"));
}

/// A second save of the same text would find the file changed, and ask about a text that was saved long ago.
#[test]
fn saving_the_same_text_twice_is_one_save() {
    let (fake, mut screen) = open_file();
    screen.type_text("1").press("ctrl-s ctrl-s");
    answer_one_save(&fake, &mut screen);
    fake.write("a.txt", Some("theirs"));
    fake.work(&mut screen);
    assert!(!screen.shows("theirs").sees("changed on disk:a.txt"));
}

#[test]
fn a_new_backend_does_both_saves() {
    for answered in 0..=1 {
        let (fake, mut screen) = save_twice(&empty_folder("saving"));
        screen.press("ctrl-a backspace");
        for _ in 0..answered {
            answer_one_save(&fake, &mut screen);
        }
        fake.end(&mut screen);
        fake.work(&mut screen);
        assert_eq!(fake.read("a.txt").unwrap(), "1old2");
        assert!(screen.shows("").sees("●:a.txt"));
    }
}

/// The backend writes the file, but dies before it says so. The new one cannot save, but it can read.
fn write_without_an_answer(fake: &Fake, screen: &mut Screen) {
    fake.take_messages();
    assert!(fake.do_file_work());
    fake.state().save_failure = Some(Failure::Failed("permission denied".into()));
    fake.end(screen);
    fake.work(screen);
}

/// Before the save, the file held the text that Undo brings back. Now nobody knows that it holds another one.
#[test]
fn undo_is_no_way_back_to_what_the_file_held_before_a_save() {
    let state_dir = empty_folder("saving");
    let fake = Fake::with_files(&[("a.txt", "old")]);
    let mut screen = fake.open(&state_dir);
    screen.double_click("tree:a.txt");
    fake.work(&mut screen);
    screen.press("ctrl-a backspace ctrl-s ctrl-z ctrl-s");
    write_without_an_answer(&fake, &mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "");
    assert!(screen.shows("old").sees("changed on disk:a.txt"));
    screen.kill();
    assert!(fake.open(&state_dir).shows("old").sees("changed on disk:a.txt"));
}

#[test]
fn undo_is_no_way_back_to_the_first_of_two_saves_either() {
    let state_dir = empty_folder("saving");
    let (fake, mut screen) = save_twice(&state_dir);
    answer_one_save(&fake, &mut screen);
    screen.press("ctrl-z");
    write_without_an_answer(&fake, &mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "1old2");
    assert!(screen.shows("1old").sees("changed on disk:a.txt"));
    screen.kill();
    assert!(fake.open(&state_dir).shows("1old").sees("changed on disk:a.txt"));
}

#[test]
fn after_a_failed_save_the_old_text_is_unsaved_until_it_is_saved_or_read() {
    for save_again in [true, false] {
        let (fake, mut screen) = open_file();
        fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
        screen.type_text("1").press("ctrl-s ctrl-z");
        fake.work(&mut screen);
        assert!(screen.shows("old").sees("●:a.txt"));
        fake.state().save_failure = None;
        if save_again {
            screen.press("ctrl-s");
        } else {
            fake.end(&mut screen); // The new backend reads everything again.
        }
        fake.work(&mut screen);
        assert!(!screen.shows("old").sees("●:a.txt"));
    }
}

/// The user must decide first, and then about the text that is on the screen.
#[test]
fn nothing_is_saved_after_a_save_that_did_not_work() {
    let (fake, mut screen) = save_twice(&empty_folder("saving"));
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    fake.work(&mut screen);
    assert_eq!((fake.saves().len(), fake.read("a.txt").unwrap()), (1, "old".into()));
    assert!(screen.shows("1old2").sees("●:a.txt"));

    let (fake, mut screen) = save_twice(&empty_folder("saving"));
    fake.write("a.txt", Some("theirs"));
    fake.work(&mut screen);
    assert_eq!((fake.saves().len(), fake.read("a.txt").unwrap()), (1, "theirs".into()));
    assert!(screen.shows("1old2").sees("changed on disk:a.txt"));
}

#[test]
fn a_save_that_failed_says_why_and_can_be_repeated() {
    let (fake, mut screen) = open_file();
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.type_text("1").press("ctrl-s");
    fake.work(&mut screen);
    assert!(screen.sees("notice:a.txt was not saved: the disk is full") && screen.sees("●:a.txt"));
    fake.state().save_failure = Some(Failure::TooLarge);
    screen.press("ctrl-s");
    fake.work(&mut screen);
    let reason = "the file is larger than 8 MiB, which is the most superedit can change";
    assert!(screen.sees(&format!("notice:a.txt was not saved: {reason}")));
    fake.state().save_failure = None;
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "1old");
}

#[test]
fn a_new_document_gets_its_place_when_it_is_saved() {
    let (fake, mut screen) = open_file();
    screen.press("alt-insert").type_text("fn main() {}").press("ctrl-s");
    assert!(screen.cx.did_prompt_for_new_path());
    screen.cx.simulate_new_path_selection(|folder| {
        assert_eq!(folder, std::path::Path::new(crate::fake::FOLDER));
        Some(path("new.rs").into())
    });
    fake.work(&mut screen);
    assert_eq!(fake.read("new.rs").unwrap(), "fn main() {}");
    assert!(screen.sees("tab:new.rs") && screen.sees("tree:new.rs") && !screen.sees("●:new.rs"));
    let colours = screen.cx.read(|cx| screen.workspace.read(cx).editor().unwrap().read(cx).syntax(0..12));
    assert_ne!(colours[0], colours[11], "the name says that this is Rust");

    // It can also be empty.
    screen.press("alt-insert ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("empty").into()));
    fake.work(&mut screen);
    assert_eq!(fake.read("empty").unwrap(), "");
}

#[test]
fn no_place_means_no_save() {
    let (fake, mut screen) = open_file();
    screen.press("alt-insert").type_text("x").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| None);
    fake.work(&mut screen);
    assert!(screen.sees("●:Untitled") && fake.saves().is_empty());
}

#[test]
fn a_new_document_is_asked_for_one_place_at_a_time() {
    let (fake, mut screen) = open_file();
    screen.press("alt-insert").type_text("x").press("ctrl-s ctrl-s");
    // Another document has a dialog of its own.
    screen.press("alt-insert").type_text("y").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("first").into()));
    screen.cx.simulate_new_path_selection(|_| Some(path("second").into()));
    assert!(!screen.cx.did_prompt_for_new_path());
    fake.work(&mut screen);
    assert_eq!((fake.read("first").unwrap(), fake.read("second").unwrap()), ("x".into(), "y".into()));
}

/// The system's dialog has asked too, but the file may be another one by now.
#[test]
fn a_new_document_does_not_replace_a_file_without_asking() {
    let (fake, mut screen) = open_file();
    fake.write("b.txt", Some("theirs"));
    screen.press("alt-insert").type_text("new").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("b.txt").into()));
    fake.work(&mut screen);
    assert_eq!(fake.read("b.txt").unwrap(), "theirs");
    screen.press("ctrl-s").click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(fake.read("b.txt").unwrap(), "new");
}

/// Two tabs for one file would only overwrite each other.
#[test]
fn a_new_document_cannot_take_the_place_of_another_tab() {
    let (fake, mut screen) = open_file();
    screen.press("alt-insert").type_text("new").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("a.txt").into()));
    fake.work(&mut screen);
    assert!(screen.sees(&format!("notice:{} is already open in another tab", path("a.txt"))));
    assert!(screen.sees("●:Untitled") && fake.saves().is_empty());
}

#[test]
fn the_backend_gets_the_text_after_a_pause_and_before_a_save() {
    let (fake, mut screen) = open_file();
    let synced = |fake: &Fake| {
        fake.take_messages();
        let mut received = std::mem::take(&mut fake.state().received);
        received.retain(|message| !matches!(message, ToBackend::Request { body: Request::Git(_), .. }));
        let text = |message| match message {
            ToBackend::Sync(snapshot) => snapshot.text,
            other => format!("{other:?}").split(['{', '(']).next().unwrap().trim().to_owned(),
        };
        received.into_iter().map(text).collect::<Vec<_>>()
    };
    assert!(synced(&fake).contains(&"old".into()), "a document is sent when it is opened");
    screen.type_text("1").wait(49).type_text("2").wait(49);
    assert!(synced(&fake).is_empty());
    screen.press("right").wait(1);
    assert_eq!(synced(&fake), ["12old"]);
    screen.wait(1000).type_text("3").press("ctrl-s");
    assert_eq!(synced(&fake), ["12o3ld", "Request"]);
    screen.press("alt-insert").type_text("x").wait(1000);
    assert!(synced(&fake).is_empty(), "a document without a path has no name to send it by");
}

#[test]
fn a_place_that_does_not_work_is_asked_for_again() {
    let (fake, mut screen) = open_file();
    fake.state().save_failure = Some(Failure::Failed("permission denied".into()));
    screen.press("alt-insert").type_text("new").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("locked.rs").into()));
    fake.work(&mut screen);
    assert!(screen.sees("notice:locked.rs was not saved: permission denied") && screen.sees("●:Untitled"));
    assert!(fake.state().received.contains(&ToBackend::Close { path: path("locked.rs") }));
    fake.state().save_failure = None;
    screen.press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("open.rs").into()));
    fake.work(&mut screen);
    assert_eq!((fake.read("open.rs").unwrap(), fake.read("locked.rs")), ("new".into(), None));

    // From now on the document belongs to its file, whatever goes wrong.
    fake.state().save_failure = Some(Failure::Failed("permission denied".into()));
    screen.type_text("1").press("ctrl-s");
    fake.work(&mut screen);
    assert!(screen.sees("●:open.rs"));
}

#[test]
fn a_place_with_a_file_can_be_given_up() {
    let (fake, mut screen) = open_file();
    fake.write("b.txt", Some("theirs"));
    screen.press("alt-insert").type_text("new").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("b.txt").into()));
    fake.work(&mut screen);
    assert!(screen.sees("notice:There is already a file b.txt. Your text here is not saved."));
    assert!(screen.sees("name taken:b.txt"));
    screen.press("ctrl-s");
    assert!(screen.sees("question:There is already a file b.txt"));
    // While the user thinks, the file is read again. That is not about this document any more.
    fake.write("b.txt", Some("later"));
    fake.look_for_changes();
    while fake.tell(false) {
        screen.cx.run_until_parked();
    }
    screen.click("button:Cancel");
    fake.work(&mut screen);
    assert!(screen.shows("new").sees("●:Untitled") && !screen.sees("button:Choose"));
    screen.press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("c.txt").into()));
    fake.work(&mut screen);
    assert_eq!((fake.read("b.txt").unwrap(), fake.read("c.txt").unwrap()), ("later".into(), "new".into()));
}

/// "Use theirs" was about the first place. The user changed their mind before that file was read.
#[test]
fn a_place_that_is_given_up_takes_the_choice_of_its_text_along() {
    let (fake, mut screen) = open_file();
    for name in ["x", "y"] {
        fake.write(name, Some("theirs"));
    }
    screen.press("alt-insert").type_text("MY WORK").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("x").into()));
    fake.work(&mut screen);
    screen.press("ctrl-s").click("button:Use theirs").press("ctrl-s").click("button:Cancel").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("y").into()));
    fake.work(&mut screen);
    assert!(screen.shows("MY WORK").sees("name taken:y"));
}

/// Using theirs makes it an ordinary document of that file.
#[test]
fn a_new_document_can_take_the_text_that_is_there() {
    let (fake, mut screen) = open_file();
    fake.write("b.txt", Some("theirs"));
    screen.press("alt-insert").type_text("new").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("b.txt").into()));
    fake.work(&mut screen);
    screen.press("ctrl-s").click("button:Use theirs");
    fake.work(&mut screen);
    screen.shows("theirs").type_text("1");
    fake.write("b.txt", Some("later"));
    fake.work(&mut screen);
    assert!(screen.sees("notice:Another program changed b.txt. Your text here is not saved."));
}
