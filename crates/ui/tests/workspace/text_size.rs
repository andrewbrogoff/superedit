//! The size of the letters: what follows it and what does not, what stays in its place, and what the next window finds.

use crate::fake::{FOLDER, Fake, Repo, hunk, path};
use crate::screen::{Screen, empty_folder};
use crate::state_files::leave;
use crate::terminals::Story;
use crate::themes::Window;
use gpui::{
    Modifiers, MouseButton, OperatingSystem, Pixels, Point, ScrollDelta, ScrollEvent, TouchPhase, point, px, size,
};
use protocol::{ChangeKind, Diagnostic, Event, Failure, FileStatus, Severity, Side};
use std::fs;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};
use ui::Choice;

const WINDOW: &str = "window.json";

/// Turns the wheel by so many notches while Ctrl is held.
pub fn turn_at(screen: &mut Screen, position: Point<Pixels>, notches: i32) {
    for _ in 0..notches.abs() {
        let delta = ScrollDelta::Lines(point(0.0, 3.0 * notches.signum() as f32));
        screen.cx.simulate_event(ScrollEvent {
            position,
            delta,
            modifiers: Modifiers::control(),
            ..Default::default()
        });
    }
}

/// The same in the middle of something.
#[track_caller]
pub fn turn(screen: &mut Screen, name: &'static str, notches: i32) {
    let position = screen.cx.debug_bounds(name).unwrap().center();
    turn_at(screen, position, notches);
}

/// Moves two fingers on a touchpad by so many pixels.
fn swipe(screen: &mut Screen, pixels: f32, modifiers: Modifiers) {
    let position = screen.cx.debug_bounds("text").unwrap().center();
    let delta = ScrollDelta::Pixels(point(px(0.0), px(pixels)));
    screen.cx.simulate_event(ScrollEvent { position, delta, modifiers, ..Default::default() });
}

/// What the status bar says about it.
fn shown_size(screen: &mut Screen) -> Option<u8> {
    (0..=99).find(|size| screen.sees(&format!("size:Text size {size}")))
}

/// A window with a file of a hundred lines, which Git finds changed.
fn open(state_dir: &Path) -> (Fake, Screen) {
    let text: String = (1..=100).map(|line| format!("line {line}\n")).collect();
    let fake = Fake::with_files(&[("a", &text)]);
    let files = vec![FileStatus { path: path("a"), staged: None, unstaged: Some(ChangeKind::Modified) }];
    let mut repo = Repo { files, ..Repo::default() };
    let added: Vec<_> = (0..100).map(|line| format!("+line {line}")).collect();
    *repo.hunks(&path("a"), Side::Unstaged) = vec![hunk(0, 0, &added.join("\n"))];
    fake.state().repo = Some(repo);
    let mut screen = fake.open(state_dir);
    fake.settle(&mut screen);
    (fake, screen)
}

fn open_file(state_dir: &Path) -> (Fake, Screen) {
    let (fake, mut screen) = open(state_dir);
    screen.double_click("tree:a");
    fake.settle(&mut screen);
    (fake, screen)
}

/// The number of the line at a height in the text. This puts the caret there.
fn line_at(screen: &mut Screen, y: f32) -> usize {
    let place = screen.cx.debug_bounds("text").unwrap().origin + point(px(200.0), px(y));
    screen.cx.simulate_click(place, Modifiers::none());
    screen.text()[..screen.caret()].matches('\n').count()
}

