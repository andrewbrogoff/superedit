//! Moving files from the tree to the trash: the question, the tabs, the saves around it, and a backend that ends in between.
//! The backend is a fake, so nothing reaches the trash of whoever runs this.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, MouseButton};
use protocol::{Failure, Request, ToBackend};

/// As [`Screen::press`] wants it: this is Cmd+Backspace on a Mac.
pub const TRASH: &str = if cfg!(target_os = "macos") { "ctrl-backspace" } else { "delete" };

/// A window where these rows were double-clicked, which opens files and folders.
fn window(files: &[(&str, &str)], rows: &[&str]) -> (Fake, Screen) {
    let fake = Fake::with_files(files);
    let mut screen = fake.open(&empty_folder("trash"));
    for row in rows {
        screen.double_click(&format!("tree:{row}"));
        fake.work(&mut screen);
    }
    (fake, screen)
}

/// Lets the backend do one thing with files, and says so.
fn step(fake: &Fake, screen: &mut Screen) {
    fake.take_messages();
    assert!(fake.do_file_work() && fake.tell(true));
    screen.cx.run_until_parked();
}

/// Asks for the chosen row to go to the trash. The question comes once the backend has said what is there.
fn ask(fake: &Fake, screen: &mut Screen) {
    screen.press(TRASH);
    assert!(!screen.sees("button:Move to trash"));
    step(fake, screen);
    assert!(screen.sees("button:Move to trash"));
}

/// What the backend was asked to move to the trash.
fn sent(fake: &Fake) -> Vec<String> {
    fake.take_messages();
    let path = |message: &ToBackend| match message {
        ToBackend::Request { body: Request::Trash { path, .. }, .. } => Some(path.clone()),
        _ => None,
    };
    fake.state().received.iter().filter_map(path).collect()
}

#[test]
fn a_folder_takes_its_tabs_along_but_not_unsaved_text() {
    let files = [("src/a", "a"), ("src/parts/b", "b"), ("src/parts/c", "c"), ("srcs", "other")];
    let (fake, mut screen) = window(&files, &["src", "a", "parts", "b", "srcs", "c"]);
    screen.type_text("mine ").click("tree:src");
    ask(&fake, &mut screen);
    assert!(screen.sees("question:Move src to the trash?") && screen.sees(&format!("detail:{}", path("src"))));
    assert!(sent(&fake).is_empty());
    screen.press_button();
    fake.work(&mut screen);
    assert_eq!(sent(&fake), [path("src")]);
    assert_eq!(fake.state().disk.keys().cloned().collect::<Vec<_>>(), [path("srcs")]);
    assert_eq!(screen.tab_names(), ["srcs ", "c not on disk"]);
    assert!(screen.sees("keyboard:srcs"));
    screen.shows("mine c");

    // A new folder of this name starts closed, and nothing leads to the files that are gone.
    fake.write("src/new", Some(""));
    fake.write("here", Some(""));
    fake.work(&mut screen);
    assert!(screen.sees("tree:src") && !screen.sees("tree:new"));
    screen.press("ctrl-e");
    assert!(!screen.sees("choice:a:src") && !screen.sees("chosen:a:src"));
}

#[test]
fn only_a_yes_moves_the_chosen_row() {
    let (fake, mut screen) = window(&[("a", "a"), ("b", "b")], &["b"]);
    screen.click("tree:a");
    ask(&fake, &mut screen);
    screen.press("escape");
    ask(&fake, &mut screen);
    screen.click("button:Cancel");
    fake.work(&mut screen);
    assert!(sent(&fake).is_empty() && screen.sees("keyboard:a"));

    let place = screen.place("tree:b").unwrap();
    screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
    screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
    screen.click("command:Move to trash");
    step(&fake, &mut screen);
    screen.click("button:Move to trash");
    fake.work(&mut screen);
    assert_eq!(sent(&fake), [path("b")]);
    assert!(screen.texts().is_empty() && !screen.sees("tree:b"));

    ask(&fake, &mut screen);
    screen.press_button();
    // The tree does not wait for the news about the folder, which some disks never give.
    while fake.take_messages() || fake.do_file_work() || fake.tell(true) {
        screen.cx.run_until_parked();
    }
    assert!(screen.sees("empty folder"));
    screen.press(TRASH);
    fake.work(&mut screen);
    assert!(!screen.sees("button:Move to trash"), "the open folder itself cannot go");
}

