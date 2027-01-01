//! Saving: what is sent, what the tab says, and typing meanwhile.

use crate::fake::{Fake, LARGE, path, stamp};
use crate::screen::{Screen, empty_folder};
use protocol::{Event, Failure, Request, ToBackend};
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
    screen.press("ctrl-s");
    assert!(!screen.sees("button:Retry"), "the last word about it is out of date");
    fake.work(&mut screen);
    fake.state().save_failure = None;
    screen.click("button:Retry");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "1old");
    assert!(!screen.sees("button:Retry") && !screen.sees("●:a.txt"));
}

/// Nothing is on the screen that a user would have to close.
#[test]
fn a_failure_is_forgotten_once_the_file_holds_the_text() {
    let (fake, mut screen) = open_file();
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.type_text("1").press("ctrl-s");
    fake.work(&mut screen);
    fake.write("a.txt", Some("1old"));
    fake.work(&mut screen);
    assert!(!screen.sees("button:Retry") && !screen.sees("●:a.txt"));
}

#[test]
fn the_text_of_a_failed_save_comes_back_after_a_crash() {
    let state_dir = empty_folder("saving");
    let fake = Fake::with_files(&[("a.txt", "old")]);
    let mut screen = fake.open(&state_dir);
    screen.double_click("tree:a.txt");
    fake.work(&mut screen);
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.type_text("1").press("ctrl-s");
    screen.press("alt-insert").type_text("new").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("b.txt").into()));
    fake.work(&mut screen);
    screen.kill();
    let mut screen = fake.open(&state_dir);
    assert!(screen.sees("●:a.txt") && screen.sees("●:b.txt"));
    let mut texts = screen.texts();
    texts.sort();
    assert_eq!(texts, ["1old", "new"]);
}

#[test]
fn a_save_that_takes_long_is_mentioned_until_it_is_over() {
    const LINE: &str = "notice:Saving a.txt takes long";
    const OTHER: &str = "notice:Saving b.txt takes long";
    let (fake, mut screen) = save_twice(&empty_folder("saving"));
    screen.wait(999);
    assert!(!screen.sees(LINE));
    assert!(screen.wait(1).sees(LINE));
    // The second one begins now, and its second too.
    answer_one_save(&fake, &mut screen);
    assert!(!screen.sees(LINE) && !screen.wait(999).sees(LINE));
    assert!(screen.wait(1).sees(LINE));
    screen.press("alt-insert").type_text("new").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("b.txt").into()));
    assert!(screen.wait(999).sees(LINE) && !screen.sees(OTHER));
    assert!(screen.wait(1).sees(LINE) && screen.sees(OTHER));
    fake.work(&mut screen);
    assert!(!screen.sees(LINE) && !screen.sees(OTHER) && !screen.sees("●:a.txt") && !screen.sees("●:b.txt"));

    // Without a backend nothing is being saved, and another line says so.
    screen.type_text("1").press("ctrl-s").wait(1000);
    fake.state().cannot_start = true;
    fake.end(&mut screen);
    assert!(screen.sees("button:Restart") && !screen.sees(OTHER));
}

/// The backend reads and saves on two threads. What was read before a save may arrive after the answer to the save.
#[test]
fn a_text_that_was_read_before_a_save_does_not_come_back_after_it() {
    let (fake, mut screen) = open_file();
    fake.say(Event::FileChanged { path: path("a.txt"), stamp: None }, &mut screen);
    screen.type_text("1").press("ctrl-s");
    fake.take_messages();
    while fake.do_file_work() {}
    assert!(fake.let_save_overtake());
    let mut answers = 0;
    while fake.tell(true) {
        screen.cx.run_until_parked();
        assert!(!screen.shows("1old").sees("●:a.txt"));
        answers += 1;
    }
    assert!(answers >= 2);
    fake.work(&mut screen);
    assert!(!screen.shows("1old").sees("●:a.txt"));
}