#[test]
fn the_keys_go_from_8_to_32_and_back_to_the_normal_size() {
    let (_, mut screen) = open_file(&empty_folder("text-size"));
    assert_eq!(shown_size(&mut screen), None);
    for (key, times, size) in [
        ("alt->", 1, 14),
        ("alt->", 30, 32),
        ("alt-<", 1, 31),
        ("alt-?", 1, 13),
        // With a German keyboard, and without Shift on every one.
        ("alt-:", 2, 15),
        ("alt-;", 1, 14),
        ("alt-.", 2, 16),
        ("alt-,", 1, 15),
        ("alt-/", 1, 13),
        ("alt-<", 9, 8),
        ("alt->", 1, 9),
    ] {
        for _ in 0..times {
            screen.press(key);
        }
        assert_eq!(shown_size(&mut screen), Some(size), "{key}");
    }
    screen.wait(1500);
    assert_eq!(shown_size(&mut screen), Some(9));
    screen.wait(600);
    assert_eq!(shown_size(&mut screen), None);
    assert!(!screen.has_unsaved_text(), "the keys type nothing");
}

#[test]
fn a_mac_has_its_own_keys() {
    let (state_dir, fake) = (empty_folder("text-size"), Fake::with_files(&[("a", "")]));
    let mut screen = Screen::on(OperatingSystem::Mac, fake.connect(), &state_dir);
    screen.open_folder(FOLDER);
    screen.click("button:Trust");
    for (key, size) in [("ctrl->", 14), ("ctrl-<", 13), ("ctrl-<", 12), ("ctrl-?", 13)] {
        screen.press_exactly(key);
        assert_eq!(shown_size(&mut screen), Some(size), "{key}");
    }
}

/// At twice the size, a letter of the code is 15.6 pixels wide, and one of the smaller titles between the changes is 14.4.
#[test]
fn the_letters_grow_in_code_differences_and_output_but_not_in_the_panels() {
    const LARGE: &str = "alt-> alt-> alt-> alt-> alt-> alt-> alt-> alt-> alt-> alt-> alt-> alt-> alt->";
    let mut window = Window::open(Choice::default());
    window.trust();
    window.settle();
    let check = |window: &mut Window, keys: &'static str| {
        window.press(keys);
        window.settle();
        let [normal, large] = ["alt-?", LARGE].map(|keys| {
            window.press(keys);
            window.picture().glyphs
        });
        // The panel at the side is up to here, and the status bar begins there.
        let (side, bottom) = (px(200.0), px(565.0));
        let of_panel = |glyphs: &[crate::picture::Glyph]| -> Vec<_> {
            glyphs.iter().filter(|glyph| glyph.place.x < side && glyph.place.y < bottom).cloned().collect()
        };
        assert!(!of_panel(&normal).is_empty() && of_panel(&normal) == of_panel(&large), "{keys}");
        let code: Vec<_> = large.iter().filter(|glyph| glyph.is_code && glyph.place.x > side).collect();
        let mut count = 0;
        for pair in code.windows(2).filter(|pair| pair[0].place.y == pair[1].place.y) {
            let distance = pair[1].place.x - pair[0].place.x;
            assert!(distance >= px(14.0), "{keys}: {pair:?}");
            count += 1;
        }
        assert!(count > 20, "{keys}: {count}");
    };
    check(&mut window, "down down enter");
    // The message of a commit is in the panel. It is a field, so it does not grow.
    check(&mut window, "alt-0 down down down down enter");

    window.press("space"); // Without something staged there is no commit.
    window.settle();
    window.fail_to_commit();
    let said = "a.rs: too long";
    for (keys, width) in [("alt-?", 7.8), (LARGE, 15.6)] {
        window.press(keys);
        let glyphs = window.picture().glyphs;
        let is_it = |glyphs: &&[crate::picture::Glyph]| glyphs.iter().map(|glyph| glyph.character).eq(said.chars());
        // The panel says it too, but not in the font for code.
        let letters =
            glyphs.windows(said.len()).filter(|glyphs| glyphs[0].is_code).find(is_it).expect("the hook has said it");
        let length = letters.last().unwrap().place.x - letters[0].place.x;
        assert!((length.as_f32() - width * (said.len() - 1) as f32).abs() <= 1.0, "{length}");
    }
}

