//! Breakpoints: setting them with the mouse and the keyboard, and that they keep to their lines whatever happens to the text.

use crate::fake::Fake;
use crate::screen::{Screen, empty_folder};
use crate::starting::REFUSED;
use gpui::{Bounds, Modifiers, Pixels, point, px};
use proptest::prelude::*;
use protocol::{DebugRequest, Event, Response};

const CODE: &str = "one\ntwo\nthree\nfour\nfive\n";

fn open(text: &str) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", text), ("b.py", "b\n")]);
    let mut screen = fake.open(&empty_folder("breakpoints"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    (fake, screen)
}

/// The text of each line that has one, from top to bottom.
fn marked(screen: &Screen) -> Vec<String> {
    let mut lines = screen.breakpoints();
    lines.sort();
    lines.dedup();
    let text = screen.text().replace("\r\n", "\n").replace('\r', "\n");
    let all: Vec<_> = text.split('\n').collect();
    lines.iter().map(|line| all[*line as usize].to_owned()).collect()
}

/// The place of the only mark in the text, from its corner.
fn mark(screen: &mut Screen) -> Option<Bounds<Pixels>> {
    let text = screen.cx.debug_bounds("text").unwrap();
    let quads = screen.cx.update(|window, _| window.painted_quads());
    let is_round = |quad: &&gpui::Quad| quad.corner_radii.top_left.as_f32() > 0.0;
    let round = quads.iter().filter(is_round).map(|quad| quad.bounds.map(|side| px(side.as_f32() / 2.0)));
    // GPUI paints a box with round corners in several parts.
    let numbers = Bounds { size: text.size / 2.0, ..text }; // The thumb of the scrollbar, on the right, is round too.
    let whole = round.filter(|bounds| numbers.contains(&bounds.origin)).reduce(|one, other| one.union(&other))?;
    Some(whole - text.origin)
}

/// Clicks on the number of a line.
pub fn click_number(screen: &mut Screen, line: u32) {
    let text = screen.cx.debug_bounds("text").unwrap();
    // A line is 22 pixels high.
    let place = text.origin + point(px(12.0), px(22.0 * line as f32 + 11.0));
    screen.cx.simulate_click(place, Modifiers::none());
}

#[test]
fn a_click_on_the_number_and_the_keys_set_and_remove_one() {
    let (_fake, mut screen) = open(CODE);
    click_number(&mut screen, 1);
    assert_eq!(marked(&screen), ["two"]);
    assert_eq!(screen.caret(), 0, "the caret stays where it is");
    screen.press("down down ctrl-f8");
    assert_eq!(marked(&screen), ["two", "three"]);
    click_number(&mut screen, 2);
    assert_eq!(marked(&screen), ["two"]);
    screen.press("up ctrl-f8");
    assert_eq!(marked(&screen), [""; 0]);
    // Beside the numbers there is text, up to one column away from them. A line starts where the one above it ends.
    let text = screen.cx.debug_bounds("text").unwrap();
    screen.cx.simulate_click(text.origin + point(px(12.0), px(22.0)), Modifiers::none());
    assert_eq!(marked(&screen), ["two"]);
    let column = mark(&mut screen).unwrap().size.width - px(8.0);
    screen.cx.simulate_click(text.origin + point(px(12.0), px(22.0)), Modifiers::none());
    screen.cx.simulate_click(text.origin + point(column * 3.5, px(33.0)), Modifiers::none());
    assert_eq!((marked(&screen), screen.caret()), (vec![], 4));
    // Below the text there are no numbers.
    click_number(&mut screen, 9);
    assert_eq!(marked(&screen), [""; 0]);
    // KDE keeps Ctrl+F8 for itself.
    screen.press("ctrl-home down");
    screen.press_exactly(if cfg!(target_os = "macos") { "cmd-f8" } else { "ctrl-8" });
    assert_eq!(marked(&screen), ["two"]);
}

#[test]
fn a_click_right_after_an_edit_hits_the_line_that_is_there_now() {
    let (_fake, mut screen) = open(CODE);
    let text = screen.cx.debug_bounds("text").unwrap();
    let place = text.origin + point(px(12.0), px(33.0));
    screen.press("enter");
    screen.cx.simulate_click(place, Modifiers::none());
    assert_eq!(marked(&screen), ["one"]);
}

#[test]
fn the_number_stands_on_the_mark() {
    let (_fake, mut screen) = open(CODE);
    assert_eq!(mark(&mut screen), None);
    click_number(&mut screen, 1);
    // One column is before the number, and its margin is 4 pixels. The line above it is 22 pixels high.
    let place = mark(&mut screen).unwrap();
    assert_eq!((place.top(), place.size.height), (px(24.0), px(18.0)));
    assert!((place.size.width - px(8.0) - (place.left() + px(4.0))).abs() < px(0.6), "{place:?}");
    // One that is scrolled out of view is not drawn.
    screen.press("end").type_text(&"\n".repeat(60));
    assert_eq!(mark(&mut screen), None);
}

/// What the user does, on which line, and which breakpoints are left of `one` to `five` with all five marked.
#[test]
fn they_follow_what_the_user_does_to_the_lines() {
    let steps: &[(&str, &[&str])] = &[
        ("enter", &["one", "two", "three", "four", "five"]),
        ("down end enter", &["one", "two", "three", "four", "five"]),
        ("down right enter", &["one", "t", "three", "four", "five"]),
        ("down backspace", &["onetwo", "three", "four", "five"]),
        ("down delete", &["one", "wo", "three", "four", "five"]),
        ("down ctrl-/", &["one", "# two", "three", "four", "five"]),
        ("down ctrl-/ up ctrl-/", &["one", "two", "three", "four", "five"]),
        ("down tab", &["one", "    two", "three", "four", "five"]),
        ("down alt-shift-down", &["one", "three", "two", "four", "five"]),
        ("down alt-shift-up", &["two", "one", "three", "four", "five"]),
        ("down ctrl-d", &["one", "two", "three", "four", "five"]),
        ("down shift-down delete", &["one", "three", "four", "five"]),
        ("end shift-down delete", &["one", "three", "four", "five"]),
        ("down shift-end delete", &["one", "", "three", "four", "five"]),
        ("down shift-down shift-down delete", &["one", "four", "five"]),
        // Undo brings back those that the edit has taken away, also after several steps, or many keys that are one step.
        ("down shift-down delete ctrl-z", &["one", "two", "three", "four", "five"]),
        ("down backspace ctrl-z", &["one", "two", "three", "four", "five"]),
        ("down right right backspace backspace backspace ctrl-z", &["one", "two", "three", "four", "five"]),
        ("ctrl-a x ctrl-z", &["one", "two", "three", "four", "five"]),
        ("down ctrl-y ctrl-y x ctrl-z ctrl-z ctrl-z", &["one", "two", "three", "four", "five"]),
        ("down ctrl-y ctrl-y ctrl-z", &["one", "three", "four", "five"]),
        ("down ctrl-y ctrl-z ctrl-shift-z", &["one", "three", "four", "five"]),
        ("down ctrl-y ctrl-z ctrl-shift-z ctrl-z", &["one", "two", "three", "four", "five"]),
        // But not one that the user has removed since, and one that was set since stays.
        ("down ctrl-y ctrl-f8 ctrl-z", &["one", "two", "four", "five"]),
        ("down ctrl-f8 ctrl-y ctrl-f8 ctrl-f8 ctrl-z", &["one", "three", "four", "five"]),
        ("down down ctrl-f8 up ctrl-y ctrl-f8 ctrl-z", &["one", "two", "three", "four", "five"]),
        ("down shift-end x", &["one", "x", "three", "four", "five"]),
    ];
    for (keys, expected) in steps {
        let (_fake, mut screen) = open(CODE);
        for line in 0..5 {
            click_number(&mut screen, line);
        }
        screen.press(keys);
        assert_eq!(marked(&screen), *expected, "{keys}");
        assert!(
            !keys.ends_with("ctrl-z") || screen.breakpoints().len() == expected.len(),
            "{keys}: one is there twice"
        );
    }
}

/// The text cannot tell which of them is gone, but the place of the edit does.
#[test]
fn of_two_equal_lines_the_deleted_one_loses_its_breakpoint() {
    let steps: &[(&str, u32, &str, &[u32])] = &[
        ("  go()\n  go()\nend", 0, "ctrl-y", &[]),
        ("  go()\n  go()\nend", 1, "ctrl-y", &[0]),
        ("go()\r\ngo()", 1, "ctrl-end ctrl-y", &[]),
        ("go()\ngo()\ngo()\ngo()", 2, "end shift-down delete", &[1]),
        ("go()\ngo()\ngo()\ngo()", 1, "end shift-down delete", &[]),
        ("\n\nend", 0, "ctrl-y", &[]),
        // What is left of the line stands somewhere else.
        ("a\nabc", 1, "end shift-down delete", &[0]),
        ("  go()\n  go()\nend", 0, "right right shift-down delete", &[0]),
        // The line above it was typed over, and its first letter too.
        ("one\ntwo\nthree", 2, "down shift-down shift-right x", &[]),
    ];
    for (text, line, keys, expected) in steps {
        let (_fake, mut screen) = open(text);
        click_number(&mut screen, *line);
        screen.press(keys);
        assert_eq!(screen.breakpoints(), *expected, "{keys} in {text:?} leaves {:?}", screen.text());
    }
}

#[test]
fn a_file_that_is_read_again_keeps_them_at_their_lines() {
    let (fake, mut screen) = open("a\nb\nc()\nd\ne = 1\nf\ng\n");
    for line in [2, 4, 6] {
        click_number(&mut screen, line);
    }
    // Both ends change. Between them, one line comes, one goes, and one is another now.
    fake.write("a.py", Some("A\nb\nnew\n  c()\nd\ne = 2\nG\n"));
    fake.work(&mut screen);
    assert_eq!(marked(&screen), ["  c()", "e = 2"]);
    // The function was moved behind the others.
    fake.write("a.py", Some("1\nb\nd\ne = 2\n2\n  c()\n3\n"));
    fake.work(&mut screen);
    assert_eq!(marked(&screen), ["e = 2", "  c()"]);
}

#[test]
fn they_stay_when_the_tab_is_closed_and_follow_the_file_until_it_is_opened_again() {
    let (fake, mut screen) = open(CODE);
    for line in [1, 3] {
        click_number(&mut screen, line);
    }
    // The text that is not saved goes with the tab.
    screen.press("enter enter ctrl-f4").click("button:Discard");
    fake.work(&mut screen);
    fake.write("a.py", Some("zero\none\ntwo\nthree\nfive\n"));
    fake.work(&mut screen);
    fake.write("a.py", None);
    fake.work(&mut screen);
    fake.write("a.py", Some("zero\none\n2\ntwo\nthree\nfive\n"));
    fake.work(&mut screen);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    assert_eq!(marked(&screen), ["two"]);
    // Now the tab has them, and nobody else.
    screen.press("ctrl-home down down down ctrl-f8 ctrl-f4");
    fake.work(&mut screen);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    assert_eq!(marked(&screen), [""; 0]);
}

#[test]
fn a_new_document_can_have_them_and_keeps_them_when_it_gets_a_place() {
    let (fake, mut screen) = open(CODE);
    click_number(&mut screen, 1);
    screen.press("ctrl-f4");
    fake.work(&mut screen);
    screen.press("shift-escape alt-insert alt-1 escape").type_text("x\ny");
    screen.press("ctrl-f8 ctrl-s");
    let place = crate::fake::path("a.py");
    screen.cx.simulate_new_path_selection(move |_| Some(place.into()));
    fake.work(&mut screen);
    screen.click("button:Choose").click("button:Save mine");
    fake.work(&mut screen);
    assert_eq!(marked(&screen), ["y"], "those of the text that was replaced are gone");
    screen.press("ctrl-f8 ctrl-f4");
    fake.work(&mut screen);
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    assert_eq!(marked(&screen), [""; 0], "and do not come back");
}

/// Until the text of the new document is there, the file keeps its own.
#[test]
fn a_file_whose_text_is_not_replaced_keeps_them() {
    for answer in ["Cancel", "Use theirs", "Discard"] {
        let (fake, mut screen) = open(CODE);
        click_number(&mut screen, 1);
        screen.press("ctrl-f4");
        fake.work(&mut screen);
        screen.press("shift-escape alt-insert alt-1 escape").type_text("x").press("ctrl-s");
        screen.cx.simulate_new_path_selection(|_| Some(crate::fake::path("a.py").into()));
        fake.work(&mut screen);
        if answer == "Discard" {
            screen.press("ctrl-f8 ctrl-f4").click("button:Discard");
        } else {
            screen.click("button:Choose").click(&format!("button:{answer}"));
        }
        fake.work(&mut screen);
        if answer != "Use theirs" {
            screen.double_click("tree:a.py");
            fake.work(&mut screen);
        }
        assert_eq!(marked(&screen), ["two"], "{answer}");
    }
}

/// Until then, the program runs with the file as it was.
#[test]
fn the_debugger_hears_of_a_new_document_when_it_has_replaced_the_file() {
    for answer in ["Discard", "Save mine", "Use theirs"] {
        let (fake, mut screen) = open(CODE);
        screen.press("shift-f9");
        fake.say(Event::DebugStarted { pid: Some(7) }, &mut screen);
        fake.answer_debugging(Ok(Response::Done), &mut screen);
        screen.press("alt-insert").type_text("x").press("ctrl-s");
        screen.cx.simulate_new_path_selection(|_| Some(crate::fake::path("b.py").into()));
        fake.work(&mut screen);
        screen.press("ctrl-f8");
        // This is about the file, which can have had breakpoints of its own.
        fake.say(Event::Breakpoints { path: crate::fake::path("b.py"), lines: vec![None] }, &mut screen);
        assert!(!screen.sees(REFUSED));
        if answer == "Discard" {
            screen.press("ctrl-f4").click("button:Discard");
        } else {
            assert_eq!(fake.debugging(), []);
            screen.click("button:Choose").click(&format!("button:{answer}"));
        }
        fake.work(&mut screen);
        let sent = DebugRequest::Breakpoints { path: crate::fake::path("b.py"), lines: vec![0] };
        assert_eq!(fake.debugging(), if answer == "Discard" { vec![] } else { vec![sent] }, "{answer}");
    }
}

/// What to do, at which line, with which other line, and how often.
type Step = (u8, usize, usize, usize);

/// Lines that nobody can mistake for each other, some of them with a breakpoint. Then edits at random places.
fn story() -> impl Strategy<Value = (Vec<bool>, &'static str, Vec<Step>)> {
    let ending = prop::sample::select(vec!["\n", "\r\n", "\r"]);
    let steps = prop::collection::vec((0..8u8, any::<usize>(), any::<usize>(), 0..4usize), 1..12);
    (prop::collection::vec(any::<bool>(), 1..12), ending, steps)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// As long as a line keeps its letters, whatever else happens, it keeps its breakpoint, and no other line gets it.
    #[test]
    fn they_keep_to_their_lines((marks, ending, steps) in story()) {
        let line = |(index, _): (usize, &bool)| format!("  line{index}.");
        let text = marks.iter().enumerate().map(line).collect::<Vec<_>>().join(ending);
        let (fake, mut screen) = open(&text);
        let expected: Vec<_> =
            marks.iter().enumerate().filter(|(_, is_marked)| **is_marked).map(|(index, _)| format!("line{index}.")).collect();
        for (index, _) in marks.iter().enumerate().filter(|(_, is_marked)| **is_marked) {
            click_number(&mut screen, index as u32);
        }
        for (step, place, other, count) in steps {
            // Only places between two lines, or before the first letter, so that no line is cut.
            let text = screen.text();
            let mut lines: Vec<_> = text.split(ending).map(String::from).collect();
            let place = place % lines.len();
            let other = other % lines.len();
            let new = |number: usize| format!("new{number}");
            match step {
                // Another program writes the file.
                0 => lines.splice(place..place, (0..count).map(new)).for_each(drop),
                1 => {
                    let moved = lines.remove(place);
                    lines.insert(other.min(lines.len()), moved);
                }
                2 => {
                    lines[place] = format!("{}{}", " ".repeat(count), lines[place].trim_start());
                    lines[other].push('x');
                    lines.push(new(count));
                }
                3 => {
                    lines.insert(0, new(count));
                    lines.push(new(count));
                }
                // The user edits it.
                _ => {
                    let row = screen.cx.debug_bounds("text").unwrap().origin + point(px(60.0), px(22.0 * place as f32 + 11.0));
                    screen.cx.simulate_click(row, Modifiers::none());
                    let keys = ["home enter", "end enter", "alt-shift-up", "alt-shift-down ctrl-d ctrl-z"];
                    screen.press(keys[usize::from(step) - 4]);
                    if count == 0 {
                        screen.press("ctrl-z");
                    }
                    screen.press("ctrl-s");
                    fake.work(&mut screen);
                    continue;
                }
            }
            fake.write("a.py", Some(&lines.join(ending)));
            fake.work(&mut screen);
        }
        let all = marked(&screen);
        let mut found: Vec<_> = all.iter().map(|line| line.trim().trim_end_matches('x').to_owned()).collect();
        found.sort_by_key(|line| line.trim_matches(|letter: char| !letter.is_ascii_digit()).parse::<usize>().ok());
        prop_assert_eq!(found, expected, "{:?}", screen.text());
    }
}
