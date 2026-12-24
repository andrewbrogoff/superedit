//! Files that arrive only after the user has gone on. What is typed then must not go into them.
//!
//! In each test, a file is asked for, something else happens, and only then does the backend answer.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{EntityInputHandler, Pixels, Point, ScrollDelta, ScrollEvent, point, px};
use proptest::prelude::*;

const FILES: &[(&str, &str)] = &[("a", "a"), ("b", "b"), ("front", "front"), ("other", "other")];

/// Opens the first file, then the second, which is then in front and has the keyboard. The caret is after its first character.
fn open(fake: &Fake) -> Screen {
    let mut screen = fake.open(&empty_folder("late"));
    for name in ["tree:other", "tree:front"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    screen.press("right");
    screen
}

/// Whether the keyboard is in the tree. The tree shows it only for the row that was chosen last.
fn is_in_tree(screen: &mut Screen, chosen: &str) -> bool {
    screen.sees(&format!("keyboard:{chosen}"))
}

#[test]
fn a_file_takes_the_keyboard_if_the_user_waits_for_it() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    assert!(screen.sees("front:a") && !is_in_tree(&mut screen, "a"));
    screen.type_text("x").shows("xa");

    screen.press("alt-1").press("down enter");
    fake.work(&mut screen);
    assert!(screen.sees("front:b"));
    screen.type_text("x").shows("xb");
}

/// The wheel and the mouse do nothing that a file could disturb.
#[test]
fn looking_around_is_still_waiting() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a");
    let position = screen.place("tab:other").unwrap();
    screen.cx.simulate_mouse_move(position, None, gpui::Modifiers::none());
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-10.0)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    fake.work(&mut screen);
    screen.type_text("x").shows("xa");
}

/// A place in the text of the document in front, behind its last character.
fn in_the_text(screen: &mut Screen) -> Point<Pixels> {
    let tab = screen.place("front:front").unwrap();
    tab + point(px(300.0), px(40.0))
}

#[test]
fn a_late_file_stays_behind_what_the_user_does() {
    type Doing = fn(&mut Screen);
    let doings: &[(&str, Doing, &str)] = &[
        ("a click into the text, then typing", |screen| type_after_click(screen, "ab"), "frontabcd"),
        ("only a click into the text", |screen| type_after_click(screen, ""), "frontcd"),
        ("Escape", |screen| _ = screen.press("escape"), "fcdront"),
        ("another tab", |screen| _ = screen.click("tab:other"), "cdother"),
        ("another tab, with keys", |screen| _ = screen.press("ctrl-tab"), "cdother"),
        ("a file with a tab", |screen| _ = screen.double_click("tree:other"), "cdother"),
        ("a new file", |screen| _ = screen.press("alt-insert"), "cd"),
    ];
    for (name, doing, text) in doings {
        let fake = Fake::with_files(FILES);
        let mut screen = open(&fake);
        screen.double_click("tree:a");
        doing(&mut screen);
        fake.work(&mut screen);
        assert!(screen.sees("behind:a"), "{name}");
        assert_eq!(screen.type_text("cd").text(), *text, "{name}");
        // It is a tab like any other.
        screen.click("tab:a").type_text("x").shows("xa");
    }
}

fn type_after_click(screen: &mut Screen, text: &str) {
    let place = in_the_text(screen);
    screen.cx.simulate_click(place, gpui::Modifiers::none());
    screen.type_text(text);
}

/// The place in the document that is seen, not only the one of the caret.
#[test]
fn a_late_file_does_not_scroll_what_the_user_reads() {
    let long: String = (0..500).map(|line| format!("line {line}\n")).collect();
    let fake = Fake::with_files(&[("a", "a"), ("front", &long), ("other", "other")]);
    let mut screen = open(&fake);
    let place = in_the_text(&mut screen);
    let click = |screen: &mut Screen| {
        screen.cx.simulate_click(place, gpui::Modifiers::none());
        screen.cx.read(|cx| screen.workspace.read(cx).editor().unwrap().read(cx).buffer().selections()[0].head)
    };
    let at_the_top = click(&mut screen);
    screen.double_click("tree:a");
    click(&mut screen);
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-2000.0)));
    screen.cx.simulate_event(ScrollEvent { position: place, delta, ..Default::default() });
    fake.work(&mut screen);
    let after = click(&mut screen);
    assert!(screen.sees("behind:a") && after > at_the_top + 400, "{at_the_top} {after}");
}

/// The keyboard stays in the tree too. There, Enter opens a file, and in a document it would write a line break.
#[test]
fn a_late_file_leaves_the_keyboard_in_the_tree() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a").press("down");
    fake.work(&mut screen);
    assert!(screen.sees("behind:a") && is_in_tree(&mut screen, "b"));
    screen.press("enter");
    fake.work(&mut screen);
    screen.type_text("x").shows("xb");
    assert_eq!(screen.texts(), ["other", "front", "a", "xb"]);
}

/// Input methods, dictation and the like write into the document without any key.
#[test]
fn a_late_file_does_not_disturb_an_input_method() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a");
    let editor = screen.cx.read(|cx| screen.workspace.read(cx).editor().unwrap().clone());
    let compose = |screen: &mut Screen, text| {
        screen.cx.update(|window, cx| {
            editor.update(cx, |editor, cx| editor.replace_and_mark_text_in_range(None, text, None, window, cx));
        });
    };
    compose(&mut screen, "に");
    fake.work(&mut screen);
    assert!(screen.sees("behind:a"));
    compose(&mut screen, "日");
    screen.shows("f日ront");
}