#[test]
fn the_line_at_the_top_stays_there_for_the_keys() {
    let (_, mut screen) = open_file(&empty_folder("text-size"));
    let position = screen.cx.debug_bounds("text").unwrap().center();
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-22.0 * 40.0)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    // An earlier turn of the wheel must not count any more.
    turn(&mut screen, "text", 1);
    turn(&mut screen, "text", -1);
    for _ in 0..13 {
        screen.press("alt->");
    }
    assert_eq!(line_at(&mut screen, 5.0), 40);
}

/// The wheel was turned over another tab, so nobody has pointed at a line of this one.
#[test]
fn a_tab_behind_another_one_keeps_its_first_line() {
    let fake = Fake::with_files(&[("a", &"a\n".repeat(100)), ("b", "b")]);
    let mut screen = fake.open(&empty_folder("text-size"));
    screen.double_click("tree:a");
    fake.work(&mut screen);
    let position = screen.cx.debug_bounds("text").unwrap().center();
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-22.0 * 40.0)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    screen.double_click("tree:b");
    fake.work(&mut screen);
    turn(&mut screen, "text", 13);
    screen.click("tab:a");
    assert_eq!(line_at(&mut screen, 5.0), 40);
}

/// What belongs to a line is where the line is now.
#[test]
fn the_numbers_and_the_small_windows_follow_the_lines() {
    let fake = Fake::with_files(&[("a.py", "one\ntwo\nthree\nfour\n")]);
    let mut screen = fake.open(&empty_folder("text-size"));
    screen.double_click("tree:a.py");
    fake.work(&mut screen);
    let [start, end] = [0, 5].map(|utf16| text::Point { line: 2, utf16 });
    let (severity, message, source) = (Severity::Error, "wrong".into(), "ty".into());
    let items = vec![Diagnostic { start, end, severity, message, source, code: None }];
    fake.say(
        Event::Diagnostics { unchecked_types: None, tool: "ty".into(), path: path("a.py"), version: None, items },
        &mut screen,
    );
    (0..19).for_each(|_| _ = screen.press("alt->"));
    let text = screen.cx.debug_bounds("text").unwrap().origin;
    // The middle of a letter. The line numbers have one digit, and the code begins with the fifth column.
    let place = |line: f32, column: f32| text + point(px(19.2 * (column + 0.5)), px(54.0 * (line + 0.5)));
    screen.cx.simulate_click(place(3.0, 1.0), Modifiers::none());
    assert_eq!(screen.breakpoints(), [3]);
    screen.cx.simulate_mouse_move(place(2.0, 8.0), None, Modifiers::none());
    screen.wait(600);
    assert!(screen.sees("message at its place:wrong"), "the mouse is on the last letter");
    let window = screen.cx.debug_bounds("popup").unwrap().origin - text;
    assert!((window.x - px(19.2 * 4.0)).abs() < px(1.0) && window.y == px(54.0 * 3.0), "{window:?}");
}

#[test]
fn the_caret_stays_in_view_if_it_was() {
    let (_, mut screen) = open_file(&empty_folder("text-size"));
    let height = screen.cx.debug_bounds("text").unwrap().size.height.as_f32();
    let last = line_at(&mut screen, height - 30.0);
    for _ in 0..19 {
        screen.press("alt->");
    }
    // A line is 54 pixels high now, and the one with the caret is the last whole one.
    assert_eq!(line_at(&mut screen, height - 27.0), last);
}