/// The file is read when it holds the text already, but the user hears of the save only later and has typed on.
#[test]
fn a_text_that_was_read_after_a_save_is_no_change_by_another_program() {
    let (fake, mut screen) = open_file();
    fake.say(Event::FileChanged { path: path("a.txt"), stamp: None }, &mut screen);
    screen.type_text("1").press("ctrl-s").type_text("2");
    fake.take_messages();
    while fake.let_save_overtake() | fake.do_file_work() {}
    let mut answers = 0;
    while fake.tell(true) {
        screen.cx.run_until_parked();
        assert!(!screen.shows("12old").sees("changed on disk:a.txt"));
        answers += 1;
    }
    assert!(answers >= 2);
}

/// Lets a save of `1old` in `a.txt` fail, so that "Save as" is offered.
fn fail_to_save() -> (Fake, Screen) {
    let (fake, mut screen) = open_file();
    fake.state().save_failure = Some(Failure::Failed("the disk is full".into()));
    screen.type_text("1").press("ctrl-s");
    fake.work(&mut screen);
    fake.state().save_failure = None;
    (fake, screen)
}

#[test]
fn a_text_that_cannot_be_saved_can_go_to_another_place() {
    let (fake, mut screen) = fail_to_save();
    screen.click("button:Save as");
    screen.cx.simulate_new_path_selection(|_| Some(path("b.rs").into()));
    fake.work(&mut screen);
    assert_eq!((fake.read("a.txt").unwrap(), fake.read("b.rs").unwrap()), ("old".into(), "1old".into()));
    assert!(screen.sees("tab:b.rs") && !screen.sees("tab:a.txt"));
    assert!(!screen.sees("●:b.rs") && !screen.sees("button:Retry"));
    assert!(fake.state().received.contains(&ToBackend::Close { path: path("a.txt") }));

    // From now on it has nothing to do with the old file.
    fake.write("a.txt", Some("theirs"));
    fake.work(&mut screen);
    screen.shows("1old").double_click("tree:a.txt");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["1old", "theirs"]);
}

/// Until the user has chosen, and also if they choose nothing, the text belongs to its file.
#[test]
fn nothing_changes_before_another_place_is_chosen() {
    let (fake, mut screen) = fail_to_save();
    screen.click("button:Save as").press("ctrl-s");
    assert!(!screen.sees("button:Retry") && !screen.sees("button:Save as"), "they would do nothing");
    fake.work(&mut screen);
    assert_eq!(fake.saves().len(), 1, "it is not saved while the user chooses");
    screen.cx.simulate_new_path_selection(|_| None);
    screen.cx.run_until_parked();
    assert!(!screen.cx.did_prompt_for_new_path(), "there is a second dialog");
    assert!(screen.sees("●:a.txt") && screen.sees("notice:a.txt was not saved: the disk is full"));

    // The place that it has is as good as Retry.
    screen.click("button:Save as");
    screen.cx.simulate_new_path_selection(|_| Some(path("a.txt").into()));
    fake.work(&mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "1old");
    assert!(!screen.sees("●:a.txt") && !screen.sees("button:Choose"));
}

/// The dialog is a window of the system, so the user can still answer here.
#[test]
fn a_text_that_is_to_replace_the_file_is_not_saved_while_another_place_is_chosen() {
    let (fake, mut screen) = fail_to_save();
    screen.click("button:Save as");
    fake.write("a.txt", Some("theirs"));
    fake.work(&mut screen);
    screen.click("button:Choose").click("button:Save mine");
    let reason = "a.txt was not saved: the disk is full";
    let line = format!("notice:{reason}. Choose a place for it in the dialog that is open, or close the dialog.");
    assert!(screen.sees(&line) && !screen.sees("button:Choose"));
    screen.cx.simulate_new_path_selection(|_| None);
    screen.cx.run_until_parked();
    assert!(!screen.sees(&line) && screen.sees(&format!("notice:{reason}")));
    screen.click("button:Retry");
    fake.work(&mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "1old");
}

