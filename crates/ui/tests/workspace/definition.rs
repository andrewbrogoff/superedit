//! Going to a definition and back.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollWheelEvent, point, px};
use protocol::{Failure, LanguageAsk, Location, Response};
use text::Point;

/// Opens a window with `a.py` in front. There is also `src/b.py`.
fn open() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", "one two\nthree"), ("src/b.py", &"line\n".repeat(200))]);
    let mut screen = fake.open(&empty_folder("definition"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    (fake, screen)
}

fn places(places: &[(&str, u32, u32)]) -> Result<Response, Failure> {
    let location = |&(name, line, utf16): &(&str, u32, u32)| {
        let start = Point { line, utf16 };
        Location { path: path(name), start, end: Point { utf16: utf16 + 1, ..start } }
    };
    Ok(Response::Locations(places.iter().map(location).collect()))
}

#[test]
fn it_goes_to_the_only_definition_and_back() {
    let (fake, mut screen) = open();
    assert!(!screen.sees("button:Go back"));
    screen.press("right ctrl-b");
    let (at, ask) = fake.questions().remove(0);
    assert_eq!((at.path, at.point, ask), (path("a.py"), Point { line: 0, utf16: 1 }, LanguageAsk::Definition));
    // The same place twice is still one place.
    fake.answer(places(&[("src/b.py", 150, 2), ("src/b.py", 150, 2)]), &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("front:b.py") && screen.sees("caret:151:3"));
    // From there on, in the same file.
    screen.press("ctrl-b");
    fake.answer(places(&[("src/b.py", 3, 0)]), &mut screen);
    assert!(screen.sees("caret:4:1"));
    screen.press("ctrl-alt-left");
    assert!(screen.sees("front:b.py") && screen.sees("caret:151:3"));
    screen.click("button:Go back");
    assert!(screen.sees("front:a.py") && screen.sees("caret:1:2") && !screen.sees("button:Go back"));
    screen.press("ctrl-alt-left").type_text("!").shows("o!ne two\nthree");
}

#[test]
fn going_back_opens_a_closed_file_again() {
    let (fake, mut screen) = open();
    screen.press("down ctrl-b");
    fake.answer(places(&[("src/b.py", 0, 0)]), &mut screen);
    fake.work(&mut screen);
    screen.press("ctrl-tab ctrl-f4 ctrl-alt-left");
    fake.work(&mut screen);
    assert!(screen.sees("front:a.py") && screen.sees("caret:2:1"));

    // Someone who goes on before it is there does not go back any more.
    screen.press("ctrl-b");
    fake.answer(places(&[("src/b.py", 0, 0)]), &mut screen);
    screen.press("ctrl-tab ctrl-f4 ctrl-alt-left down");
    fake.work(&mut screen);
    assert!(screen.sees("behind:a.py") && screen.sees("caret:2:1"));
}

/// The user goes to the definition because they want to change something there.
#[test]
fn the_way_back_follows_the_text() {
    let (fake, mut screen) = open();
    screen.press("down right ctrl-b"); // In "three", behind the t.
    fake.answer(places(&[("a.py", 0, 4)]), &mut screen);
    screen.type_text("new ").press("home enter ctrl-alt-left").type_text("!").shows("\none new two\nt!hree");
    // An edit behind it does not matter, and neither does one in another file.
    screen.press("left ctrl-b");
    fake.answer(places(&[("a.py", 2, 5)]), &mut screen);
    screen.type_text("+").press("ctrl-b");
    fake.answer(places(&[("src/b.py", 0, 0)]), &mut screen);
    fake.work(&mut screen);
    screen.press("enter ctrl-alt-left ctrl-alt-left").type_text("?").shows("\none new two\nt?!hre+e");
}

/// The caret was in front of a name, and stays there.
#[test]
fn the_way_back_goes_behind_what_is_typed_right_there() {
    let (fake, mut screen) = open();
    screen.press("down ctrl-b");
    fake.answer(places(&[("a.py", 0, 4)]), &mut screen);
    screen.press("down home").type_text("(").press("ctrl-home ctrl-alt-left").type_text("!").shows("one two\n(!three");
}

/// The file has become shorter, or has another letter there.
#[test]
fn going_back_to_a_place_that_is_gone_leads_to_the_end() {
    for text in ["one", "one two\n\u{1F600}"] {
        let (fake, mut screen) = open();
        screen.press("down right right ctrl-b");
        fake.answer(places(&[("src/b.py", 0, 0)]), &mut screen);
        fake.work(&mut screen);
        screen.press("ctrl-tab ctrl-f4");
        fake.write("a.py", Some(text));
        screen.press("ctrl-alt-left");
        fake.work(&mut screen);
        screen.type_text("!").shows(&format!("{text}!"));
    }
}

#[test]
fn a_click_with_the_command_key_goes_there() {
    let (fake, mut screen) = open();
    let text = screen.cx.debug_bounds("text").unwrap();
    // Two columns are before the line numbers' digit, and two behind it.
    let two = text.origin + point(px(7.8 * 9.0), px(33.0 - 22.0));
    screen.press("alt-1").command_click(two);
    assert_eq!(fake.questions()[0].0.point, Point { line: 0, utf16: 5 });
    fake.answer(places(&[("a.py", 1, 0)]), &mut screen);
    assert!(screen.sees("caret:2:1"));
    screen.type_text("!").shows("one two\n!three");
}

/// The hand is not quite still while it clicks.
#[test]
fn a_click_with_the_command_key_selects_nothing() {
    let (fake, mut screen) = open();
    let text = screen.cx.debug_bounds("text").unwrap();
    let place = text.origin + point(px(7.8 * 9.0), px(11.0));
    let modifiers = screen.cx.update(|_, cx| Modifiers::secondary_key(cx));
    screen.cx.simulate_mouse_down(place, MouseButton::Left, modifiers);
    screen.cx.simulate_mouse_move(place + point(px(8.0), px(0.0)), MouseButton::Left, modifiers);
    screen.cx.simulate_mouse_up(place + point(px(8.0), px(0.0)), MouseButton::Left, modifiers);
    fake.answer(places(&[("a.py", 1, 0)]), &mut screen);
    screen.type_text("!").shows("one two\n!three");
}

#[test]
fn the_user_chooses_one_of_several() {
    let (fake, mut screen) = open();
    screen.press("ctrl-b");
    fake.answer(places(&[("a.py", 1, 0), ("src/b.py", 4, 1)]), &mut screen);
    let file = if cfg!(windows) { "src\\b.py" } else { "src/b.py" };
    assert!(screen.sees("chosen:a.py:2:") && screen.sees(&format!("choice:{file}:5:")));
    screen.press("down enter");
    fake.work(&mut screen);
    assert!(screen.sees("front:b.py") && screen.sees("caret:5:2") && !screen.sees("popup"));
}

#[test]
fn it_says_that_there_is_none() {
    let (fake, mut screen) = open();
    screen.press("ctrl-b");
    fake.answer(places(&[]), &mut screen);
    assert!(screen.sees("note:No definition was found."));
    screen.press("escape");
    assert!(!screen.sees("popup"));
    screen.press("ctrl-b");
    fake.answer(Err(Failure::Failed("the server is asleep".into())), &mut screen);
    assert!(screen.sees("note:the server is asleep") && !screen.sees("button:Go back"));
}

#[test]
fn nobody_is_taken_away_after_going_on() {
    // The caret can be back where it was, as after a step to the right and back.
    for gone_on in ["right", "x", "alt-1", "alt-insert", "right left", "escape", "ctrl-a", "ctrl-a home"] {
        let (fake, mut screen) = open();
        screen.press("ctrl-b").press(gone_on);
        fake.answer(places(&[("a.py", 1, 0)]), &mut screen);
        assert!(!screen.sees("button:Go back"), "{gone_on}");
    }
}

/// The key is for the list that can come, and not for the text. The answer still counts, also if the caret was scrolled out of view.
#[test]
fn enter_before_the_answer_does_not_go_into_the_text() {
    let (fake, mut screen) = open();
    screen.press("ctrl-b");
    fake.answer(places(&[("src/b.py", 9, 0)]), &mut screen);
    fake.work(&mut screen);
    let text = screen.text();
    screen.press("ctrl-b enter tab").shows(&text);
    fake.answer(places(&[("a.py", 1, 0), ("a.py", 0, 1)]), &mut screen);
    screen.press("down enter");
    assert!(screen.sees("front:a.py") && screen.sees("caret:1:2"));

    screen.press("ctrl-alt-left ctrl-b");
    let place = screen.place("text").unwrap();
    let delta = ScrollDelta::Lines(point(0.0, -100.0));
    screen.cx.simulate_event(ScrollWheelEvent { position: place, delta, ..ScrollWheelEvent::default() });
    fake.answer(places(&[("a.py", 1, 2)]), &mut screen);
    assert!(screen.sees("front:a.py") && screen.sees("caret:2:3"));
}

/// The definition cannot be opened, so the first way back leads to where the user is already.
#[test]
fn a_way_back_always_leads_somewhere() {
    let (fake, mut screen) = open();
    screen.press("ctrl-b");
    fake.answer(places(&[("src/b.py", 9, 0)]), &mut screen);
    fake.work(&mut screen);
    screen.press("ctrl-b");
    fake.answer(places(&[("gone.py", 0, 0)]), &mut screen);
    fake.work(&mut screen);
    assert!(screen.sees("caret:10:1"));
    screen.press("ctrl-alt-left");
    assert!(screen.sees("front:a.py"));
}

/// The file of the definition has to be read first. This is the same wait as for a file from the tree.
#[test]
fn whoever_goes_on_before_the_file_is_there_stays_where_they_are() {
    for gone_on in ["right", "x", "alt-1"] {
        let (fake, mut screen) = open();
        screen.press("ctrl-b");
        fake.answer(places(&[("src/b.py", 9, 2)]), &mut screen);
        screen.press(gone_on);
        fake.work(&mut screen);
        assert!(screen.sees("front:a.py") && screen.sees("behind:b.py"), "{gone_on}");
        screen.click("tab:b.py");
        assert!(screen.sees("caret:1:1"), "{gone_on}");
    }
}

/// The server has a better answer when it is asked again, but the file is still on its way.
#[test]
fn the_last_of_two_places_in_a_late_file_counts() {
    let (fake, mut screen) = open();
    for line in [150, 9] {
        screen.press("ctrl-b");
        fake.answer(places(&[("src/b.py", line, 2)]), &mut screen);
    }
    fake.work(&mut screen);
    assert!(screen.sees("front:b.py") && screen.sees("caret:10:3"));
}