/// The rows keep their place, and the mouse is still on the row that it was on.
#[test]
fn the_differences_grow_around_the_mouse() {
    let (fake, mut screen) = open(&empty_folder("text-size"));
    screen.press("alt-0 down down down enter");
    fake.settle(&mut screen);
    let list = screen.cx.debug_bounds("differences").unwrap();
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-22.0 * 30.0)));
    screen.cx.simulate_event(ScrollEvent { position: list.center(), delta, ..Default::default() });
    let row_at = |screen: &mut Screen, y: Pixels| {
        (0..100).find(|line| {
            let row = screen.cx.debug_bounds(format!("row:new line {}: line {line}", line + 1).leak());
            row.is_some_and(|row| (row.top()..row.bottom()).contains(&y))
        })
    };
    let before = row_at(&mut screen, list.center().y);
    assert!(before.is_some_and(|line| line > 30), "{before:?}");
    turn(&mut screen, "differences", 13);
    assert_eq!(row_at(&mut screen, list.center().y), before);
    let name = format!("row:new line {}: line {}", before.unwrap() + 1, before.unwrap());
    assert_eq!(screen.cx.debug_bounds(name.leak()).unwrap().size.height, px(44.0));

    // At the start of the list there is nothing to scroll to.
    turn(&mut screen, "differences", -13);
    let top = |screen: &mut Screen| screen.cx.debug_bounds("row:new line 1: line 0").map(|row| row.top());
    let delta = ScrollDelta::Pixels(point(px(0.0), px(1e6)));
    screen.cx.simulate_event(ScrollEvent { position: list.center(), delta, ..Default::default() });
    let first = top(&mut screen);
    turn(&mut screen, "differences", -5);
    assert_eq!(top(&mut screen), first.map(|top| top - px(22.0 - 14.0)), "only the title above it is lower now");
    assert_eq!(screen.cx.debug_bounds("button:Stage").unwrap().size.height, px(11.0 + 2.0), "with its border");
    turn(&mut screen, "differences", 5);

    // The row with the keyboard is the last one in view now. It is still seen when all rows get higher.
    screen.press("pagedown");
    for _ in 0..13 {
        screen.press("alt->");
    }
    let chosen = |screen: &mut Screen| {
        let mut place = |line| screen.cx.debug_bounds(format!("keyboard:new line {}: line {line}", line + 1).leak());
        (0..100).find_map(|line| Some((line, place(line)?))).expect("the chosen row is drawn")
    };
    let (before, place) = chosen(&mut screen);
    let list = screen.cx.debug_bounds("differences").unwrap();
    assert!(place.bottom() <= list.bottom(), "{place:?}");
    // A page has fewer of the higher rows.
    let page = chosen(screen.press("pagedown")).0 - before;
    assert!(page > 5 && page <= (list.size.height / px(44.0)) as usize, "{page}");
}

#[test]
fn what_a_program_said_grows_too() {
    let (fake, mut screen) = open_file(&empty_folder("text-size"));
    let position = screen.cx.debug_bounds("text").unwrap().center();
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-22.0 * 40.0)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    fake.change_repo(&mut screen, |repo| repo.files[0].staged = Some(ChangeKind::Modified));
    let said: String = (0..100).map(|line| format!("{line}\n")).collect();
    screen.press("ctrl-k").type_text("x").press("ctrl-enter");
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed(said.clone()));
    fake.settle(&mut screen);
    let name = "output says:".to_owned() + &said;
    let place = |screen: &mut Screen| {
        let text = screen.cx.debug_bounds(name.clone().leak()).unwrap();
        let area = screen.cx.debug_bounds("output").unwrap();
        ((area.center().y - text.top()) / text.size.height, text.size.height)
    };
    let position = screen.cx.debug_bounds("output").unwrap().center();
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-1000.0)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    let (at, height) = place(&mut screen);
    turn(&mut screen, "output", 13);
    let (now_at, now_height) = place(&mut screen);
    assert_eq!(now_height, height * 2.0);
    assert!((now_at - at).abs() < 0.001, "the mouse was at {at} and is at {now_at}");
    assert_eq!(line_at(&mut screen, 5.0), 40, "the mouse is not on the text, so its first line stays");
    turn(&mut screen, "commit message:x", 1);
    assert_eq!(place(&mut screen).1, height * 2.0, "a field does not grow, so the wheel over it changes nothing");
    let top = |screen: &mut Screen| screen.cx.debug_bounds(name.clone().leak()).unwrap().top();
    let before = top(&mut screen);
    screen.click("output").press("down");
    assert_eq!(top(&mut screen), before - px(40.0), "the keys move by a whole line");
}

