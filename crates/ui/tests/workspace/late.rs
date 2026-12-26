//! Answers that come only after the user has gone on. The keyboard must stay where the user has put it, or typing changes the wrong file.
//!
//! In most tests, a file is asked for, something else happens, and only then does the backend answer. The last ones are about tabs
//! that close late, and about questions.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{
    App, EntityInputHandler, InputEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    Point, ScrollDelta, ScrollEvent, Window, point, px, size,
};
use proptest::prelude::*;
use std::path::PathBuf;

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

/// The wheel and the mouse do nothing that a file could disturb, and neither does a key like Ctrl that is let go after a click.
#[test]
fn looking_around_is_still_waiting() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a");
    let position = screen.place("tab:other").unwrap();
    screen.cx.simulate_mouse_move(position, None, Modifiers::none());
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-10.0)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    for held in [Modifiers::control(), Modifiers::shift(), Modifiers::alt(), Modifiers::command()] {
        screen.cx.simulate_modifiers_change(held);
        screen.cx.simulate_modifiers_change(Modifiers::none());
    }
    fake.work(&mut screen);
    screen.type_text("x").shows("xa");
}

/// A place in the text of the document in front, behind its last character.
fn in_the_text(screen: &mut Screen) -> Point<Pixels> {
    in_the_text_below(screen, "front:front")
}

fn in_the_text_below(screen: &mut Screen, tab: &str) -> Point<Pixels> {
    screen.place(tab).unwrap() + point(px(300.0), px(40.0))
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
        ("a new file", |screen| _ = screen.press("escape alt-insert"), "cd"),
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
    screen.cx.simulate_click(place, Modifiers::none());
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
        screen.cx.simulate_click(place, Modifiers::none());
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

/// Someone who is impatient asks twice. One answer is enough. A second one would bring the tab back after it was closed.
#[test]
fn a_file_that_was_asked_for_twice_is_read_once() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a").double_click("tree:a");
    fake.take_messages();
    assert!(fake.do_file_work() && !fake.do_file_work() && fake.tell(true));
    screen.cx.run_until_parked();
    assert!(screen.sees("front:a"));
    screen.press("ctrl-f4");
    fake.work(&mut screen);
    assert_eq!(screen.texts(), ["other", "front"]);

    // Asking again after it was closed, or after the user did something else, works as the first time.
    screen.double_click("tree:a").press("down").double_click("tree:a");
    fake.work(&mut screen);
    screen.type_text("x").shows("xa");
}

/// Not even for a moment does the first of two files take the keyboard. What is typed in that moment would go into it.
#[test]
fn only_the_last_of_two_files_comes_to_the_front() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a").double_click("tree:b");
    fake.take_messages();
    assert!(fake.do_file_work() && fake.do_file_work() && fake.tell(true));
    screen.cx.run_until_parked();
    assert!(screen.sees("behind:a") && screen.sees("front:front") && is_in_tree(&mut screen, "b"));
    assert!(fake.tell(true));
    screen.cx.run_until_parked();
    assert!(screen.sees("front:b") && !is_in_tree(&mut screen, "b"));
}

/// Someone who looks for a tab and is about to click it must not hit another one.
#[test]
fn a_late_file_does_not_move_the_row_of_tabs() {
    let names: Vec<_> = (0..8).map(|number| format!("a_long_name_{number}")).collect();
    let files: Vec<_> = names.iter().map(|name| (name.as_str(), "text")).collect();
    let files = [&files[..], &[("late", "late"), ("same", "same"), ("folder/same", "same")]].concat();
    let fake = Fake::with_files(&files);
    let mut screen = fake.open(&empty_folder("late"));
    for name in &names {
        screen.double_click(&format!("tree:{name}"));
        fake.work(&mut screen);
    }
    screen.cx.simulate_resize(size(px(700.0), px(600.0)));
    let scroll_back = |screen: &mut Screen, front: &str| {
        let position = screen.place(front).unwrap();
        let delta = ScrollDelta::Pixels(point(px(300.0), px(0.0)));
        screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
        assert!(screen.place(front).unwrap().x > position.x, "the row was scrolled");
        screen.place("tab:a_long_name_4").unwrap()
    };
    screen.double_click("tree:late").press("down");
    let before = scroll_back(&mut screen, "front:a_long_name_7");
    fake.work(&mut screen);
    assert!(screen.sees("behind:late"));
    assert_eq!(screen.place("tab:a_long_name_4").unwrap(), before);

    // Also if the tab in front now shows its folder, because the late file has the same name.
    screen.click("tree:folder").press("right");
    fake.work(&mut screen);
    screen.press("down enter");
    fake.work(&mut screen);
    screen.double_click("tree:folder").double_click("tree:same").press("down");
    let before = scroll_back(&mut screen, "front:same");
    fake.work(&mut screen);
    let longer = PathBuf::from_iter(["folder", "same"]);
    assert!(screen.sees("behind:same") && screen.sees(&format!("front:{}", longer.display())));
    assert_eq!(screen.place("tab:a_long_name_4").unwrap(), before);

    // A tab that comes to the front is brought into view.
    screen.click("tab:a_long_name_4").press("ctrl-tab ctrl-tab ctrl-tab ctrl-tab");
    let place = screen.place("front:late").unwrap();
    assert!(place.x < px(700.0) && place.x > px(200.0));
}