/// The file on disk is not the user. When it changes, they still wait.
#[test]
fn news_from_the_disk_do_not_end_the_wait() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    fake.write("front", Some("new"));
    assert!(fake.look_for_changes());
    while fake.tell(false) {}
    screen.cx.run_until_parked();
    screen.double_click("tree:a");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["other", "new", "a"]);
    screen.type_text("x").shows("xa");
}

/// While the window closes, a question can appear without any key. The mouse can answer it, and that is not a click in the window.
#[test]
fn a_late_file_does_not_change_what_a_question_is_about() {
    for answers_first in [false, true] {
        let fake = Fake::with_files(FILES);
        let mut screen = open(&fake);
        screen.type_text("x").click("tab:other").type_text("x").click("tab:front");
        fake.write("front", Some("theirs"));
        fake.work(&mut screen);
        assert!(!screen.cx.simulate_close());
        screen.click("button:Save").double_click("tree:a");
        fake.take_messages();
        assert!(fake.do_file_work() && fake.tell(true));
        screen.cx.run_until_parked(); // The first text is saved, and the second is not what the file holds.
        assert!(screen.sees("button:Save mine") && !screen.sees("behind:a"), "the question comes before the file");
        if answers_first {
            screen.click("button:Cancel");
        }
        fake.work(&mut screen);
        assert!(screen.sees("behind:a") && screen.sees("front:front"), "{answers_first}");
        assert_eq!(screen.sees("button:Cancel"), !answers_first);
    }
}

/// With nothing else to show, the file is shown. But the keyboard stays where the user has put it.
#[test]
fn the_first_file_can_be_late_too() {
    let fake = Fake::with_files(FILES);
    let mut screen = fake.open(&empty_folder("late"));
    screen.double_click("tree:a").press("down");
    fake.work(&mut screen);
    assert!(screen.sees("front:a") && is_in_tree(&mut screen, "b"));
    screen.type_text("x").shows("a");

    // Without the tree, only the document can have the keyboard.
    let mut screen = Fake::open(&fake, &empty_folder("late"));
    screen.double_click("tree:a").press("alt-1");
    fake.work(&mut screen);
    screen.type_text("x").shows("xa");
}

/// Someone who is impatient asks twice. The first answer is as good as the second, and the second must not take the keyboard again.
#[test]
fn a_file_that_was_asked_for_twice_comes_with_the_first_answer() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a").double_click("tree:a");
    fake.take_messages();
    assert!(fake.do_file_work() && fake.do_file_work() && fake.tell(true));
    screen.cx.run_until_parked();
    screen.type_text("x").shows("xa");
    screen.click("tab:front");
    assert!(fake.tell(true));
    fake.work(&mut screen);
    assert!(screen.sees("behind:a"));
    assert_eq!(screen.texts(), ["other", "front", "xa"]);
}

/// The path of a file can also get its tab in another way: a new file is saved there.
#[test]
fn a_file_that_got_a_tab_meanwhile_stays_behind_too() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a").press("alt-insert").type_text("mine").press("ctrl-s");
    let place = path("a");
    screen.cx.simulate_new_path_selection(move |_| Some(place.into()));
    screen.cx.run_until_parked();
    screen.click("tab:other");
    fake.work(&mut screen);
    assert!(screen.sees("front:other"));
    assert_eq!(screen.texts(), ["other", "front", "mine"]);
}

/// What the user does while the backend takes its time.
#[derive(Clone, Debug)]
enum Step {
    Ask(&'static str),
    Type,
    /// The backend says this many things.
    Hear(usize),
    /// What the backend is about to say comes in the opposite order.
    TurnAround,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => prop::sample::select(&["a", "b", "front", "other"][..]).prop_map(Step::Ask),
        1 => Just(Step::Type),
        2 => (1..4usize).prop_map(Step::Hear),
        1 => Just(Step::TurnAround),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 60, failure_persistence: None, ..ProptestConfig::default() })]

    /// In the end, the file that was asked for last is in front, unless something was typed since.
    #[test]
    fn the_last_wish_counts_in_whatever_order_the_files_come(steps in prop::collection::vec(step(), 1..12)) {
        let fake = Fake::with_files(FILES);
        let mut screen = open(&fake);
        let mut front = "front";
        for step in steps {
            match step {
                Step::Ask(name) => {
                    screen.double_click(&format!("tree:{name}"));
                    front = name;
                }
                Step::Type => {
                    // The keyboard is in the tree or in a document, and both take this key.
                    screen.press("shift-right");
                    front = screen.cx.read(|cx| {
                        let front = screen.workspace.read(cx).editor().unwrap().read(cx).buffer().text();
                        FILES.iter().find(|(_, text)| *text == front).unwrap().0
                    });
                }
                Step::Hear(count) => {
                    fake.take_messages();
                    while fake.do_file_work() {}
                    for _ in 0..count {
                        fake.tell(true);
                    }
                    screen.cx.run_until_parked();
                }
                Step::TurnAround => {
                    fake.take_messages();
                    while fake.do_file_work() {}
                    fake.turn_answers_around();
                }
            }
        }
        fake.work(&mut screen);
        prop_assert!(screen.sees(&format!("front:{front}")), "{front} should be in front");
    }
}
