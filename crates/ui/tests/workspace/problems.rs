//! What tools find in the code: the wavy lines, the panel below the text, and the way from one problem to the next.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Hsla, Modifiers, MouseButton, OperatingSystem, Pixels, point, px, size};
use proptest::prelude::*;
use protocol::{Diagnostic, Event, Severity, ToolState};
use text::Point;

/// Opens a window with one file in front.
fn open(files: &[(&str, &str)]) -> (Fake, Screen) {
    let fake = Fake::with_files(files);
    let mut screen = fake.open(&empty_folder("problems"));
    screen.double_click(&format!("tree:{}", files[0].0));
    fake.work(&mut screen);
    (fake, screen)
}

/// A problem in one line, from one column to another. Its message is `message`, and `severity` decides how bad it is.
fn problem(severity: Severity, line: u32, columns: (u32, u32), message: &str) -> Diagnostic {
    let place = |utf16| Point { line, utf16 };
    let (start, end) = (place(columns.0), place(columns.1));
    Diagnostic { start, end, severity, message: message.into(), source: "ty".into(), code: None }
}

pub fn error(line: u32, columns: (u32, u32), message: &str) -> Diagnostic {
    problem(Severity::Error, line, columns, message)
}

pub fn report(fake: &Fake, screen: &mut Screen, tool: &str, file: &str, items: Vec<Diagnostic>) {
    // Which text it is about matters only for what an empty list says. `tools.rs` tests that.
    fake.say(
        Event::Diagnostics { unchecked_types: None, tool: tool.into(), path: path(file), version: None, items },
        screen,
    );
}

/// The wavy lines, each with its line, its first column and its width in columns.
pub fn waves(screen: &mut Screen) -> Vec<(i32, i32, i32)> {
    let area = screen.cx.debug_bounds("text").unwrap();
    screen.cx.update(|window, _| {
        let scale = window.scale_factor();
        let mut waves = Vec::new();
        for line in window.painted_underlines() {
            // Four columns belong to the line number: it has one digit.
            let x = line.bounds.origin.x.as_f32() / scale - f32::from(area.left()) - 4.0 * 7.8;
            let y = line.bounds.origin.y.as_f32() / scale - f32::from(area.top());
            let width = line.bounds.size.width.as_f32() / scale;
            waves.push(((y / 22.0) as i32, (x / 7.8).round() as i32, (width / 7.8).round() as i32));
        }
        waves.sort();
        waves
    })
}

#[test]
fn each_problem_has_a_wavy_line_under_its_text() {
    let (fake, mut screen) = open(&[("a", "one two\nthree\n\nfour")]);
    let across = Diagnostic { end: Point { line: 1, utf16: 2 }, ..error(0, (4, 0), "two lines") };
    let items = vec![across, error(2, (0, 0), "missing"), error(3, (4, 4), "missing"), error(3, (1, 3), "in four")];
    report(&fake, &mut screen, "ty", "a", items);
    // Where something is missing, there is no text. It is one column wide then.
    assert_eq!(waves(&mut screen), [(0, 4, 3), (1, 0, 2), (2, 0, 1), (3, 1, 2), (3, 4, 1)]);
    report(&fake, &mut screen, "ty", "a", vec![]);
    assert!(waves(&mut screen).is_empty());
}

#[test]
fn an_error_looks_worse_than_a_warning_and_a_warning_worse_than_a_hint() {
    let (fake, mut screen) = open(&[("a", "abcdef")]);
    let severities = [Severity::Error, Severity::Warning, Severity::Info, Severity::Hint];
    let items = severities.into_iter().zip(0..).map(|(severity, at)| problem(severity, 0, (at, at + 1), "x")).collect();
    report(&fake, &mut screen, "ty", "a", items);
    let mut waves = screen.cx.update(|window, _| window.painted_underlines());
    waves.sort_by(|a, b| a.bounds.origin.x.as_f32().total_cmp(&b.bounds.origin.x.as_f32()));
    let [error, warning, info, hint]: [Hsla; 4] =
        waves.iter().map(|wave| wave.color).collect::<Vec<_>>().try_into().unwrap();
    assert!(error.s > warning.s * 0.5 && error != warning && warning != info && info == hint);
    assert!(waves.iter().all(|wave| wave.wavy == true.into()));
    screen.press("alt-6");
    for name in ["Error", "Warning", "Info"] {
        assert!(screen.sees(&format!("problem:{name}:x:ty:a:1")), "{name}");
    }
    // Nobody has to do anything about a hint, so it is told only at its place.
    assert!(screen.sees("problems:3") && !screen.sees("problem:Hint:x:ty:a:1"));
    rest_on(&mut screen, 0, 3);
    assert!(screen.sees("message at its place:x"));
}

