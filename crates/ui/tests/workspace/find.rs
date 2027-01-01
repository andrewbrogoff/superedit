//! Finding and replacing, with real keys and clicks. The tests of `text` say what a match is.

use crate::fake::{Fake, Repo, path};
use crate::screen::{Screen, empty_folder, on_this_system};
use gpui::{
    Bounds, ClipboardItem, Keystroke, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollEvent, point, px, size,
};
use proptest::prelude::*;
use protocol::{Diagnostic, Event, Location, Response, Severity};
use std::ops::Range;
use text::Point;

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
    assert!(!screen.sees("hint:Find"), "it would stand on the text");
    screen.press("ctrl-a backspace");
    assert!(screen.sees("hint:Find"));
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

/// Otherwise the selection would run on for long after the key is let go.
#[test]
fn only_ten_steps_wait_for_a_slow_search() {
    let (_fake, mut screen) = open(&"one ".repeat(20));
    screen.press("ctrl-f").type_text("one").press(&["f3"; 15].join(" "));
    assert_eq!(selected(&screen), 44..47);
}

/// All keys come before the first search has ended.
#[test]
fn quick_keys_do_what_slow_ones_do() {
    for (keys, place) in [
        ("o n e", 8..11),
        ("o n e enter", 18..21),
        ("o n e shift-enter", 0..3),
        ("o n e shift-enter shift-enter", 24..27),
        ("o n e enter enter enter", 0..3),
        ("t shift-enter", 4..5),
        ("o n e enter shift-enter", 8..11),
    ] {
        let (_fake, mut screen) = open(WORDS);
        screen.press("down ctrl-f").press(keys);
        assert_eq!(selected(&screen), place, "{keys}");
    }
    let (_fake, mut screen) = open(WORDS);
    screen.press("ctrl-f").type_text("one").press("f3").press("f3 shift-f3");
    assert_eq!(selected(&screen), 8..11);
    screen.click_twice_at_once("button:Next match");
    assert_eq!(selected(&screen), 24..27);
}

/// Presses F3 while the text that another program has written is on its way. It may be taken in before the search has ended.
fn step_while_it_changes(fake: &Fake, screen: &mut Screen, text: &str) {
    fake.write("a.py", Some(text));
    fake.look_for_changes();
    while fake.tell(false) {}
    screen.cx.run_until_parked();
    fake.take_messages();
    while fake.do_file_work() {}
    while fake.tell(true) {}
    let key = Keystroke::parse(on_this_system("f3").leak()).unwrap();
    screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
    screen.cx.run_until_parked();
}

/// The step was on its way to a match that is none any more.
#[test]
fn a_step_never_ends_at_something_else_than_a_match() {
    for _ in 0..10 {
        let (fake, mut screen) = open("one one one\n");
        screen.press("ctrl-f").type_text("one");
        step_while_it_changes(&fake, &mut screen, "one oXe one\n");
        assert_eq!((screen.text().as_str(), selected(&screen)), ("one oXe one\n", 8..11));
        says(&mut screen, "2 of 2");
    }
}

/// The first `cat` is still there, but it is no whole word any more.
#[test]
fn a_step_does_not_end_in_a_line_that_has_changed_beside_the_match() {
    for (before, caret, after, place) in
        [("a cat\ncat\n", "ctrl-home", "a cats\ncat\n", 7..10), ("cat\ncat\n", "ctrl-end", "scat\ncat\n", 5..8)]
    {
        for _ in 0..10 {
            let (fake, mut screen) = open(before);
            screen.press("ctrl-f alt-w").type_text("cat").press("escape").press(caret);
            step_while_it_changes(&fake, &mut screen, after);
            assert_eq!((screen.text().as_str(), selected(&screen)), (after, place.clone()));
        }
    }
}

#[test]
fn a_key_counts_for_the_tab_that_is_in_front_by_then() {
    let (fake, mut screen) = open(WORDS);
    screen.double_click("tree:b");
    fake.work(&mut screen);
    screen.press("ctrl-tab ctrl-f").type_text("one").press("escape").press("f3 ctrl-tab f3");
    assert_eq!((screen.text().as_str(), selected(&screen)), ("one more\n", 0..3));
}