/// A trackpad sends hundreds of them for one movement of two fingers.
#[test]
fn many_tiny_turns_of_the_wheel_add_up() {
    let (_, mut screen) = open_file(&empty_folder("text-size"));
    let turn_by = |screen: &mut Screen, pixels: f32, times: usize| {
        (0..times).for_each(|_| swipe(screen, pixels, Modifiers::control()));
    };
    turn_by(&mut screen, 0.5, 130);
    assert_eq!(shown_size(&mut screen), None, "that is less than one step");
    turn_by(&mut screen, 0.0, 1); // Such as a movement to the side.
    turn_by(&mut screen, 0.5, 270);
    assert_eq!(shown_size(&mut screen), Some(16));
    assert_eq!(line_at(&mut screen, 5.0), 0, "nothing has scrolled");
    turn(&mut screen, "panel", 5);
    assert_eq!(shown_size(&mut screen), Some(16), "the names in the tree have no other size");
    // What goes beyond the last size does not have to be turned back.
    turn_by(&mut screen, 66.0, 40);
    turn_by(&mut screen, -70.0, 1);
    assert_eq!(shown_size(&mut screen), Some(31));
    // What was left of a movement up does not count against one down.
    turn_by(&mut screen, 60.0, 1);
    turn(&mut screen, "text", -1);
    assert_eq!(shown_size(&mut screen), Some(30));
    // A movement to the side does not end one down either.
    for pixels in [-40.0, 0.0, -40.0] {
        turn_by(&mut screen, pixels, 1);
    }
    assert_eq!(shown_size(&mut screen), Some(29));
}

/// macOS says another number of lines for each notch, and Windows as many as the user has chosen. Newer wheels send parts of one.
#[test]
fn one_notch_is_one_size_on_every_system() {
    let page = u32::MAX as f32;
    for (os, notch, size) in [
        (OperatingSystem::Mac, vec![0.1], 14),
        (OperatingSystem::Mac, vec![-0.1], 12),
        (OperatingSystem::Mac, vec![12.0, 0.0], 14),
        (OperatingSystem::Windows, vec![3.0], 14),
        (OperatingSystem::Windows, vec![page], 14),
        (OperatingSystem::Windows, vec![-page], 12),
        (OperatingSystem::Windows, vec![0.75; 4], 14),
        (OperatingSystem::Linux, vec![3.0], 14),
        (OperatingSystem::Linux, vec![-6.0], 11),
        (OperatingSystem::Linux, vec![0.25; 12], 14), // These parts add up to a little less than one.
        (OperatingSystem::Linux, vec![-0.3; 10], 12),
    ] {
        let fake = Fake::with_files(&[("a", "")]);
        let mut screen = Screen::on(os, fake.connect(), &empty_folder("text-size"));
        screen.open_folder(FOLDER);
        screen.click("button:Trust");
        fake.settle(&mut screen);
        screen.double_click("tree:a");
        fake.settle(&mut screen);
        let position = screen.cx.debug_bounds("text").unwrap().center();
        for lines in &notch {
            let (delta, modifiers) = (ScrollDelta::Lines(point(0.0, *lines)), Modifiers::control());
            screen.cx.simulate_event(ScrollEvent { position, delta, modifiers, ..Default::default() });
        }
        assert_eq!(shown_size(&mut screen), Some(size), "{os:?} {notch:?}");
    }
}

/// macOS and Windows go on for a moment after the fingers are gone. Ctrl may belong to a shortcut by then, or be let go.
#[test]
fn a_swipe_goes_on_as_it_began() {
    let (_, mut screen) = open_file(&empty_folder("text-size"));
    swipe(&mut screen, -220.0, Modifiers::none());
    for _ in 0..3 {
        screen.wait(100);
        swipe(&mut screen, -220.0, Modifiers::control());
    }
    assert_eq!(shown_size(&mut screen), None);
    assert_eq!(line_at(&mut screen, 5.0), 40, "it scrolls on");
    screen.wait(150);
    for modifiers in [Modifiers::control(), Modifiers::none()] {
        swipe(&mut screen, 66.0, modifiers);
    }
    assert_eq!(shown_size(&mut screen), Some(15));
    assert_eq!(line_at(&mut screen, 5.0), 40, "it does not scroll");
}