/// The question stays while the text goes to another place. Its answer is not about the file there, even if that holds the same text.
#[test]
fn an_answer_about_one_file_does_not_count_for_another_one() {
    for answer in ["Compare", "Use theirs", "Save mine", "Cancel"] {
        let (fake, mut screen) = fail_to_save();
        screen.click("button:Save as");
        for name in ["a.txt", "b.txt"] {
            fake.write(name, Some("theirs"));
        }
        fake.work(&mut screen);
        screen.click("button:Choose");
        screen.cx.simulate_new_path_selection(|_| Some(path("b.txt").into()));
        fake.work(&mut screen);
        screen.click(&format!("button:{answer}"));
        fake.work(&mut screen);
        assert_eq!(fake.read("b.txt").unwrap(), "theirs", "{answer}");
        assert!(screen.shows("1old").sees("name taken:b.txt"), "{answer}");
        assert!(!screen.sees("differences"), "{answer}");
    }
}

/// The file has grown while the dialog was open, and only its start is shown. That is no text to save anywhere.
#[test]
fn the_start_of_a_large_file_does_not_go_to_another_place() {
    let (fake, mut screen) = fail_to_save();
    screen.click("button:Save as").press("ctrl-z");
    // The second one is what the user has now, so nothing is unsaved any more.
    for text in ["theirs", "old", &format!("{LARGE}the rest")] {
        fake.write("a.txt", Some(text));
        fake.work(&mut screen);
    }
    screen.shows(LARGE).cx.simulate_new_path_selection(|_| Some(path("b.txt").into()));
    fake.work(&mut screen);
    assert_eq!(fake.read("b.txt"), None);
    assert!(screen.sees("tab:a.txt") && !screen.sees("tab:b.txt"));
}

/// The answer to the save would count for the other place, where no file is.
#[test]
fn no_other_place_can_be_chosen_while_the_text_is_being_saved() {
    let (fake, mut screen) = fail_to_save();
    screen.press_and_click("ctrl-s", "button:Save as");
    assert!(!screen.cx.did_prompt_for_new_path());
    fake.work(&mut screen);
    assert_eq!(fake.read("a.txt").unwrap(), "1old");
    assert!(screen.sees("tab:a.txt") && !screen.sees("●:a.txt"));
}

/// The choice between two texts is about the file that the document belongs to, and there may be no other place.
#[test]
fn a_document_with_a_file_keeps_it_if_the_user_does_not_choose_a_text() {
    let (fake, mut screen) = open_file();
    screen.type_text("1");
    fake.write("a.txt", Some("theirs"));
    fake.work(&mut screen);
    screen.press("ctrl-s").click("button:Cancel");
    assert!(screen.sees("changed on disk:a.txt") && screen.sees("button:Choose"));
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

    // A name without an ending says nothing, but the first line does.
    screen.press("alt-insert").type_text("#!/bin/sh").press("enter").type_text("ls # a").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("run").into()));
    fake.work(&mut screen);
    let colours = screen.cx.read(|cx| screen.workspace.read(cx).editor().unwrap().read(cx).syntax(10..16));
    assert_ne!(colours[0], colours[5], "the first line says that this is a shell script");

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
fn a_new_document_can_try_the_same_place_again_or_another_one() {
    let (fake, mut screen) = open_file();
    fake.state().save_failure = Some(Failure::Failed("permission denied".into()));
    screen.press("alt-insert").type_text("new").press("ctrl-s");
    screen.cx.simulate_new_path_selection(|_| Some(path("locked.rs").into()));
    fake.work(&mut screen);
    assert!(screen.sees("notice:locked.rs was not saved: permission denied") && screen.sees("●:locked.rs"));
    screen.press("ctrl-s");
    fake.work(&mut screen);
    assert_eq!(fake.saves().len(), 2);
    fake.state().save_failure = None;
    screen.click("button:Save as");
    screen.cx.simulate_new_path_selection(|_| Some(path("open.rs").into()));
    fake.work(&mut screen);
    assert_eq!((fake.read("open.rs").unwrap(), fake.read("locked.rs")), ("new".into(), None));
    assert!(fake.state().received.contains(&ToBackend::Close { path: path("locked.rs") }));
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
