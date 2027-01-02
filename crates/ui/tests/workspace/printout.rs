//! What a program prints: how it is shown, read and copied.

use crate::fake::{Fake, Repo, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollEvent, point, px, size};
use protocol::{ChangeKind, Event, Failure, FileStatus, Frame, Response, ToolState};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// Long enough for what was printed to be shown.
const PAUSE: u64 = 100;

/// Starts a program. The keyboard is in the output.
fn running() -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a.py", "print()\n")]);
    let mut screen = fake.open(&empty_folder("printout"));
    fake.bring_back(&mut screen); // Or its end could come while a test moves the clock inside of an update.
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    start(&fake, &mut screen);
    screen.press("alt-5");
    (fake, screen)
}

fn start(fake: &Fake, screen: &mut Screen) {
    screen.press("shift-f9");
    fake.say(Event::DebugStarted { pid: Some(7) }, screen);
    fake.answer_debugging(Ok(Response::Done), screen);
}

fn print(fake: &Fake, screen: &mut Screen, text: &str) {
    fake.say(Event::Output { text: text.into() }, screen);
    screen.wait(PAUSE);
}

/// What these keys copy.
fn copied(screen: &mut Screen, keys: &str) -> String {
    screen.press(keys).press("ctrl-c");
    screen.cx.read_from_clipboard().and_then(|item| item.text()).unwrap()
}

#[test]
fn output_is_plain_text_that_can_be_copied_but_not_changed() {
    let (fake, mut screen) = running();
    fake.say(Event::Output { text: "\u{1b}[3".into() }, &mut screen);
    print(&fake, &mut screen, "1mone\u{1b}[0m\r\ntwo\n");
    screen.type_text("x").press("backspace enter delete ctrl-z ctrl-v ctrl-d ctrl-/");
    assert_eq!(copied(&mut screen, "ctrl-a"), "one\ntwo\n");
    assert_eq!(copied(&mut screen, "up up shift-right shift-right"), "on");
    screen.shows("print()\n").press("escape").type_text("x").shows("xprint()\n");
    let asked = fake.questions();
    let place = screen.cx.debug_bounds("printout").unwrap().origin + point(px(24.0), px(10.0));
    screen.command_click(place);
    assert_eq!(fake.questions(), asked, "a name in the output is no name in the code");
    // There is some room on the left of the text.
    screen.press("escape");
    screen.cx.simulate_click(place - point(px(14.0), px(0.0)), Modifiers::none());
    assert_eq!(copied(&mut screen, "ctrl-a"), "one\ntwo\n");
}

#[test]
fn output_stays_until_the_next_start() {
    let (fake, mut screen) = running();
    print(&fake, &mut screen, "last words\n");
    fake.say(Event::DebugEnded { exit: Some(2) }, &mut screen);
    assert!(screen.sees("why:Ended with exit code 2"));
    fake.say(Event::Output { text: "of another program".into() }, &mut screen);
    assert_eq!(copied(screen.wait(PAUSE), "ctrl-a"), "last words\n");
    start(&fake, &mut screen);
    print(&fake, &mut screen, "new");
    assert_eq!(copied(&mut screen, "ctrl-a"), "new", "and the keyboard is still there");
}

/// The number of the first line in view, which the lines themselves say.
fn top(screen: &mut Screen) -> usize {
    let area = screen.cx.debug_bounds("printout").unwrap();
    let place = area.origin + point(px(24.0), px(10.0));
    screen.cx.simulate_mouse_down(place, MouseButton::Left, Modifiers::none());
    screen.cx.simulate_mouse_up(place, MouseButton::Left, Modifiers::none());
    let line = copied(screen, "home shift-end");
    line.parse().unwrap_or_else(|_| panic!("{line:?}"))
}

fn numbers(range: std::ops::Range<usize>) -> String {
    range.map(|number| format!("{number}\n")).collect()
}