/// macOS and Windows say when two fingers begin, and macOS says when they are gone. What comes after that has no end in sight, and one
/// flick must not go to the largest letters.
#[test]
fn a_swipe_begins_and_ends_with_the_fingers() {
    let (_, mut screen) = open_file(&empty_folder("text-size"));
    let swipe = |screen: &mut Screen, touch_phase, pixels: f32, modifiers| {
        let position = screen.cx.debug_bounds("text").unwrap().center();
        let delta = ScrollDelta::Pixels(point(px(0.0), px(pixels)));
        let event = ScrollEvent { position, delta, modifiers, touch_phase, ..Default::default() };
        screen.cx.simulate_event(event);
    };
    let (none, ctrl) = (Modifiers::none(), Modifiers::control());
    swipe(&mut screen, TouchPhase::Started, -220.0, none);
    swipe(&mut screen, TouchPhase::Ended, 0.0, none);
    swipe(&mut screen, TouchPhase::Moved, -220.0, ctrl); // It rolls on.
    assert_eq!(shown_size(&mut screen), None);
    swipe(&mut screen, TouchPhase::Started, 0.0, ctrl);
    swipe(&mut screen, TouchPhase::Moved, 132.0, ctrl);
    assert_eq!(shown_size(&mut screen), Some(15));
    swipe(&mut screen, TouchPhase::Ended, 0.0, ctrl);
    for _ in 0..10 {
        swipe(&mut screen, TouchPhase::Moved, 132.0, none);
        screen.wait(100);
    }
    assert_eq!(shown_size(&mut screen), Some(15));
    swipe(&mut screen, TouchPhase::Started, 220.0, none);
    assert_eq!(shown_size(&mut screen), Some(15));
    assert_eq!(line_at(&mut screen, 5.0), 12, "the first and the last one have scrolled");
}

/// The keys are for the program, but the wheel with Ctrl is not.
#[test]
fn a_program_in_a_terminal_hears_of_its_new_room_once() {
    let (mut story, id) = Story::with_shell();
    story.until("the first size", |story| !story.sizes(id).is_empty());
    story.screen.press("alt->");
    assert_eq!(shown_size(&mut story.screen), None);
    let room = story.screen.cx.debug_bounds("terminal").unwrap().size;
    for _ in 0..13 {
        turn(&mut story.screen, "terminal", 1);
        story.screen.wait(100);
        story.print(id, "x"); // Now the thread of the terminal has seen all that came before.
    }
    assert_eq!(story.sizes(id).len(), 1, "the user is still turning");
    story.screen.wait(200);
    story.until("the new size", |story| story.sizes(id).len() > 1);
    let fits = (((room.width - px(36.0)) / px(15.6)) as u16, ((room.height - px(4.0)) / px(44.0)) as u16);
    assert_eq!(story.sizes(id)[1..], [fits]);
}

#[test]
fn the_next_window_has_the_same_size() {
    let state_dir = empty_folder("text-size");
    let (fake, mut screen) = open_file(&state_dir);
    turn(&mut screen, "text", 13);
    leave(screen, &state_dir);
    let mut screen = fake.open(&state_dir);
    fake.settle(&mut screen);
    assert_eq!(shown_size(&mut screen), None);
    assert_eq!(line_at(&mut screen, 44.0 * 3.0 + 40.0), 3);
}