#[test]
fn a_corrected_text_is_looked_for_from_where_the_typing_began() {
    let (_fake, mut screen) = open("a fa foo fa fa\n");
    screen.press("right ctrl-f").type_text("foo");
    assert_eq!(selected(&screen), 5..8);
    screen.press("backspace backspace").type_text("a");
    assert_eq!(selected(&screen), 2..4);
    // After a step, it goes on from there.
    screen.press("enter").press("backspace");
    assert_eq!(selected(&screen), 9..10);
    screen.press("escape ctrl-f").type_text("a");
    assert_eq!(selected(&screen), 10..11, "the user has begun again");
    let position = screen.place("text").unwrap() + point(px(100.0), px(0.0));
    screen.cx.simulate_click(position, Modifiers::none());
    screen.press("ctrl-home");
    let field = screen.place("Find:a").unwrap() + point(px(20.0), px(0.0));
    screen.cx.simulate_click(field, Modifiers::none());
    screen.press("ctrl-a").type_text("fa");
    assert_eq!(selected(&screen), 2..4, "the user has gone elsewhere");
}

#[test]
fn a_step_is_made_although_another_program_changes_the_text_meanwhile() {
    let (fake, mut screen) = open(WORDS);
    screen.press("ctrl-f").type_text("one");
    let mut text = WORDS.to_owned();
    for place in [2, 3, 4, 1].into_iter().cycle().take(20) {
        text.insert_str(0, "x\n");
        step_while_it_changes(&fake, &mut screen, &text);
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
    screen.press("f3");
    assert!(screen.sees("note:No matches") && !screen.sees("notice:No matches"), "a note is in nobody's way");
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

/// With all its signs escaped, a very long one would not even fit into the field.
#[test]
fn a_long_selection_is_not_what_the_user_looks_for() {
    for (length, is_taken) in [(1000, true), (1001, false)] {
        let (_fake, mut screen) = open(&".".repeat(length));
        screen.press("ctrl-f alt-x escape ctrl-a ctrl-f");
        assert_eq!(screen.sees(&format!("Find:{}", r"\.".repeat(length))), is_taken);
        assert_eq!(screen.sees("Find:"), !is_taken);
    }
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
    screen.press("ctrl-shift-z").type_text("!").shows("catcat catcat! dog\n");
    screen.press("ctrl-f");
    assert!(!screen.sees("button:Replace"));
}

#[test]
fn up_to_ten_thousand_matches_are_counted() {
    for (count, text) in [(100, "1 of 100"), (10_000, "1 of 10,000")] {
        let (_fake, mut screen) = open(&"a\n".repeat(count));
        screen.press("ctrl-f").type_text("a");
        says(&mut screen, text);
    }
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

/// So many matches are replaced several at a time. Whatever lies between two of them must not notice.
#[test]
fn replacing_very_many_matches_moves_nothing_else() {
    let (fake, mut screen) = open(&"\tab = cd\n".repeat(20_000));
    let place = |utf16| Point { line: 31, utf16 };
    let problem = Diagnostic {
        start: place(1),
        end: place(3),
        severity: Severity::Error,
        message: "no".into(),
        source: "ty".into(),
        code: None,
    };
    let event = Event::Diagnostics {
        unchecked_types: None,
        tool: "ty".into(),
        path: path("a.py"),
        version: None,
        items: vec![problem],
    };
    fake.say(event, &mut screen);
    screen.press(&"down ".repeat(21)).press("ctrl-f8").press(&"down ".repeat(21)).press("right ctrl-b");
    let first = Point { line: 0, utf16: 0 };
    let definition = Location { path: path("a.py"), start: first, end: first };
    fake.answer(Ok(Response::Locations(vec![definition])), &mut screen);
    screen.press("ctrl-r alt-x").type_text(r"\t").press("tab").type_text(r"\n        - ");
    let position = screen.place("text").unwrap() + point(px(100.0), px(0.0));
    screen.cx.simulate_click(position, Modifiers::none());
    screen.press("ctrl-home").press(&"down ".repeat(12)).press("right").click("button:Replace all");
    screen.shows(&"\n        - ab = cd\n".repeat(20_000));
    let place = |line: usize| line * 19 + 11;
    assert_eq!((screen.caret(), screen.breakpoints()), (place(12), vec![43]));
    screen.press("f2");
    assert_eq!(screen.caret(), place(31), "the problem");
    screen.press("ctrl-alt-left");
    assert_eq!(screen.caret(), place(42), "the way back");
}

/// The user goes on writing in the document, and Undo is for that. With the keyboard, it is the same.
#[test]
fn undo_after_replacing_everything_takes_that_back() {
    let (_fake, mut screen) = open(WORDS);
    screen.press("ctrl-r").type_text("one").press("tab").type_text("1").click("button:Replace all");
    screen.shows("1 two\n1 three\n1\nst1\n").press("ctrl-z").shows(WORDS);
    screen.press("ctrl-r tab tab tab tab tab tab tab tab tab tab").press_button();
    screen.shows("1 two\n1 three\n1\nst1\n").press("ctrl-z").shows(WORDS);
    // Typing goes on behind the first of them, which was selected, and does not replace it.
    screen.press("ctrl-home ctrl-r").type_text("one").click("button:Replace all").type_text("x");
    screen.shows("1x two\n1 three\n1\nst1\n").press("ctrl-z ctrl-z").shows(WORDS);
    screen.press("ctrl-shift-z").type_text("x").shows("1x two\n1 three\n1\nst1\n").press("ctrl-z ctrl-z").shows(WORDS);
    // Nothing was replaced, so the selection stays, and the user goes on in the bar.
    screen.press("ctrl-home shift-end ctrl-f").type_text("no").press("ctrl-r").click("button:Replace all");
    assert_eq!(selected(&screen), 0..7);
    says(&mut screen, "No matches");
    screen.type_text("t");
    assert!(screen.sees("Find:t"));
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
    screen.press_and_click(on_this_system("f3").leak(), "text");
    says(&mut screen, "2 matches"); // And not that the search went on from the start.
    screen.shows("cat cat\n");
    // Another text with the same caret, and the same text with another one.
    screen.press("ctrl-home");
    for key in ["delete", "right"] {
        screen.click_and_press("button:Replace all", key);
        screen.shows("at cat\n");
        says(&mut screen, "1 match. Nothing was replaced, because the text or the selection has changed");
    }
    // One of two carets goes away.
    screen.press("ctrl-home").type_text("c").press("ctrl-home alt-j alt-j");
    screen.click_and_press("button:Replace all", "escape");
    screen.shows("cat cat\n");
}

/// The user has gone on, so the keyboard stays where they want it.
#[test]
fn a_late_replacement_leaves_the_keyboard_to_the_next_search() {
    let (_fake, mut screen) = open("one one one\n");
    screen.press("ctrl-r").type_text("one").press("tab").type_text("two");
    screen.click_and_press("button:Replace all", "ctrl-f");
    screen.type_text("z").shows("two two two\n");
    assert!(screen.sees("Find:z"));
}

/// Otherwise the rest of the new name would go into the text.
#[test]
fn a_late_replacement_does_not_close_the_box_for_a_new_name() {
    let (_fake, mut screen) = open("cat cat\n");
    screen.press("ctrl-r").type_text("cat").press("tab").type_text("dog");
    for key in ["enter", "escape", "shift-f6"] {
        let key = Keystroke::parse(on_this_system(key).leak()).unwrap();
        screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
    }
    screen.type_text("x").shows("cat cat\n");
    assert!(screen.sees("new name"));
    assert!(screen.sees("notice:Nothing was replaced, because a rename or a list of choices came first"));
}

#[test]
fn a_closed_document_is_not_changed_any_more() {
    let fake = Fake::with_files(&[("a.py", "cat cat\n")]);
    let state = empty_folder("find-closed");
    let mut screen = fake.open(&state);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    screen.press("ctrl-r").type_text("cat").press("tab").type_text("dog");
    screen.press_and_click("enter", "close:a.py");
    assert!(!screen.sees("tab:a.py"));
    screen.kill();
    let mut screen = fake.open(&state);
    fake.settle(&mut screen);
    assert!(!screen.sees("tab:a.py"), "there is nothing to get back");
}

#[test]
fn the_step_after_a_replacement_is_made_only_in_the_same_document() {
    let (fake, mut screen) = open("one one\n");
    screen.double_click("tree:b");
    fake.work(&mut screen);
    screen.press("ctrl-tab ctrl-r").type_text("one").press("tab").type_text("1");
    screen.press_and_click("enter", "tab:b");
    assert_eq!((screen.text().as_str(), selected(&screen)), ("one more\n", 0..0));
    screen.press("ctrl-tab").shows("1 one\n");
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
    screen.press("f3");
    assert_eq!((selected(&screen), quads(&mut screen)), (8..11, before));
}

/// A program can print all the time, and a user can type.
#[test]
fn a_search_ends_although_the_text_changes_again_and_again() {
    let (_fake, mut screen) = open("x\n");
    screen.press("ctrl-f").type_text("x");
    screen.click("text").press("ctrl-home");
    // Each step does one task by chance, and most of those are not for the search. So it can take a while until its turn has come twice.
    let has_ended = (2..500).any(|count| {
        let key = Keystroke::parse("x").unwrap();
        screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
        screen.cx.executor().tick(); // Too little for a search from its start to its end.
        (2..=count).any(|count| screen.sees(&format!("find says:{count} matches")))
    });
    assert!(has_ended, "nothing new was found");
}

/// The places in the text that have a background or a caret, in pixels.
fn boxes(screen: &mut Screen) -> Vec<Bounds<Pixels>> {
    let text = screen.cx.debug_bounds("text").unwrap();
    let (quads, scale) = screen.cx.update(|window, _| (window.painted_quads(), window.scale_factor()));
    let boxes = quads.iter().map(|quad| quad.bounds.map(|side| px(side.as_f32() / scale)));
    boxes
        .filter(|place| place.size.height == px(22.0) && place.left() > text.left() && text.contains(&place.origin))
        .collect()
}

#[test]
fn marks_are_behind_their_words_far_along_a_long_line() {
    let start = "x ".repeat(100_000);
    let (_fake, mut screen) = open(&format!("{start}one two one"));
    screen.press("ctrl-f").type_text("one").click("text").press("end");
    let caret = selected(&screen).start as f32;
    let (carets, marks): (Vec<_>, Vec<_>) =
        boxes(&mut screen).into_iter().partition(|place| place.size.width == px(2.0));
    assert_eq!((carets.len(), marks.len()), (1, 2));
    for (mark, word) in marks.iter().zip([start.len(), start.len() + 8]) {
        let column = mark.size.width / 3.0;
        assert_eq!(((mark.left() - carets[0].left()) / column).round(), word as f32 - caret);
    }
}

/// Both matches are in one line that is in view, so there is no reason to move it up or down.
#[test]
fn going_along_a_long_line_does_not_move_it_up_or_down() {
    let lines = "\n".repeat(40);
    let (_fake, mut screen) = open(&format!("{lines}one{} one{lines}", " x".repeat(100_000)));
    screen.press("ctrl-f").type_text("one").press("escape");
    let position = screen.place("text").unwrap();
    let delta = ScrollDelta::Lines(point(0.0, -3.0));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    let height = |screen: &mut Screen| boxes(screen).iter().find(|place| place.size.width == px(2.0)).unwrap().top();
    let before = height(&mut screen);
    screen.press("f3");
    assert_eq!(selected(&screen).start, 40 + 3 + 200_000 + 1);
    assert_eq!(height(&mut screen), before);
}

/// The mark of the selected match is always right there, also when a search ends that began before the last edit.
#[test]
fn marks_move_along_with_the_text_that_is_searched() {
    let (_fake, mut screen) = open("x one\nx one\n");
    screen.press("ctrl-f").type_text("one").press("alt-6 escape");
    says(&mut screen, "1 of 2");
    let comment = Keystroke::parse(on_this_system("ctrl-/").leak()).unwrap();
    for ticks in (0..5).cycle().take(40) {
        screen.cx.update(|window, cx| window.dispatch_keystroke(comment.clone(), cx));
        for _ in 0..ticks {
            screen.cx.executor().tick();
            says(&mut screen, "1 of 2");
        }
    }
}

/// The bar has room for its buttons in the smallest window.
#[test]
fn everything_fits_in_a_narrow_window() {
    let (_fake, mut screen) = open(WORDS);
    screen.press("ctrl-r");
    screen.cx.simulate_resize(size(px(480.0), px(400.0)));
    for name in ["Match case", "Next match", "In all files", "Close search", "Replace", "Replace all"] {
        let place = screen.cx.debug_bounds(format!("button:{name}").leak()).unwrap();
        assert!(place.right() <= px(480.0), "{name} is at {place:?}");
    }
    screen.click("button:Close search").type_text("x").shows(&format!("x{WORDS}"));
}

#[test]
fn the_bar_takes_no_room_from_the_text_while_a_panel_has_some() {
    let (_fake, mut screen) = open(WORDS);
    screen.press("alt-6 escape ctrl-r").type_text("(").press("alt-x");
    for (width, height) in [(1000.0, 700.0), (480.0, 400.0)] {
        screen.cx.simulate_resize(size(px(width), px(height)));
        let mut place = |name: &'static str| screen.cx.debug_bounds(name).unwrap();
        let (text, panel, button) = (place("text"), place("lower panel"), place("button:Replace all"));
        assert!(button.bottom() <= text.top() && text.bottom() <= panel.top(), "{button:?} {text:?} {panel:?}");
        assert!(text.size.height >= px(44.0) && panel.bottom() < px(height), "{text:?} {panel:?}");
    }
}

#[test]
fn a_screen_reader_knows_each_field() {
    let (fake, mut screen) = open(WORDS);
    let field = |name: &str, text: &str| ["TextInput", name, text].map(String::from);
    screen.press("ctrl-r").type_text("one").press("tab").type_text("1");
    assert_eq!(screen.fields(), [field("Find", "one"), field("Replace with", "1")]);
    screen.press("escape ctrl-home shift-f6");
    assert_eq!(screen.fields(), [field("New name", "one")]);
    fake.state().repo = Some(Repo::default());
    fake.settle(&mut screen);
    screen.press("escape ctrl-k").type_text("Fix");
    assert_eq!(screen.fields(), [["MultilineTextInput", "Message", "Fix"].map(String::from)]);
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
    screen.press("alt-5");
    assert!(screen.sees("printout") && !screen.sees("find"), "and does not come back with it");
}

#[test]
fn the_output_can_be_read_while_it_is_searched() {
    for width in [480.0, 900.0] {
        let (fake, mut screen) = open("a line\n");
        screen.press("shift-f9");
        fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
        fake.answer_debugging(Ok(Response::Done), &mut screen);
        fake.say(Event::Output { text: "line 1\nline 2\n".into() }, &mut screen);
        screen.wait(100);
        screen.cx.simulate_resize(size(px(width), px(400.0)));
        // As low as it gets.
        let edge = screen.place("edge of the lower panel").unwrap();
        screen.cx.simulate_mouse_down(edge, MouseButton::Left, Modifiers::none());
        for y in [380.0, 390.0] {
            screen.cx.simulate_mouse_move(point(edge.x, px(y)), MouseButton::Left, Modifiers::none());
        }
        screen.cx.simulate_mouse_up(point(edge.x, px(390.0)), MouseButton::Left, Modifiers::none());
        assert_eq!(screen.cx.debug_bounds("lower panel").unwrap().size.height, px(80.0));
        for keys in ["alt-5 ctrl-f l i n e", "shift-enter", "alt-x ("] {
            screen.press(keys);
            let (panel, printout) =
                (screen.cx.debug_bounds("lower panel").unwrap(), screen.cx.debug_bounds("printout").unwrap());
            assert!(printout.size.height >= px(26.0), "{printout:?} after {keys}");
            assert!(printout.bottom() <= panel.bottom() && panel.bottom() < px(400.0), "{printout:?} in {panel:?}");
        }
    }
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
