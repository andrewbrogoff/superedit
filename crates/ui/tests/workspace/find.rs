//! Finding and replacing, with real keys and clicks. The tests of `text` say what a match is.

use crate::fake::Fake;
use crate::screen::{Screen, empty_folder, on_this_system};
use gpui::{ClipboardItem, Keystroke, Modifiers, ScrollDelta, ScrollEvent, point, px, size};
use proptest::prelude::*;
use protocol::{Event, Response};
use std::ops::Range;

const WORDS: &str = "one two\none three\nOne\nstone\n";

/// Opens a window with this text in front.
fn open(text: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", text), ("b", "one more\n")]);
    let mut screen = fake.open(&empty_folder("find"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    (fake, screen)
}

/// What is selected in the document in front.
fn selected(screen: &Screen) -> Range<usize> {
    let editor = screen.workspace.read_with(&screen.cx, |workspace, _| workspace.editor().unwrap().clone());
    let selection = editor.read_with(&screen.cx, |editor, _| editor.buffer().selections()[0]);
    selection.anchor.min(selection.head)..selection.anchor.max(selection.head)
}

#[track_caller]
fn says(screen: &mut Screen, text: &str) {
    assert!(
        screen.sees(&format!("find says:{text}")),
        "it does not say {text:?}, and {:?} is selected",
        selected(screen)
    );
}

#[test]
fn the_nearest_match_is_selected_while_the_user_types() {
    let (_fake, mut screen) = open(WORDS);
    screen.press("down ctrl-f").type_text("o");
    assert_eq!(selected(&screen), 8..9);
    says(&mut screen, "3 of 5");
    screen.type_text("ne");
    assert_eq!(selected(&screen), 8..11);
    says(&mut screen, "2 of 4");
    screen.type_text("x");
    says(&mut screen, "No matches");
    assert_eq!(selected(&screen), 8..11, "the user stays there");
    screen.press("backspace ctrl-a").type_text("two");
    assert_eq!(selected(&screen), 4..7, "there is none behind the caret, so it is the first");
    screen.press("ctrl-a backspace");
    says(&mut screen, "");
    screen.shows(WORDS);
}

#[test]
fn keys_and_buttons_go_from_match_to_match_and_around_the_ends() {
    let (_fake, mut screen) = open(WORDS);
    screen.press("ctrl-f").type_text("one");
    let steps = [
        ("enter", 8..11, "2 of 4"),
        ("f3", 18..21, "3 of 4"),
        ("shift-enter", 8..11, "2 of 4"),
        ("shift-f3", 0..3, "1 of 4"),
        ("shift-f3", 24..27, "4 of 4. Went on from the end"),
        ("enter", 0..3, "1 of 4. Went on from the start"),
        ("enter", 8..11, "2 of 4"),
    ];
    for (keys, place, text) in steps {
        screen.press(keys);
        assert_eq!(selected(&screen), place, "{keys}");
        says(&mut screen, text);
    }
    screen.click("button:Next match");
    assert_eq!(selected(&screen), 18..21);
    screen.click("button:Previous match").click("button:Previous match");
    assert_eq!(selected(&screen), 0..3);
    // The keyboard is still in the bar. Escape gives it back, and then the match is typed over.
    screen.press("escape").type_text("x").shows(&WORDS.replacen("one", "x", 1));
    assert!(!screen.sees("find"));
}

#[test]
fn a_held_key_goes_on_although_it_comes_again_before_the_search_has_ended() {
    let (_fake, mut screen) = open(WORDS);
    screen.press("ctrl-f").type_text("one").press("f3 f3 f3");
    assert_ne!(selected(&screen), 0..3);
}

#[test]
fn a_step_is_made_although_another_program_changes_the_text_meanwhile() {
    let (fake, mut screen) = open(WORDS);
    screen.press("ctrl-f").type_text("one");
    let mut text = WORDS.to_owned();
    for place in [2, 3, 4, 1].into_iter().cycle().take(20) {
        text.insert_str(0, "x\n");
        fake.write("a.py", Some(&text));
        fake.look_for_changes();
        while fake.tell(false) {}
        screen.cx.run_until_parked();
        fake.take_messages();
        while fake.do_file_work() {}
        while fake.tell(true) {}
        // The new text is on its way now, and may be taken in before the search has ended.
        let key = Keystroke::parse(on_this_system("f3").leak()).unwrap();
        screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
        screen.cx.run_until_parked();
        says(&mut screen, &format!("{place} of 4{}", if place == 1 { ". Went on from the start" } else { "" }));
        assert_eq!(screen.text(), text);
    }
}

#[test]
fn a_closed_bar_still_goes_on_and_says_what_it_must_at_the_caret() {
    let (_fake, mut screen) = open(WORDS);
    screen.press("f3");
    assert!(screen.sees("Find:"), "without anything to look for, the user is asked");
    screen.type_text("tone").press("escape f3");
    assert_eq!(selected(&screen), 23..27);
    assert!(screen.sees("note:Went on from the start") && !screen.sees("find"));
    screen.press("ctrl-a").type_text("x").press("f3");
    assert!(screen.sees("note:No matches"));
    screen.press("ctrl-f alt-x").type_text("(").press("escape f3");
    assert!(screen.sees("note:This is not a valid regular expression: unclosed group"));
    // Escape in the text closes the bar too, but only once there is a single caret.
    screen.press("ctrl-z ctrl-f").click("text").press("ctrl-home");
    screen.cx.simulate_modifiers_change(Modifiers::none());
    screen.press("escape");
    assert!(!screen.sees("find"));
}

#[test]
fn a_selection_in_one_line_is_what_the_user_looks_for() {
    let (_fake, mut screen) = open("a.c\nabc a.c\n");
    screen.press("shift-end ctrl-f");
    assert!(screen.sees("Find:a.c"));
    says(&mut screen, "1 of 2");
    // It is still found exactly as it is where a dot stands for any letter.
    screen.press("alt-x").click("text").press("ctrl-end left shift-left shift-left shift-left ctrl-f");
    assert!(screen.sees("Find:a\\.c"));
    says(&mut screen, "2 of 2");
    // What is written in the bar is not replaced by what it has found.
    screen.type_text("a.").press("ctrl-f");
    assert!(screen.sees("Find:a."));
    says(&mut screen, "3 of 3");
    screen.press("escape ctrl-f");
    assert!(screen.sees("Find:a."), "the user has not selected this match");
    screen.press("escape left shift-right ctrl-f");
    assert!(screen.sees("Find:a"));
    // The old text is selected, so typing replaces it.
    screen.press("escape ctrl-home ctrl-f").type_text("b");
    assert!(screen.sees("Find:b"));
    screen.press("escape ctrl-a ctrl-f");
    assert!(screen.sees("Find:b"), "nobody looks for several lines");
}

#[test]
fn switches_say_what_a_match_is() {
    let (_fake, mut screen) = open(WORDS);
    screen.press("ctrl-f").type_text("one");
    for (key, name, text) in [
        ("alt-c", "Match case", "1 of 3"),
        ("alt-w", "Whole words", "1 of 2"),
        ("alt-c", "Match case", "1 of 3"),
        ("alt-w", "Whole words", "1 of 4"),
    ] {
        screen.press(key);
        says(&mut screen, text);
        screen.click(&format!("button:{name}")).click(&format!("button:{name}"));
        says(&mut screen, text);
    }
    screen.click("button:Regular expression").press("ctrl-a").type_text("^o");
    says(&mut screen, "1 of 3");
    screen.type_text("(");
    assert!(screen.sees("mistake:This is not a valid regular expression: unclosed group"));
    says(&mut screen, "");
    screen.press("backspace");
    says(&mut screen, "1 of 3");
}

#[test]
fn a_match_is_replaced_and_the_next_one_selected() {
    let (_fake, mut screen) = open("cat cat dog\n");
    screen.press("ctrl-r").type_text("cat").press("tab").type_text("catcat").press("enter");
    screen.shows("catcat cat dog\n");
    assert_eq!(selected(&screen), 7..10, "what was put in is not found again");
    screen.click("button:Replace").shows("catcat catcat dog\n");
    // If something else is selected, that stays as it is.
    screen.click("text").press("ctrl-end").click("button:Replace").shows("catcat catcat dog\n");
    assert_eq!(selected(&screen), 0..3);
    screen.press("ctrl-z").shows("catcat cat dog\n");
    screen.press("ctrl-f");
    assert!(!screen.sees("button:Replace"));
}

#[test]
fn everything_is_replaced_in_one_step() {
    let text = "ab\r\n".repeat(12_345);
    let (_fake, mut screen) = open(&text);
    screen.press("ctrl-r").type_text("(a)(b)");
    says(&mut screen, "No matches");
    screen.press("alt-x");
    says(&mut screen, "1 of more than 10,000");
    screen.press("shift-f3");
    assert_eq!(selected(&screen).end, text.len() - 2, "steps go beyond the marked ones");
    says(&mut screen, "More than 10,000 matches. Went on from the end");
    let position = screen.place("text").unwrap() + point(px(100.0), px(0.0));
    let delta = ScrollDelta::Pixels(point(px(0.0), px(1e6)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    screen.press("tab").type_text("$2$1").click("button:Replace all").shows(&text.replace("ab", "ba"));
    says(&mut screen, "No matches. Replaced 12,345");
    screen.cx.simulate_click(position, Modifiers::none());
    assert!(screen.caret() < 200, "the view has not moved");
    screen.press("ctrl-z").shows(&text);
}

#[test]
fn a_text_that_would_get_too_large_is_not_changed() {
    let text = "a".repeat(9000);
    let (_fake, mut screen) = open(&text);
    screen.press("ctrl-r").type_text("a").press("tab");
    screen.cx.write_to_clipboard(ClipboardItem::new_string("b".repeat(1000)));
    screen.press("ctrl-v").click("button:Replace all");
    assert!(screen.sees("question:This text is too large"));
    screen.shows(&text);
}

#[test]
fn nothing_happens_any_more_if_the_user_has_gone_on() {
    let (_fake, mut screen) = open("cat cat\n");
    screen.press("ctrl-r").type_text("cat").press("tab");
    screen.press_and_click("enter", "text");
    screen.shows("cat cat\n");
    says(&mut screen, "2 matches. Nothing was replaced, because the text or the selection has changed");
    screen.press("ctrl-home").press_and_click(on_this_system("f3").leak(), "text");
    assert_eq!(selected(&screen), 8..8);
}

#[test]
fn a_field_has_only_one_line() {
    let (_fake, mut screen) = open("onetwo\n");
    screen.cx.write_to_clipboard(ClipboardItem::new_string("one\r\ntwo\n".into()));
    screen.press("ctrl-r ctrl-v");
    says(&mut screen, "1 of 1");
    screen.type_text("x");
    assert!(screen.sees("Find:onetwox"));
    screen.press("ctrl-z ctrl-z");
    assert!(screen.sees("Find:"), "a paste is one step");
    screen.press("tab ctrl-v");
    assert!(screen.sees("Replace with:onetwo"));
}

#[test]
fn another_tab_is_searched_as_soon_as_it_is_in_front() {
    let (fake, mut screen) = open(WORDS);
    screen.press("ctrl-f").type_text("one");
    screen.double_click("tree:b");
    fake.work(&mut screen);
    says(&mut screen, "1 match");
    screen.press("ctrl-tab");
    says(&mut screen, "1 of 4");
    screen.click("close:b").click("close:a.py");
    assert!(!screen.sees("find"));
    screen.press("ctrl-f").check_keyboard();
}

#[test]
fn matches_are_marked_as_long_as_the_bar_is_there() {
    let (_fake, mut screen) = open(WORDS);
    screen.press("shift-right shift-right shift-right");
    let quads = |screen: &mut Screen| screen.cx.update(|window, _| window.painted_quads().len());
    let before = quads(&mut screen);
    screen.press("ctrl-f").click("button:Match case");
    let with_case = quads(&mut screen);
    screen.click("button:Match case");
    assert_eq!(quads(&mut screen), with_case + 1, "`One` is marked too");
    screen.press("escape");
    assert_eq!(quads(&mut screen), before);
}

/// The bar has room for its buttons in the smallest window.
#[test]
fn everything_fits_in_a_narrow_window() {
    let (_fake, mut screen) = open(WORDS);
    screen.press("ctrl-r");
    screen.cx.simulate_resize(size(px(480.0), px(400.0)));
    for name in ["Match case", "Next match", "Close search", "Replace", "Replace all"] {
        let place = screen.cx.debug_bounds(format!("button:{name}").leak()).unwrap();
        assert!(place.right() <= px(480.0), "{name} is at {place:?}");
    }
    screen.click("button:Close search").type_text("x").shows(&format!("x{WORDS}"));
}

#[test]
fn what_a_program_has_printed_is_searched_too() {
    let (fake, mut screen) = open("a line\n");
    screen.press("shift-f9");
    fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
    fake.answer_debugging(Ok(Response::Done), &mut screen);
    let print = |screen: &mut Screen, text: &str| {
        fake.say(Event::Output { text: text.into() }, screen);
        screen.wait(100);
    };
    print(&mut screen, "line 1\nline 2\n");
    screen.press("alt-5 ctrl-r").type_text("line");
    says(&mut screen, "1 of 2");
    assert!(!screen.sees("button:Replace"), "it cannot be changed");
    print(&mut screen, "line 3\n");
    says(&mut screen, "1 of 3");
    screen.press("enter");
    says(&mut screen, "2 of 3");
    screen.press("escape shift-end ctrl-c");
    let copied = screen.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("line 2"), "the keyboard is in the output again");
    // Without the bar, there is no place to say something. And Escape first closes that.
    screen.press("f3");
    says(&mut screen, "3 of 3");
    screen.press("escape");
    assert!(!screen.sees("find"));
    screen.press("escape f3");
    assert_eq!(selected(&screen), 2..6, "the document has the keyboard, so it is searched");
    screen.press("alt-5 ctrl-f alt-5");
    assert!(!screen.sees("find"), "the bar goes with the panel");
    screen.check_keyboard();
}

#[derive(Clone, Debug)]
enum Step {
    Press(&'static str),
    Type(&'static str),
    /// Another program writes the file.
    Write(String),
}

fn step() -> impl Strategy<Value = Step> {
    let keys =
        ["f3", "shift-f3", "ctrl-z", "ctrl-shift-z", "backspace", "delete", "left", "down", "ctrl-home", "enter"];
    prop_oneof![
        4 => prop::sample::select(keys.to_vec()).prop_map(Step::Press),
        2 => prop::sample::select(vec!["a", "b", "ab"]).prop_map(Step::Type),
        1 => "[ab\n]{0,12}".prop_map(Step::Write),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 60, failure_persistence: None, ..ProptestConfig::default() })]

    /// Whatever happens to the text, the bar speaks of the text as it is now.
    #[test]
    fn the_bar_follows_the_text(text in "[ab\n]{0,30}", steps in prop::collection::vec(step(), 1..12)) {
        let (fake, mut screen) = open(&text);
        screen.press("ctrl-f").type_text("ab").click("text");
        for step in steps {
            match step {
                Step::Press(keys) => drop(screen.press(keys)),
                Step::Type(text) => drop(screen.type_text(text)),
                Step::Write(text) => {
                    fake.write("a.py", Some(&text));
                    fake.settle(&mut screen);
                }
            }
            let text = screen.text();
            let selected = selected(&screen);
            let count = text.matches("ab").count();
            let place = text.match_indices("ab").position(|(start, _)| (start..start + 2) == selected);
            let expected = match (count, place) {
                (0, _) => "No matches".into(),
                (_, Some(place)) => format!("{} of {count}", place + 1),
                (1, None) => "1 match".into(),
                (_, None) => format!("{count} matches"),
            };
            let is_said = ["", ". Went on from the start", ". Went on from the end"]
                .iter()
                .any(|news| screen.sees(&format!("find says:{expected}{news}")));
            prop_assert!(is_said, "{expected} is not said about {text:?}");
        }
    }
}