#[test]
fn a_size_beyond_the_last_one_counts_as_that() {
    for (kept, size) in [(-1, 8), (7, 8), (8, 8), (32, 32), (33, 32), (500, 32)] {
        let state_dir = empty_folder("text-size");
        fs::write(state_dir.join(WINDOW), format!("{{\"text_size\": {kept}}}")).unwrap();
        let (_, mut screen) = open_file(&state_dir);
        let row = (22.0 * size as f32 / 13.0).round();
        assert_eq!(line_at(&mut screen, row * 5.0 - 1.0), 4, "{kept}");
        assert_eq!(line_at(&mut screen, row * 5.0 + 1.0), 5, "{kept}");
    }
}

/// Lets a window write every two seconds, until its file has these words.
#[track_caller]
fn write_until(screen: &mut Screen, state_dir: &Path, words: &str) {
    let start = Instant::now();
    while !fs::read_to_string(state_dir.join(WINDOW)).unwrap_or_default().contains(words) {
        assert!(start.elapsed().as_secs() < 60, "{words} was never written");
        screen.wait(2000);
        sleep(Duration::from_millis(5));
    }
}

/// The first window is only moved after the second one has got another size.
#[test]
fn of_two_windows_the_one_counts_that_changed_the_size_last() {
    let state_dir = empty_folder("text-size");
    let [mut first, second] = [20, 25].map(|size| {
        let (_, mut screen) = open_file(&state_dir);
        screen.press("alt-?");
        turn(&mut screen, "text", size - 13);
        write_until(&mut screen, &state_dir, &format!("\"text_size\":{size}"));
        screen
    });
    let kept = || fs::read_to_string(state_dir.join(WINDOW)).unwrap();
    first.cx.simulate_resize(size(px(1900.0), px(600.0)));
    write_until(&mut first, &state_dir, "\"width\":1900");
    assert!(kept().contains("\"text_size\":25"), "{}", kept());
    turn(&mut first, "text", 1);
    write_until(&mut first, &state_dir, "\"text_size\":21");
    leave(second, &state_dir);
    assert!(kept().contains("\"text_size\":21"), "{}", kept());
}

/// The one that changed it first writes last, when it is closed.
#[test]
fn a_window_that_writes_late_leaves_a_newer_size_alone() {
    let state_dir = empty_folder("text-size");
    let [mut first, mut second] = [(); 2].map(|()| open_file(&state_dir).1);
    turn(&mut first, "text", 1);
    turn(&mut second, "text", 3);
    write_until(&mut second, &state_dir, "\"text_size\":16");
    let kept = || fs::read_to_string(state_dir.join(WINDOW)).unwrap();
    let before = kept();
    leave(first, &state_dir);
    assert_eq!(kept(), before);
}

/// A time that is still to come would win for years.
#[test]
fn a_size_from_a_wrong_clock_can_be_changed() {
    let state_dir = empty_folder("text-size");
    let later = "{\"secs_since_epoch\": 9000000000, \"nanos_since_epoch\": 0}";
    fs::write(state_dir.join(WINDOW), format!("{{\"text_size\": 20, \"text_size_changed\": {later}}}")).unwrap();
    let [mut first, mut second] = [(); 2].map(|()| open_file(&state_dir).1);
    second.press("alt->");
    write_until(&mut second, &state_dir, "\"text_size\":21");
    first.cx.simulate_resize(size(px(1900.0), px(600.0)));
    write_until(&mut first, &state_dir, "\"width\":1900");
    let kept = fs::read_to_string(state_dir.join(WINDOW)).unwrap();
    assert!(kept.contains("\"text_size\":21"), "{kept}");
}

/// The mouse stays where it is while the letters grow under it. Letting go must not select anything else.
#[test]
fn a_selection_goes_on_after_a_change() {
    let (_, mut screen) = open_file(&empty_folder("text-size"));
    let start = screen.cx.debug_bounds("text").unwrap().origin + point(px(200.0), px(11.0));
    let end = start + point(px(0.0), px(22.0 * 5.0));
    screen.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    screen.cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    let caret = screen.caret();
    turn_at(&mut screen, end, 13);
    screen.cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    assert_eq!(screen.caret(), caret);
}