/// The editor itself shows this one, when an input method writes more than fits.
#[test]
fn a_late_file_stays_behind_the_warning_about_a_text_that_is_too_large() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a");
    let editor = screen.cx.read(|cx| screen.workspace.read(cx).editor().unwrap().clone());
    let write_too_much = |screen: &mut Screen| {
        screen.cx.update(|window, cx| {
            let text = "x".repeat(text::MAX_BYTES + 1);
            editor.update(cx, |editor, cx| editor.replace_text_in_range(None, &text, window, cx));
        });
    };
    write_too_much(&mut screen);
    assert!(screen.sees("button:OK"));
    fake.work(&mut screen);
    assert!(screen.sees("button:OK") && screen.sees("behind:a") && screen.sees("front:front"));

    // The mouse can answer it before the file comes, and that is not a click in the window.
    screen.click("button:OK").double_click("tree:b");
    write_too_much(&mut screen);
    screen.click("button:OK");
    fake.work(&mut screen);
    assert!(screen.sees("behind:b") && screen.sees("front:front"));
}

/// The path of a file can also get its tab in another way: a new file is saved there.
#[test]
fn a_file_that_got_a_tab_meanwhile_stays_behind_too() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.double_click("tree:a").press("escape alt-insert").type_text("mine").press("ctrl-s");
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
        let mut shown = "front";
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
            // Until then, what was in front stays there, and no other file is shown for a moment.
            if !screen.sees(&format!("front:{shown}")) {
                prop_assert!(screen.sees(&format!("front:{front}")), "neither {shown} nor {front} is in front");
                shown = front;
            }
        }
        fake.work(&mut screen);
        prop_assert!(screen.sees(&format!("front:{front}")), "{front} should be in front");
    }
}

/// Opens the two files, with a letter typed into each. The keyboard is in the second one.
fn open_changed(fake: &Fake) -> Screen {
    let mut screen = open(fake);
    screen.click("tab:other").press("ctrl-end").type_text("1").click("tab:front").type_text("1");
    screen
}

/// A save can take long too, and the tab closes when it ends. Until then, the user may have gone to the tree or to another tab.
#[test]
fn a_tab_that_closes_late_leaves_the_keyboard_where_it_is() {
    let fake = Fake::with_files(FILES);
    let mut screen = open_changed(&fake);
    screen.press("ctrl-s ctrl-f4 alt-1 down");
    assert!(is_in_tree(&mut screen, "other"));
    fake.work(&mut screen);
    assert!(is_in_tree(&mut screen, "other") && screen.sees("front:other"));
    assert_eq!(screen.texts(), ["other1"]);

    // The last tab closes too, and then the tree has more than one reason to have the keyboard.
    screen.press("ctrl-s ctrl-f4 up");
    fake.work(&mut screen);
    assert!(is_in_tree(&mut screen, "front") && screen.texts().is_empty());
}

/// If the tab still has the keyboard when it closes, the next one gets it. The sign that closes a tab belongs to the tab.
#[test]
fn a_tab_that_closes_late_hands_its_keyboard_on() {
    for keys in ["ctrl-s ctrl-f4", "ctrl-s ctrl-f4 alt-1 tab tab"] {
        let fake = Fake::with_files(FILES);
        let mut screen = open_changed(&fake);
        screen.press(keys);
        fake.work(&mut screen);
        screen.type_text("x").shows("other1x");
    }
}

/// The tab in front stays in front when one before it goes away, also if there are more behind it.
#[test]
fn a_tab_that_closes_late_leaves_the_front_as_it_is() {
    let fake = Fake::with_files(FILES);
    let mut screen = open_changed(&fake);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.click("tab:other").press("ctrl-s ctrl-f4").click("tab:front");
    fake.work(&mut screen);
    assert!(screen.sees("front:front") && screen.sees("behind:a") && !screen.sees("tab:other"));
}

/// The next letter can come before the window is drawn again. It belongs to the text that is in front by then.
#[test]
fn no_letter_is_lost_after_a_tab_has_closed() {
    let press = |key: &'static str, window: &mut Window, cx: &mut App| {
        window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
    };
    for with_mouse in [false, true] {
        let fake = Fake::with_files(FILES);
        let mut screen = open(&fake);
        let position = screen.place("close:front").unwrap();
        screen.cx.update(|window, cx| {
            if with_mouse {
                let (button, modifiers, click_count) = (MouseButton::Left, Modifiers::none(), 1);
                let down = MouseDownEvent { position, button, modifiers, click_count, first_mouse: false };
                window.dispatch_event(down.to_platform_input(), cx);
                let up = MouseUpEvent { position, button, modifiers, click_count };
                window.dispatch_event(up.to_platform_input(), cx);
            } else {
                press(if cfg!(target_os = "macos") { "cmd-w" } else { "ctrl-f4" }, window, cx);
            }
            press("x", window, cx);
            press("y", window, cx);
        });
        screen.cx.run_until_parked();
        assert_eq!(screen.texts(), ["xyother"], "{with_mouse}");
    }
}