/// The tool knows an older text, and the user types on.
#[test]
fn a_problem_moves_with_its_text() {
    let (fake, mut screen) = open(&[("a", "one\ntwo\nsix")]);
    report(&fake, &mut screen, "ty", "a", vec![error(1, (0, 3), "bad")]);
    screen.press("alt-6 escape enter").type_text("12");
    assert!(screen.sees("problem:Error:bad:ty:a:3") && waves(&mut screen) == [(2, 0, 3)]);
    // In front of it, inside it, and behind it.
    screen.press("down home").type_text("ab").press("right").type_text("c").press("end").type_text("d");
    assert_eq!((screen.text().as_str(), waves(&mut screen)), ("\n12one\nabtcwod\nsix", vec![(2, 2, 4)]));
}

/// The tool looks at the new text and says what is wrong there. So nothing that was wrong in the old text comes back.
#[test]
fn a_problem_goes_with_its_text_until_the_tool_reports_again() {
    let deletions: [(&str, &str); 5] = [
        ("the whole text", "ctrl-a backspace"),
        ("letter by letter", "ctrl-end backspace backspace backspace"),
        ("one letter less, and typed over", "ctrl-end backspace shift-home x"),
        ("typed over", "ctrl-a x y z"),
        ("typed over a part", "ctrl-end shift-home x y"),
    ];
    for (what, keys) in deletions {
        let (fake, mut screen) = open(&[("a", "one\n two")]);
        report(&fake, &mut screen, "ty", "a", vec![error(1, (1, 4), "bad")]);
        screen.press("alt-6 escape").press(keys);
        assert!(waves(&mut screen).is_empty() && screen.sees("problems:0"), "{what}");
        screen.press("ctrl-z ctrl-z").shows("one\n two");
        assert!(waves(&mut screen).is_empty(), "{what}");
        report(&fake, &mut screen, "ty", "a", vec![error(1, (1, 4), "bad")]);
        assert!(waves(&mut screen) == [(1, 1, 3)] && screen.sees("problem:Error:bad:ty:a:2"), "{what}");
    }
}