#[test]
fn the_row_beside_it_is_chosen_at_once() {
    let files = [("src/parts/a", ""), ("src/b", ""), ("src/c", ""), ("x", ""), ("y", "")];
    let (fake, mut screen) = window(&files, &["src", "parts"]);
    for (gone, next) in [("b", "c"), ("c", "parts"), ("y", "x"), ("x", "src"), ("a", "parts")] {
        screen.click(&format!("tree:{gone}"));
        ask(&fake, &mut screen);
        screen.press_button();
        assert!(screen.sees(&format!("keyboard:{next}")), "{gone}");
        fake.work(&mut screen);
        assert!(!screen.sees(&format!("tree:{gone}")));
    }
}

#[test]
fn the_way_back_leads_past_what_is_gone() {
    let (fake, mut screen) = window(&[("a", "a"), ("b", "b"), ("c", "c")], &["a"]);
    for name in ["b", "c"] {
        screen.press("ctrl-e").type_text(name).press("enter");
        fake.work(&mut screen);
    }
    screen.click("tree:b");
    ask(&fake, &mut screen);
    screen.press_button();
    fake.work(&mut screen);
    screen.press("ctrl-alt-left");
    fake.work(&mut screen);
    screen.shows("a");
}

#[test]
fn starting_a_program_waits_for_the_trash_to_answer_even_if_it_refuses() {
    for refuses in [false, true] {
        let (fake, mut screen) = window(&[("main.py", "pass"), ("other", "")], &["main.py"]);
        fake.state().trash_failure = refuses.then(|| Failure::Failed("no trash".into()));
        screen.click("tree:other");
        ask(&fake, &mut screen);
        screen.press_button().press("shift-f9");
        assert!(fake.debugging().is_empty());
        fake.work(&mut screen);
        assert!(
            matches!(fake.debugging().as_slice(), [protocol::DebugRequest::Launch(launch)] if launch.program == path("main.py"))
        );
        assert_eq!(fake.read("other").is_some(), refuses);
    }
}

#[test]
fn a_refusal_gives_the_reason_and_leaves_everything_as_it_was() {
    for goes_on in [false, true] {
        let (fake, mut screen) = window(&[("a", "a"), ("b", "b"), ("c", "c")], &["a"]);
        fake.state().trash_failure = Some(Failure::Failed("this disk has none".into()));
        screen.click("tree:a");
        ask(&fake, &mut screen);
        screen.press_button();
        if goes_on {
            screen.press("down");
        }
        fake.work(&mut screen);
        assert!(screen.sees("notice:a was not moved to the trash: this disk has none"));
        assert!(screen.sees(if goes_on { "keyboard:c" } else { "keyboard:a" }));
        assert_eq!((screen.tab_names(), fake.read("a").as_deref()), (vec!["a ".into()], Some("a")));
    }
}

#[test]
fn it_waits_for_earlier_saves_and_later_ones_wait_for_it() {
    for works in [true, false] {
        let (fake, mut screen) = window(&[("a", "a")], &["a"]);
        fake.state().trash_failure = (!works).then(|| Failure::Failed("no".into()));
        screen.press("1 ctrl-s 2 alt-1").press(TRASH);
        step(&fake, &mut screen);
        assert_eq!((fake.read("a").as_deref(), screen.sees("button:Move to trash")), (Some("1a"), false));
        step(&fake, &mut screen);
        screen.press_button();
        assert_eq!(sent(&fake), [path("a")]);

        screen.press("escape ctrl-s");
        assert_eq!(fake.saves().len(), 1, "a copy that is under way would miss the second");
        fake.work(&mut screen);
        assert_eq!(fake.read("a").as_deref(), (!works).then_some("12a"));
        assert_eq!(screen.sees("not on disk:a"), works);
        screen.shows("12a");
    }
}

#[test]
fn what_takes_long_is_in_the_status_bar_and_nothing_else_moves_meanwhile() {
    let (fake, mut screen) = window(&[("a", ""), ("b", "")], &[]);
    screen.click("tree:a");
    ask(&fake, &mut screen);
    screen.press_button().wait(900);
    assert!(!screen.sees("work:Moving a to the trash…"));
    screen.wait(100);
    assert!(screen.sees("work:Moving a to the trash…"));
    for keys in [TRASH, "shift-f6 c enter"] {
        screen.click("tree:b").press(keys);
        assert!(screen.sees("notice:Wait until a is in the trash."), "{keys}");
        screen.press("escape");
    }
    fake.work(&mut screen);
    assert!(!screen.sees("work:Moving a to the trash…") && !screen.sees("tree:a") && screen.sees("tree:b"));
    assert_eq!(sent(&fake), [path("a")]);

    screen.click("tree:b").press("shift-f6 c enter").wait(1000);
    assert!(!screen.sees("work:Moving b to the trash…"), "this is a rename");
    // Without the original identity, it can report the interruption before the new backend answers.
    fake.end(&mut screen);
    assert!(screen.sees(&format!("notice:The rename of {} did not finish. Look at {}.", path("b"), path("c"))));
}