fn scroll(screen: &mut Screen, by: f32) {
    let position = screen.place("printout").unwrap() + point(px(30.0), px(0.0));
    let delta = ScrollDelta::Pixels(point(px(0.0), px(by)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
}

#[test]
fn the_end_stays_in_view_unless_the_user_scrolls_up() {
    let (fake, mut screen) = running();
    print(&fake, &mut screen, &numbers(0..1000));
    let at_end = top(&mut screen);
    assert!((980..1000).contains(&at_end), "{at_end}");
    print(&fake, &mut screen, &numbers(1000..2000));
    assert_eq!(top(&mut screen), at_end + 1000);

    // This brings a remark that takes one line from the output.
    screen.shows("print()\n").press("escape").type_text("#");
    print(&fake, &mut screen, &numbers(2000..2100));
    assert_eq!(top(&mut screen), at_end + 1101);
    screen.press("escape ctrl-z");
    print(&fake, &mut screen, &numbers(2100..2200));
    assert_eq!(top(&mut screen), at_end + 1200);

    // Larger letters leave room for fewer lines.
    (0..9).for_each(|_| _ = screen.press("alt->"));
    let first = top(&mut screen);
    assert!((at_end + 1201..2200).contains(&first), "{first}");
    screen.press("alt-?");
    assert_eq!(top(&mut screen), at_end + 1200);

    // While the panel is hidden, nobody scrolls.
    screen.press("alt-5");
    print(&fake, &mut screen, &numbers(2200..2500));
    print(&fake, &mut screen, &numbers(2500..3000));
    screen.press("alt-5");
    assert_eq!(top(&mut screen), at_end + 2000);

    print(&fake, &mut screen, &numbers(3000..100_000));
    scroll(&mut screen, 2200.0);
    let before = top(&mut screen);
    assert_eq!(before, at_end + 98_900);
    print(&fake, &mut screen, &numbers(100_000..100_100));
    assert_eq!(top(&mut screen), before);
    // Now the oldest lines go, and what the user reads must not move.
    print(&fake, &mut screen, &numbers(100_100..170_000));
    assert_eq!(top(&mut screen), before);
    let text = copied(&mut screen, "ctrl-a");
    assert!(text.starts_with("… Earlier output was left out.\n") && text.ends_with("\n169999\n"));
    scroll(&mut screen, -1e9);
    print(&fake, &mut screen, &numbers(170_000..170_100));
    assert_eq!(top(&mut screen), at_end + 169_100);
}

#[test]
fn what_is_being_selected_does_not_move_away() {
    let (fake, mut screen) = running();
    print(&fake, &mut screen, "first\nsecond\n");
    let start = screen.cx.debug_bounds("printout").unwrap().origin + point(px(19.0), px(10.0));
    screen.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    screen.cx.simulate_mouse_move(start + point(px(500.0), px(0.0)), MouseButton::Left, Modifiers::none());
    print(&fake, &mut screen, "\u{8}\rthird\n");
    screen.cx.simulate_mouse_up(start + point(px(500.0), px(0.0)), MouseButton::Left, Modifiers::none());
    assert_eq!(copied(&mut screen, ""), "first");
    assert_eq!(copied(screen.wait(PAUSE), "ctrl-a"), "first\nsecond\nthird\n");
}

#[test]
fn output_goes_on_if_the_panel_is_hidden_during_a_selection() {
    let (fake, mut screen) = running();
    print(&fake, &mut screen, "first\n");
    let start = screen.cx.debug_bounds("printout").unwrap().origin + point(px(19.0), px(10.0));
    screen.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    screen.press("alt-5");
    screen.cx.simulate_mouse_up(start, MouseButton::Left, Modifiers::none());
    print(&fake, &mut screen, "second\n");
    screen.press("alt-5").wait(PAUSE);
    assert_eq!(copied(&mut screen, "ctrl-a"), "first\nsecond\n");

    // In a narrow window, a stop hides it too.
    screen.cx.simulate_resize(size(px(600.0), px(500.0)));
    let start = screen.cx.debug_bounds("printout").unwrap().origin + point(px(19.0), px(10.0));
    screen.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    fake.say(Event::Stopped { thread: 1, reason: "breakpoint".into() }, &mut screen);
    let frame = Frame { id: 1, name: "main".into(), place: None };
    fake.answer_debugging(Ok(Response::Frames(vec![frame])), &mut screen);
    assert!(!screen.sees("printout"));
    screen.cx.simulate_mouse_up(start, MouseButton::Left, Modifiers::none());
    print(&fake, &mut screen, "third\n");
    screen.click("button:Show output");
    assert_eq!(copied(&mut screen, "ctrl-a"), "first\nsecond\nthird\n");
}

/// What a hook says takes the place of the output.
#[test]
fn output_goes_on_if_a_failed_commit_covers_it_during_a_selection() {
    let fake = Fake::with_files(&[("a.py", "print()\n")]);
    let staged = FileStatus { path: path("a.py"), staged: Some(ChangeKind::Modified), unstaged: None };
    fake.state().repo = Some(Repo { files: vec![staged], ..Repo::default() });
    let mut screen = fake.open(&empty_folder("printout"));
    screen.double_click("tree:a.py");
    fake.settle(&mut screen);
    start(&fake, &mut screen);
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    let start = screen.cx.debug_bounds("printout").unwrap().origin + point(px(19.0), px(10.0));
    screen.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("no".into()));
    fake.take_messages();
    fake.do_git_work();
    fake.state().repo.as_mut().unwrap().failure = None;
    fake.settle(&mut screen);
    assert!(screen.sees("output:The commit was not made") && !screen.sees("printout"));
    screen.cx.simulate_mouse_up(start, MouseButton::Left, Modifiers::none());
    print(&fake, &mut screen, "printed");
    screen.press("alt-5").wait(PAUSE);
    assert_eq!(copied(&mut screen, "ctrl-a"), "printed");
}

#[test]
fn what_is_selected_up_to_the_end_does_not_grow_with_the_output() {
    let (fake, mut screen) = running();
    print(&fake, &mut screen, "zero\nfirst");
    screen.press("shift-home");
    print(&fake, &mut screen, "second");
    assert_eq!(copied(&mut screen, ""), "first");
    // The other way round, and with a line that is written again.
    print(&fake, &mut screen, "\nthird");
    screen.press("ctrl-end home shift-end");
    print(&fake, &mut screen, " and more");
    assert_eq!(copied(&mut screen, ""), "third");
}

#[test]
fn a_narrow_window_shows_the_variables_or_the_output() {
    let (fake, mut screen) = running();
    fake.say(Event::Stopped { thread: 1, reason: "breakpoint".into() }, &mut screen);
    let frame = Frame { id: 1, name: "main".into(), place: None };
    fake.answer_debugging(Ok(Response::Frames(vec![frame])), &mut screen);
    assert!(screen.sees("variables") && screen.sees("printout"));
    assert!(!screen.sees("button:Show output"));
    screen.cx.simulate_resize(size(px(600.0), px(500.0)));
    assert!(screen.sees("variables") && !screen.sees("printout"));
    screen.click("button:Show output");
    assert!(!screen.sees("variables") && screen.sees("printout"));
    screen.click("button:Show variables");
    assert!(screen.sees("variables") && !screen.sees("printout"));
    screen.check_keyboard();
}

/// A program can print faster than the window takes it in. Keys and drawing must get their turn all the same.
#[test]
fn news_without_end_leave_time_for_the_user() {
    let (fake, mut screen) = running();
    let taken_in = Rc::new(Cell::new(0));
    let count = taken_in.clone();
    let workspace = screen.workspace.clone();
    let slow = move |_, cx: &mut gpui::App| {
        count.set(count.get() + 1);
        cx.background_executor().advance_clock(Duration::from_millis(4));
    };
    screen.cx.update(|_, cx| cx.observe(&workspace, slow).detach());
    for _ in 0..5 {
        fake.send(Event::Tool { name: "ty".into(), state: ToolState::Ready });
    }
    screen.cx.run_until_parked();
    assert_eq!(taken_in.get(), 2, "4 milliseconds are fine, 8 are too much");
    screen.wait(1);
    assert_eq!(taken_in.get(), 4);
}

/// Its end stays in view until the user scrolls away, with the scrollbar too, and what is typed still goes where it went.
#[test]
fn output_can_be_scrolled_with_its_scrollbar_while_more_comes() {
    let (fake, mut screen) = running();
    let thumb = |screen: &mut Screen| {
        let area = screen.cx.debug_bounds("printout").unwrap();
        let (quads, scale) = screen.cx.update(|window, _| (window.painted_quads(), window.scale_factor()));
        let mut places = quads.into_iter().map(|quad| quad.bounds.map(|side| px(side.as_f32() / scale)));
        places.find(|place| place.size.width == px(6.0) && area.contains(&place.origin))
    };
    assert_eq!(thumb(&mut screen), None);
    print(&fake, &mut screen, &"line\n".repeat(30));
    let (area, end) = (screen.cx.debug_bounds("printout").unwrap(), thumb(&mut screen).unwrap());
    assert!((end.bottom() - area.bottom()).abs() < px(1.0));
    screen.press("escape");
    let top = point(end.center().x, area.top());
    screen.cx.simulate_mouse_down(end.center(), MouseButton::Left, Modifiers::none());
    screen.cx.simulate_mouse_move(top, MouseButton::Left, Modifiers::none());
    let start = thumb(&mut screen).unwrap();
    assert!(start.top() < area.top() + px(6.0), "{start:?}");
    // What comes while the thumb is held waits, or the text would move under the mouse.
    print(&fake, &mut screen, &"more\n".repeat(200));
    assert_eq!(thumb(&mut screen), Some(start));
    screen.cx.simulate_mouse_up(top, MouseButton::Left, Modifiers::none());
    screen.wait(PAUSE);
    let shorter = thumb(&mut screen).unwrap();
    assert!(shorter.top() == start.top() && shorter.size.height < start.size.height, "{shorter:?}");
    screen.type_text("x").shows("xprint()\n");

    // If the panel is hidden meanwhile, nobody holds the thumb any more.
    let held = thumb(&mut screen).unwrap().center();
    screen.cx.simulate_mouse_down(held, MouseButton::Left, Modifiers::none());
    screen.press("alt-5 alt-5");
    assert!(!screen.sees("printout"));
    screen.press("alt-5");
    print(&fake, &mut screen, "last");
    assert!(copied(&mut screen, "ctrl-a").ends_with("more\nlast"));
}