/// What was typed over a part of a problem is not part of it.
#[test]
fn a_problem_of_which_a_part_is_typed_over_keeps_the_rest() {
    let (fake, mut screen) = open(&[("a", "ab cd\nab cd")]);
    report(&fake, &mut screen, "ty", "a", vec![error(1, (1, 4), "b c")]);
    // The same is typed in both lines, so there is also an edit before that of the problem.
    screen.press("ctrl-home ctrl ctrl-down shift-right shift-right").type_text("xyz").shows("xyz cd\nxyz cd");
    assert_eq!(waves(&mut screen), [(1, 3, 2)]);
    screen.press("end shift-left shift-left").type_text("pq").shows("xyz pq\nxyz pq");
    assert_eq!(waves(&mut screen), [(1, 3, 1)]);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 40, failure_persistence: None, ..ProptestConfig::default() })]

    /// Each problem is about one word, and no edit types a word. So wherever such a word is, its problem must be, or be gone.
    #[test]
    fn a_problem_is_never_shown_in_a_wrong_line(
        keys in prop::collection::vec(
            prop::sample::select(vec![
                "x", "enter", "backspace", "delete", "down", "ctrl-right", "shift-down", "shift-ctrl-right", "home",
                "ctrl-a", "ctrl-x", "ctrl-z", "ctrl-z", "ctrl-shift-z", "ctrl ctrl-down",
            ]),
            1..40,
        ),
    ) {
        let words = ["one", "two", "three", "four", "five"];
        let (fake, mut screen) = open(&[("a", " one a\ntwo b\n\nc three\n four\nfive")]);
        let at = [(0, 1), (1, 0), (3, 2), (4, 1), (5, 0)];
        let problems = words.iter().zip(at);
        let problems = problems.map(|(word, (line, start))| error(line, (start, start + word.len() as u32), word));
        report(&fake, &mut screen, "ty", "a", problems.collect());
        screen.press("alt-6 escape");
        for key in &keys {
            screen.press(key);
            let text = screen.text();
            for word in words {
                let Some(place) = text.find(word).filter(|_| text.matches(word).count() == 1) else { continue };
                let line = text[..place].matches('\n').count() + 1;
                for other in (1..=text.matches('\n').count() + 1).filter(|other| *other != line) {
                    prop_assert!(
                        !screen.sees(&format!("problem:Error:{word}:ty:a:{other}")),
                        "{word} is in line {line} and not in {other} of {text:?}, after {key}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_place_that_the_text_does_not_have_is_not_shown() {
    let (fake, mut screen) = open(&[("a", "😀\nx"), ("b", "")]);
    let too_long = Diagnostic { end: Point { line: 9, utf16: 0 }, ..error(1, (0, 0), "to the end") };
    let items =
        vec![error(7, (0, 1), "below"), error(0, (1, 2), "half an emoji"), too_long, error(0, (5, 9), "behind")];
    report(&fake, &mut screen, "ty", "a", items);
    screen.press("alt-6");
    assert!(screen.sees("problems:2") && screen.sees("problem:Error:to the end:ty:a:2"));
    assert_eq!(waves(&mut screen), [(0, 2, 1), (1, 0, 1)]);
}

/// There is one list for each tool and file.
#[test]
fn two_tools_report_on_one_file() {
    let (fake, mut screen) = open(&[("a", "one\ntwo"), ("b", "")]);
    report(&fake, &mut screen, "ty", "a", vec![error(1, (0, 3), "from ty")]);
    screen.press("alt-6 escape enter"); // The place of the first one is no longer what ty said.
    report(&fake, &mut screen, "ruff", "a", vec![error(0, (0, 0), "from ruff")]);
    report(&fake, &mut screen, "ty", "b", vec![error(4, (0, 0), "elsewhere")]);
    let all = ["problem:Error:from ty:ty:a:3", "problem:Error:from ruff:ty:a:1", "problem:Error:elsewhere:ty:b:5"];
    assert!(all.iter().all(|problem| screen.sees(problem)));
    report(&fake, &mut screen, "ruff", "a", vec![]);
    assert!(screen.sees(all[0]) && !screen.sees(all[1]) && screen.sees(all[2]) && screen.sees("problems:2"));
}

/// Each tool can stop, start and find something at any time, and says nothing about the other. The window must not either.
#[test]
fn what_one_tool_says_never_changes_the_problems_of_the_other() {
    let from = |source: &str, code: &str| Diagnostic {
        source: source.into(),
        code: Some(code.into()),
        ..error(0, (0, 3), "x")
    };
    let of_ty = ("ty", from("ty", "invalid-assignment"), "problem:Error:x:ty invalid-assignment:a:1");
    let of_ruff = ("ruff", from("Ruff", "F401"), "problem:Error:x:Ruff F401:a:1");
    for [(one, found_by_one, row_of_one), (other, found_by_other, row_of_other)] in
        [[of_ty.clone(), of_ruff.clone()], [of_ruff, of_ty]]
    {
        let (fake, mut screen) = open(&[("a", "one")]);
        screen.press("alt-6");
        report(&fake, &mut screen, one, "a", vec![found_by_one]);
        assert!(screen.sees(row_of_one) && screen.sees("problems:1"));
        report(&fake, &mut screen, other, "a", vec![found_by_other.clone()]);
        assert!(screen.sees(row_of_one) && screen.sees(row_of_other) && screen.sees("problems:2"));
        // The first one stops, which takes its problems away.
        report(&fake, &mut screen, one, "a", vec![]);
        fake.say(Event::Tool { name: one.into(), state: ToolState::Stopped { last_error: "x".into() } }, &mut screen);
        assert!(!screen.sees(row_of_one) && screen.sees(row_of_other) && screen.sees("problems:1"));
        report(&fake, &mut screen, other, "a", vec![found_by_other.clone(), found_by_other]);
        assert!(screen.sees("problems:2") && waves(&mut screen).len() == 2);
    }
}

/// With its name the user can look a rule up, or switch it off.
#[test]
fn the_name_of_the_rule_is_in_the_list_and_at_its_place() {
    let (fake, mut screen) = open(&[("a", "one two")]);
    let unused = Diagnostic { source: "Ruff".into(), code: Some("F401".into()), ..error(0, (0, 3), "first") };
    report(&fake, &mut screen, "ruff", "a", vec![unused, error(0, (4, 7), "second")]);
    screen.press("alt-6");
    assert!(screen.sees("problem:Error:first:Ruff F401:a:1") && screen.sees("problem:Error:second:ty:a:1"));
    screen.press("escape");
    rest_on(&mut screen, 0, 1);
    assert!(screen.sees("found by:Ruff F401") && !screen.sees("found by:ty"));
    rest_on(&mut screen, 0, 5);
    assert!(screen.sees("found by:ty") && !screen.sees("found by:Ruff F401"));
}

#[test]
fn problems_at_one_place_keep_their_order() {
    let (fake, mut screen) = open(&[("a", "one")]);
    screen.press("alt-6");
    let from = |source: &str, severity| Diagnostic { source: source.into(), ..problem(severity, 0, (0, 3), "x") };
    let (first, second, third) = (from("b", Severity::Error), from("c", Severity::Error), from("a", Severity::Warning));
    let rows = ["problem:Error:x:b:a:1", "problem:Error:x:c:a:1", "problem:Warning:x:a:a:1"];
    // The tool that reported last is another one each time.
    for (tool, items) in [("c", vec![second]), ("a", vec![third]), ("b", vec![first])] {
        report(&fake, &mut screen, tool, "a", items);
    }
    let tops = rows.map(|row| screen.cx.debug_bounds(row).unwrap().top());
    assert!(tops.is_sorted(), "{tops:?}");
}

#[test]
fn a_file_that_is_opened_shows_the_problems_that_are_known() {
    let (fake, mut screen) = open(&[("a", ""), ("b", "1\n2\n3")]);
    report(&fake, &mut screen, "ty", "b", vec![error(2, (0, 1), "later"), error(1, (0, 1), "first")]);
    screen.press("alt-6 down enter");
    fake.work(&mut screen);
    assert_eq!(waves(&mut screen), [(1, 0, 1), (2, 0, 1)]);
    screen.type_text("!").shows("1\n2\n!3");
}

/// The lines are in the order of the files and of the text, whatever the order in which they came.
#[test]
fn the_keyboard_and_the_mouse_choose_a_problem_and_go_there() {
    let (fake, mut screen) = open(&[("a", "1\n2\n3"), ("b", "1\n2")]);
    report(&fake, &mut screen, "ty", "b", vec![error(1, (0, 1), "b2")]);
    report(&fake, &mut screen, "ty", "a", vec![error(2, (0, 1), "a3"), error(0, (0, 1), "a1"), error(1, (0, 1), "a2")]);
    screen.press("alt-6 down");
    assert!(screen.sees("keyboard:a2") && screen.sees("message:a1"));
    screen.press("enter");
    assert!(screen.sees("message:a2"));
    screen.type_text("!").shows("1\n!2\n3");
    screen.press("alt-6 down enter").type_text("!").shows("1\n!2\n!3");
    screen.press("alt-6 up up up enter").type_text("!").shows("!1\n!2\n!3");
    screen.press("alt-6 down down down down down enter");
    fake.work(&mut screen);
    screen.type_text("!").shows("1\n!2");
    screen.click("problem:Error:a2:ty:a:2").type_text("?").shows("!1\n!?2\n!3");
    // The keyboard goes on from the line that was clicked.
    screen.press("alt-6 down enter").type_text("?").shows("!1\n!?2\n!?3");
}

/// The key deletes the first line, and the click comes before the window is drawn again.
#[test]
fn a_click_opens_the_problem_that_the_user_saw() {
    let (fake, mut screen) = open(&[("a", "1\n2\n3")]);
    let items = vec![error(0, (0, 1), "a1"), error(1, (0, 1), "a2"), error(2, (0, 1), "a3")];
    report(&fake, &mut screen, "ty", "a", items);
    screen.press("alt-6 escape ctrl-home shift-down");
    screen.press_and_click("delete", "problem:Error:a2:ty:a:2");
    screen.type_text("!").shows("!2\n3").press("alt-6");
    assert!(screen.sees("keyboard:a2"));
}

/// Language servers often send the same list again, and then the panel stays as it was drawn.
#[test]
fn a_click_opens_a_problem_that_was_reported_again() {
    let (fake, mut screen) = open(&[("a", "1\n2"), ("b", "1\n2")]);
    screen.press("alt-6");
    for _ in 0..2 {
        // Only the file tells the two apart.
        for name in ["a", "b"] {
            report(&fake, &mut screen, "ty", name, vec![error(1, (0, 1), "twice")]);
        }
    }
    screen.click("problem:Error:twice:ty:b:2");
    fake.work(&mut screen);
    assert!(screen.sees("front:b"));
    screen.type_text("!").shows("1\n!2");
}

/// Of two problems that look the same, the last one is clicked.
#[test]
fn a_click_chooses_its_own_line_of_two_that_are_the_same() {
    let (fake, mut screen) = open(&[("a", "1\n2")]);
    let twice = error(0, (0, 1), "twice");
    report(&fake, &mut screen, "ty", "a", vec![twice.clone(), twice, error(1, (0, 1), "last")]);
    screen.press("alt-6").click("problem:Error:twice:ty:a:1").press("alt-6 down");
    assert!(screen.sees("keyboard:last"));
}

/// The tool reports again while the button is down, and another problem is under the mouse.
#[test]
fn a_click_that_began_on_another_problem_does_nothing() {
    let (fake, mut screen) = open(&[("a", "1\n2\n3")]);
    let [first, second, third] = [0, 1, 2].map(|line| error(line, (0, 1), &format!("a{}", line + 1)));
    let shown = "problem:Error:a2:ty:a:2";
    screen.press("alt-6");
    for (news, text) in [
        (vec![first, second.clone()], "1\n2\n!3"),
        (vec![Diagnostic { source: "Ruff".into(), ..second.clone() }], "1\n2\n!!3"),
        (vec![Diagnostic { start: third.start, ..second.clone() }], "1\n2\n!!!3"),
        (vec![Diagnostic { start: Point { utf16: 1, ..second.start }, ..second.clone() }], "1\n2\n!!!!3"),
        (vec![second.clone(), third], "1\n!2\n!!!!3"),
    ] {
        report(&fake, &mut screen, "ty", "a", vec![second.clone()]);
        screen.press("escape ctrl-end home");
        screen.click_during(shown, |screen| report(&fake, screen, "ty", "a", news));
        screen.press("escape").type_text("!").shows(text); // The list may have the keyboard.
        screen.press("alt-6");
    }
}

#[test]
fn a_problem_that_is_solved_makes_room_for_the_next() {
    let (fake, mut screen) = open(&[("a", "1\n2\n3")]);
    report(&fake, &mut screen, "ty", "a", (0..3).map(|line| error(line, (0, 1), "x")).collect());
    screen.press("alt-6 down down enter");
    report(&fake, &mut screen, "ty", "a", (0..2).map(|line| error(line, (0, 1), "x")).collect());
    screen.press("alt-6 enter").type_text("!").shows("1\n!2\n3");
    report(&fake, &mut screen, "ty", "a", vec![]);
    screen.press("alt-6 up down enter escape").type_text("?").shows("1\n!?2\n3");
}

#[test]
fn f2_goes_around_the_problems_of_the_file() {
    let (fake, mut screen) = open(&[("a", "one two\nthree"), ("b", "")]);
    screen.press("f2 shift-f2").type_text("!").shows("!one two\nthree");
    screen.press("backspace");
    report(&fake, &mut screen, "ty", "a", vec![error(1, (2, 3), "third"), error(0, (4, 7), "second")]);
    report(&fake, &mut screen, "ruff", "a", vec![error(0, (1, 2), "first")]);
    report(&fake, &mut screen, "ty", "b", vec![error(0, (0, 0), "other file")]);
    for (keys, caret) in [
        ("f2", "caret:1:2"),
        ("f2", "caret:1:5"),
        ("f2", "caret:2:3"),
        ("f2", "caret:1:2"),
        ("shift-f2", "caret:2:3"),
        ("shift-f2", "caret:1:5"),
        ("right f2", "caret:2:3"),
        ("right shift-f2", "caret:2:3"),
    ] {
        screen.press(keys);
        assert!(screen.sees(caret), "{keys} goes to {caret}");
    }
    screen.press("alt-1 f2").type_text("!").shows("o!ne two\nthree");
}

/// A warning in every other line must not stand between the user and the error that stops the program.
#[test]
fn f2_stops_only_at_the_worst_problems() {
    let (fake, mut screen) = open(&[("a", "abcdefgh")]);
    let severities = [Severity::Hint, Severity::Info, Severity::Warning, Severity::Error];
    let mut items: Vec<_> = severities
        .into_iter()
        .zip(0..)
        .flat_map(|(severity, at)| [at, at + 4].map(|at| problem(severity, 0, (at, at + 1), "x")))
        .collect();
    for carets in
        [["caret:1:4", "caret:1:8"], ["caret:1:3", "caret:1:7"], ["caret:1:2", "caret:1:6"], ["caret:1:1", "caret:1:5"]]
    {
        report(&fake, &mut screen, "ty", "a", items.clone());
        screen.press("end");
        for caret in [carets[0], carets[1], carets[0]] {
            screen.press("f2");
            assert!(screen.sees(caret), "{caret}");
        }
        items.truncate(items.len() - 2);
    }
}

/// The middle of a column in the text. Four columns belong to the line number.
fn at(screen: &mut Screen, line: u32, column: u32) -> gpui::Point<Pixels> {
    let area = screen.cx.debug_bounds("text").unwrap();
    area.origin + point(px(7.8) * (column as f32 + 4.5), px(22.0) * (line as f32 + 0.5))
}

pub fn rest_on(screen: &mut Screen, line: u32, column: u32) {
    let place = at(screen, line, column);
    screen.cx.simulate_mouse_move(place, None, Modifiers::none());
    screen.wait(600);
}

const FIRST: &str = "message at its place:first";
const SECOND: &str = "message at its place:second";

#[test]
fn the_mouse_rests_on_a_problem_and_its_message_appears() {
    let (fake, mut screen) = open(&[("a", "one two\nthree")]);
    let items = vec![error(0, (0, 5), "first"), error(0, (4, 7), "second"), error(1, (0, 2), "other line")];
    report(&fake, &mut screen, "ty", "a", items);
    let place = at(&mut screen, 0, 1);
    screen.cx.simulate_mouse_move(place, None, Modifiers::none());
    screen.wait(400);
    assert!(!screen.sees(FIRST), "a mouse that only passes by shows nothing");
    screen.wait(200);
    assert!(screen.sees(FIRST) && !screen.sees("message at its place:other line"));
    // Beside a problem there is nothing to say.
    for (line, column) in [(0, 9), (1, 3)] {
        rest_on(&mut screen, line, column);
        assert!(!screen.sees(FIRST) && !screen.sees(SECOND), "{line}:{column}");
    }
    // The first one ends in the middle of the second one.
    rest_on(&mut screen, 0, 4);
    assert!(screen.sees(FIRST) && screen.sees(SECOND));
    rest_on(&mut screen, 0, 6);
    assert!(!screen.sees(FIRST) && screen.sees(SECOND));
    // The text below still gets the clicks.
    let place = at(&mut screen, 0, 6);
    screen.cx.simulate_click(place, Modifiers::none());
    screen.type_text("!").shows("one tw!o\nthree");
}

/// The start of the line is then behind the line numbers and the list of files, as far as places go.
#[test]
fn a_problem_that_is_scrolled_out_of_sight_says_nothing() {
    let (fake, mut screen) = open(&[("a", &"word ".repeat(1000))]);
    report(&fake, &mut screen, "ty", "a", vec![error(0, (0, 4990), "first")]);
    screen.press("end left");
    let text = screen.cx.debug_bounds("text").unwrap();
    for (x, is_seen) in [(-20.0, false), (10.0, false), (60.0, true)] {
        let place = text.origin + point(px(x), px(11.0));
        screen.cx.simulate_mouse_move(place, None, Modifiers::none());
        screen.wait(600);
        assert_eq!(screen.sees(FIRST), is_seen, "{x}");
    }
}

#[test]
fn a_key_shows_the_messages_at_the_caret() {
    let (fake, mut screen) = open(&[("a", "one two\nthree")]);
    report(&fake, &mut screen, "ty", "a", vec![error(0, (0, 3), "first"), error(0, (3, 7), "second")]);
    screen.press("ctrl-f1");
    assert!(screen.sees(FIRST) && !screen.sees(SECOND));
    screen.press("right");
    assert!(!screen.sees(FIRST), "it goes when the caret does");
    screen.press("right right ctrl-f1");
    assert!(screen.sees(FIRST) && screen.sees(SECOND), "the caret touches both");
    screen.press("escape").type_text("!").shows("one! two\nthree");
    assert!(!screen.sees(FIRST));
    screen.press("ctrl-f1 enter").shows("one!\n two\nthree");
    screen.press("ctrl-end ctrl-f1");
    assert!(screen.sees("note:There is no problem here."));
}

/// Compilers write several lines. The last one often says what to do.
#[test]
fn a_long_message_is_shown_in_full() {
    let (fake, mut screen) = open(&[("a", "one two")]);
    let message = format!("first line\n{}\nlast line", "a long line ".repeat(20));
    report(&fake, &mut screen, "ty", "a", vec![error(0, (0, 3), &message), error(0, (4, 7), "short")]);
    let shown = format!("message at its place:{message}");
    let lines = |screen: &mut Screen, name: &str| {
        let bounds = screen.cx.debug_bounds(name.to_owned().leak()).unwrap();
        (f32::from(bounds.size.height) / 13.0 / 1.3) as i32
    };
    rest_on(&mut screen, 0, 1);
    assert!(lines(&mut screen, &shown) > 5, "at the mouse");
    screen.press("ctrl-f1");
    assert!(lines(&mut screen, &shown) > 5, "at the caret");
    screen.press("escape alt-6");
    let long = lines(&mut screen, &format!("problem:Error:{message}:ty:a:1"));
    assert!(long > 3 && lines(&mut screen, "problem:Error:short:ty:a:1") <= 2, "in the panel, {long} lines");
}

/// Some tools write pages. The rest can be scrolled to.
#[test]
fn a_very_long_message_leaves_half_of_the_window_free() {
    let (fake, mut screen) = open(&[("a", "one")]);
    report(&fake, &mut screen, "ty", "a", vec![error(0, (0, 3), &"line\n".repeat(200))]);
    rest_on(&mut screen, 0, 1);
    assert_eq!(screen.cx.debug_bounds("popup").unwrap().size.height, px(300.0));
}

/// While the user looks through the panel, tools go on reporting.
#[test]
fn the_panel_stays_where_it_is_when_a_problem_goes() {
    let (fake, mut screen) = open(&[("a", &"x\n".repeat(50))]);
    let problems = |count| (0..count).map(|line| error(line, (0, 1), &format!("number {line}"))).collect();
    report(&fake, &mut screen, "ty", "a", problems(50));
    screen.press("alt-6").press(&"down ".repeat(30));
    let place = screen.place("message:number 29");
    assert!(place.is_some() && !screen.sees("message:number 1"));
    report(&fake, &mut screen, "ty", "a", problems(49));
    assert_eq!(screen.place("message:number 29"), place);
}

/// What follows the place is in view too.
#[test]
fn a_jump_far_away_shows_what_is_around_the_place() {
    let text = "x\n".repeat(500);
    let (fake, mut screen) = open(&[("a", &text)]);
    report(&fake, &mut screen, "ty", "a", (240..260).map(|line| error(line, (0, 1), "x")).collect());
    screen.press("f2");
    assert_eq!(waves_in_view(&mut screen), 6..=21, "the first problem is the seventh line in view");
    screen.press("f2");
    assert_eq!(waves_in_view(&mut screen), 6..=21, "the next one was in view already");
}

/// The lines in view that have a problem, counted from the upper end.
fn waves_in_view(screen: &mut Screen) -> std::ops::RangeInclusive<i32> {
    let waves = waves(screen);
    waves[0].0..=waves[waves.len() - 1].0
}

#[test]
fn the_panel_opens_and_closes_like_the_files() {
    let (_, mut screen) = open(&[("a", "a")]);
    assert!(!screen.sees("lower panel"));
    screen.press("alt-6");
    assert!(screen.sees("lower panel") && screen.sees("problems:0"));
    screen.type_text("1").shows("a").press("escape").type_text("1").shows("1a");
    assert!(screen.sees("lower panel"));
    screen.press("alt-6 shift-escape").type_text("2").shows("12a");
    assert!(!screen.sees("lower panel"));
    screen.click("button:Problems").type_text("3").shows("12a").click("button:Problems").type_text("3").shows("123a");
    assert!(!screen.sees("lower panel"));
}

#[test]
fn without_a_folder_there_is_no_panel() {
    let mut screen = Screen::empty(Fake::default().connect(), &empty_folder("problems"));
    screen.press("alt-6");
    assert!(!screen.sees("lower panel") && !screen.sees("button:Problems"));
}

#[test]
fn the_shortcuts_on_a_mac() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = Screen::on(OperatingSystem::Mac, fake.connect(), &empty_folder("problems"));
    screen.open_folder(crate::fake::FOLDER);
    screen.cx.simulate_keystrokes("escape cmd-6");
    assert!(screen.sees("lower panel"));
    fake.work(&mut screen);
    screen.double_click("tree:a");
    fake.work(&mut screen);
    screen.cx.simulate_keystrokes("cmd-f1");
    assert!(screen.sees("note:There is no problem here."));
}

fn height(screen: &mut Screen) -> Pixels {
    screen.cx.debug_bounds("lower panel").unwrap().size.height
}

/// The window is 600 high, and the status bar 30. The text and the bars keep 192.
#[test]
fn the_edge_can_be_dragged_within_limits() {
    let (_, mut screen) = open(&[("a", "a")]);
    screen.press("alt-6 escape");
    assert_eq!(height(&mut screen), px(220.0));
    for (mouse, expected) in [(270.0, 300.0), (1.0, 408.0), (599.0, 80.0), (370.0, 200.0)] {
        let start = screen.place("edge of the lower panel").unwrap();
        screen.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        for y in [f32::from(start.y) + 5.0, mouse] {
            screen.cx.simulate_mouse_move(point(start.x, px(y)), MouseButton::Left, Modifiers::none());
        }
        screen.cx.simulate_mouse_up(point(start.x, px(mouse)), MouseButton::Left, Modifiers::none());
        assert_eq!(height(&mut screen), px(expected), "dragged to {mouse}");
    }
    screen.type_text("1").shows("1a");
    screen.cx.simulate_resize(size(px(400.0), px(300.0)));
    assert_eq!(height(&mut screen), px(108.0));
    screen.cx.simulate_resize(size(px(400.0), px(600.0)));
    assert_eq!(height(&mut screen), px(200.0), "a small window only borrows from it");
}

/// The tools of the old backend are gone, and nobody will ever say that their problems are solved.
#[test]
fn a_new_backend_finds_the_problems_anew() {
    let (fake, mut screen) = open(&[("a", "a"), ("b", "")]);
    report(&fake, &mut screen, "ty", "a", vec![error(0, (0, 1), "x")]);
    report(&fake, &mut screen, "ty", "b", vec![error(0, (0, 1), "x")]);
    screen.press("alt-6");
    assert!(screen.sees("problems:2"));
    fake.end(&mut screen);
    assert!(screen.sees("problems:0") && waves(&mut screen).is_empty());
}

#[test]
fn a_long_message_leaves_room_for_its_place() {
    let (fake, mut screen) = open(&[("a", "a")]);
    let message = "word ".repeat(200);
    report(&fake, &mut screen, "ty", "a", vec![error(0, (0, 1), &message)]);
    screen.press("alt-6").cx.simulate_resize(size(px(420.0), px(400.0)));
    let place = screen.cx.debug_bounds("place of a problem").unwrap();
    assert!(place.right() <= px(420.0) && place.left() > px(200.0), "{place:?}");
}

#[test]
fn the_list_has_no_room_for_empty_lines() {
    let height_of = |message: &str| {
        let (fake, mut screen) = open(&[("a", "one")]);
        screen.press("alt-6");
        report(&fake, &mut screen, "ty", "a", vec![error(0, (0, 3), message)]);
        let row = format!("problem:Error:{message}:ty:a:1");
        screen.cx.debug_bounds(Box::leak(row.into_boxed_str())).unwrap().size.height
    };
    assert_eq!(height_of("unused\n\nhelp: remove it"), height_of("unused\nhelp: remove it"));
    assert!(height_of("unused") < height_of("unused\nhelp: remove it"));
}

/// Some are whole sentences, and the message says more than they do.
#[test]
fn a_long_name_of_a_rule_leaves_room_for_the_message() {
    let (fake, mut screen) = open(&[("a", "a")]);
    let code = Some("report-something-".repeat(20));
    report(&fake, &mut screen, "ty", "a", vec![Diagnostic { code, ..error(0, (0, 1), "the message") }]);
    screen.press("alt-6").cx.simulate_resize(size(px(420.0), px(400.0)));
    let place = screen.cx.debug_bounds("place of a problem").unwrap();
    assert!(place.right() <= px(420.0) && place.left() > px(200.0), "{place:?}");
}

/// Something is missing at the end of the line, where there is no character.
#[test]
fn the_mouse_finds_a_problem_without_text() {
    let (fake, mut screen) = open(&[("a", "one\n\ntwo")]);
    report(&fake, &mut screen, "ty", "a", vec![error(0, (3, 3), "first"), error(1, (0, 0), "second")]);
    rest_on(&mut screen, 0, 3);
    assert!(screen.sees(FIRST) && !screen.sees(SECOND));
    rest_on(&mut screen, 1, 0);
    assert!(!screen.sees(FIRST) && screen.sees(SECOND));
}