#[test]
fn only_what_the_question_was_about_goes() {
    let (fake, mut screen) = window(&[("a", "a"), ("b", "b")], &[]);
    screen.click("tree:a");
    ask(&fake, &mut screen);
    fake.write("a", None);
    fake.write("a/theirs", Some("not mine"));
    screen.press_button();
    fake.work(&mut screen);
    assert!(screen.sees("notice:a was not moved to the trash: it was replaced"));
    assert_eq!(fake.read("a/theirs").as_deref(), Some("not mine"));
}

/// The real backend reads files and moves them to the trash side by side, so the text of a slow disk can come last.
fn trash_src_before_the_read_is_answered(fake: &Fake, screen: &mut Screen) {
    assert!(fake.take_messages() && fake.do_file_work());
    screen.click("tree:src").press(TRASH);
    let overtake = |screen: &mut Screen| {
        assert!(fake.take_messages() && fake.do_file_work());
        fake.turn_answers_around();
        assert!(fake.tell(true));
        screen.cx.run_until_parked();
    };
    overtake(screen);
    screen.click("button:Move to trash");
    overtake(screen);
    fake.work(screen);
    assert_eq!((sent(fake), screen.tab_names()), (vec![path("src")], vec!["b ".into()]));
}

#[test]
fn a_file_that_was_still_being_opened_gets_no_tab() {
    let (fake, mut screen) = window(&[("src/a", "a"), ("b", "b")], &["src", "b"]);
    screen.double_click("tree:a");
    trash_src_before_the_read_is_answered(&fake, &mut screen);
    assert!(screen.sees(&format!("notice:{} cannot be opened: it is not there any more", path("src/a"))));
}

#[test]
fn a_late_read_for_rust_tests_cannot_reopen_a_trashed_file() {
    let (fake, mut screen) = window(&[("src/a.rs", "#[test] fn one() {}"), ("b", "b")], &["src", "b"]);
    let place = screen.place("tree:a.rs").unwrap();
    screen.cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
    screen.cx.simulate_mouse_up(place, MouseButton::Right, Modifiers::none());
    screen.click("command:Run its tests");
    trash_src_before_the_read_is_answered(&fake, &mut screen);
    assert!(screen.sees("notice:The tests were not started: the Rust test file was moved to the trash."));
    assert!(fake.questions().is_empty() && fake.debugging().is_empty());
}

#[test]
fn there_is_no_question_about_what_nobody_knows_or_for_who_has_gone_on() {
    let (fake, mut screen) = window(&[("a", "a"), ("b", "b")], &["b"]);
    let mut press = |before: &dyn Fn(&mut Screen), notice: &str| {
        screen.click("tree:a").press(TRASH);
        before(&mut screen);
        fake.work(&mut screen);
        assert!(!screen.sees("button:Move to trash") && screen.sees(notice), "{notice}");
        assert!(sent(&fake).is_empty());
    };
    // The next key could be an Enter that is meant for something else.
    let go_on = |screen: &mut Screen| {
        screen.press("down");
    };
    press(&go_on, "keyboard:b");
    press(&|screen| fake.end(screen), "notice:a cannot go to the trash: the backend ended");
    fake.state().identity_failure = Some(Failure::Failed("permission denied".into()));
    press(&|_| (), "notice:a cannot go to the trash: permission denied");
    fake.state().identity_failure = None;
    press(&|_| fake.write("a", None), "notice:a is not there any more");
}

#[test]
fn after_the_backend_ended_it_looks_and_never_asks_again() {
    let there = format!("notice:Moving {} to the trash did not finish. Look there and in the trash.", path("a"));
    let unknown = "notice:It is not known whether a is in the trash. Look there. permission denied";
    for (is_gone, is_known, notice) in [(true, true, None), (false, true, Some(&*there)), (true, false, Some(unknown))]
    {
        let (fake, mut screen) = window(&[("a", "a"), ("b", "b")], &["a"]);
        screen.click("tree:a");
        ask(&fake, &mut screen);
        screen.press_button();
        assert_eq!(sent(&fake), [path("a")]);
        if is_gone {
            fake.write("a", None);
        }
        fake.state().identity_failure = (!is_known).then(|| Failure::Failed("permission denied".into()));
        fake.end(&mut screen);
        fake.work(&mut screen);
        assert_eq!(sent(&fake), [path("a")]);
        assert_eq!(screen.texts().is_empty(), notice.is_none());
        for possible in [&*there, unknown] {
            assert_eq!(screen.sees(possible), notice == Some(possible), "{possible}");
        }
        assert!(screen.sees(if notice.is_none() { "keyboard:b" } else { "keyboard:a" }) || !is_known);
    }
}