/// Whoever opens a file again wants to see it, and not that it goes away when its save has ended.
#[test]
fn a_file_that_is_opened_again_does_not_close_any_more() {
    let fake = Fake::with_files(FILES);
    let mut screen = open_changed(&fake);
    screen.press("ctrl-s ctrl-f4").click("tab:other").double_click("tree:front");
    fake.work(&mut screen);
    assert_eq!(screen.type_text("x").texts(), ["other1", "f1xront"]);

    // Also a new document that has just got its place. The tree still shows a file there, which another program has just deleted.
    let mut screen = open(&fake);
    fake.write("a", None);
    screen.press("alt-insert").type_text("mine").press("ctrl-f4").click("button:Save");
    screen.cx.simulate_new_path_selection(|_| Some(path("a").into()));
    screen.cx.run_until_parked();
    screen.click("tab:other").double_click("tree:a");
    fake.work(&mut screen);
    assert_eq!((fake.read("a").as_deref(), screen.sees("front:a")), (Some("mine"), true));

    // The other ones still close.
    let mut screen = open_changed(&fake);
    screen.press("ctrl-s ctrl-f4").double_click("tree:other");
    fake.work(&mut screen);
    assert_eq!(screen.texts().len(), 1);
}

/// Selecting with the mouse goes on although a tab behind goes away.
#[test]
fn a_tab_that_closes_late_does_not_end_a_drag() {
    let fake = Fake::with_files(FILES);
    let mut screen = open_changed(&fake);
    screen.press("ctrl-s ctrl-f4").click("tab:other");
    let end = in_the_text_below(&mut screen, "front:other");
    let start = end - point(px(290.0), px(0.0));
    let none = Modifiers::none();
    screen.cx.simulate_mouse_down(end, MouseButton::Left, none);
    fake.work(&mut screen);
    screen.cx.simulate_mouse_move(start, MouseButton::Left, none);
    screen.cx.simulate_mouse_up(start, MouseButton::Left, none);
    screen.type_text("x").shows("x");
}

/// A document without a place has to be given one first. The system asks for it in a window of its own, so this one can be used.
#[test]
fn a_new_document_that_closes_late_leaves_the_keyboard_where_it_is() {
    let fake = Fake::with_files(FILES);
    let mut screen = open(&fake);
    screen.press("alt-insert").type_text("mine").press("ctrl-f4").click("button:Save").press("alt-1 up");
    screen.cx.simulate_new_path_selection(|_| Some(path("c").into()));
    fake.work(&mut screen);
    assert_eq!(fake.read("c").as_deref(), Some("mine"));
    assert_eq!(screen.texts(), ["other", "front"]);
    assert!(is_in_tree(&mut screen, "b"));
}

/// Every question gives the keyboard back, also if a second one has taken its place.
#[test]
fn a_question_gives_the_keyboard_back() {
    type Asking = fn(&mut Screen);
    let askings: &[(&str, Asking, &str)] = &[
        ("trust", |screen| _ = screen.click("button:Trust…"), "Trust"),
        ("a conflict", |screen| _ = screen.click("button:Choose"), "Cancel"),
        ("a conflict, with their text", |screen| _ = screen.click("button:Choose"), "Use theirs"),
        ("the window closes", |screen| assert!(!screen.cx.simulate_close()), "Cancel"),
        (
            "the window closes twice",
            |screen| {
                screen.cx.simulate_close();
                screen.cx.run_until_parked();
                screen.cx.simulate_close();
            },
            "Cancel",
        ),
    ];
    for (name, asking, answer) in askings {
        for in_tree in [true, false] {
            let fake = Fake::with_files(FILES);
            let mut screen = Screen::open(fake.connect(), &empty_folder("late"), crate::fake::FOLDER);
            screen.click("button:Do not trust");
            fake.work(&mut screen);
            screen.double_click("tree:front");
            fake.work(&mut screen);
            screen.type_text("1");
            fake.write("front", Some("theirs"));
            fake.work(&mut screen);
            if in_tree {
                screen.press("alt-1");
            }
            asking(&mut screen);
            screen.cx.run_until_parked();
            screen.click(&format!("button:{answer}"));
            fake.work(&mut screen);
            assert_eq!(is_in_tree(&mut screen, "front"), in_tree, "{name}");
            let before = screen.text();
            screen.type_text("x");
            assert_eq!(screen.text() == before, in_tree, "{name}");
        }
    }
}
