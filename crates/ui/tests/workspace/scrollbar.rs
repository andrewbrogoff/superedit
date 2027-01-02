//! The marks on the scrollbar: changed lines, problems, and what the user looks for.

use crate::fake::{Fake, path};
use crate::picture::{all_themes, contrast};
use crate::problems::{error, report};
use crate::screen::{Screen, empty_folder};
use gpui::{Bounds, Modifiers, Pixels, Rgba, point, px};
use protocol::{Diagnostic, LineChange, Severity};

/// How wide each kind is.
const CHANGE: f32 = 3.0;
const ERROR: f32 = 5.0;
const WARNING: f32 = 3.0;
const FOUND: f32 = 2.0;
const THUMB: f32 = 6.0;

fn change(start: u32, added: u32, removed: u32) -> LineChange {
    LineChange { start, added, removed }
}

fn problem(severity: Severity, line: u32) -> Diagnostic {
    Diagnostic { severity, ..error(line, (0, 1), "wrong") }
}

/// Opens a file with a hundred lines, `a0` to `a99`.
fn open(changes: &[LineChange]) -> (Fake, Screen) {
    let text = (0..100).map(|line| format!("a{line}")).collect::<Vec<_>>().join("\n");
    let fake = Fake::with_files(&[("file", &text), ("short", "a\nb\n")]);
    let changes = ["file", "short"].map(|name| (path(name), changes.to_vec()));
    fake.state().repo.get_or_insert_default().changed_lines.extend(changes);
    let mut screen = fake.open(&empty_folder("scrollbar"));
    screen.double_click("tree:file");
    fake.settle(&mut screen);
    (fake, screen)
}

/// Everything on the scrollbar with this width: its place, and its colour.
fn painted(screen: &mut Screen, width: f32) -> Vec<(Bounds<Pixels>, Rgba)> {
    let text = screen.cx.debug_bounds("text").unwrap();
    let (quads, scale) = screen.cx.update(|window, _| (window.painted_quads(), window.scale_factor()));
    let quads = quads.into_iter().map(|quad| {
        (quad.bounds.map(|side| px(side.as_f32() / scale)), quad.background.as_solid().unwrap_or_default().into())
    });
    quads
        .filter(|(place, _)| {
            place.left() >= text.right() - px(20.0) && text.contains(&place.origin) && place.size.width == px(width)
        })
        .collect()
}

/// The marks of a kind at the left or at the right, each with the line that it is for, and how many lines high it is.
fn marks(screen: &mut Screen, width: f32, is_left: bool) -> Vec<(i32, f32)> {
    let text = screen.cx.debug_bounds("text").unwrap();
    let line = text.size.height / 100.0;
    let mut marks: Vec<_> = painted(screen, width).into_iter().map(|(place, _)| place).collect();
    marks.retain(|place| (place.left() == text.right() - px(18.0)) == is_left);
    marks
        .into_iter()
        .map(|place| (((place.top() - text.top()) / line).round() as i32, (place.size.height / line).round()))
        .collect()
}

fn found(screen: &mut Screen) -> Vec<i32> {
    marks(screen, FOUND, false).into_iter().map(|(line, _)| line).collect()
}

fn line_of_caret(screen: &Screen) -> usize {
    screen.text()[..screen.caret()].matches('\n').count()
}

#[test]
fn changed_lines_are_marked_where_they_are_in_the_file() {
    let (_, mut screen) = open(&[change(0, 0, 1), change(30, 20, 0), change(70, 1, 1), change(100, 0, 1)]);
    assert_eq!(marks(&mut screen, CHANGE, true), [(0, 1.0), (30, 20.0), (70, 1.0), (99, 1.0)]);
    let colours: Vec<_> = painted(&mut screen, CHANGE).into_iter().map(|(_, colour)| colour).collect();
    assert!(colours[0] == colours[3] && colours[0] != colours[1] && colours[1] != colours[2]);
    // As beside the text: they are about the file on the disk.
    screen.type_text("x");
    assert_eq!(marks(&mut screen, CHANGE, true), []);
    screen.press("ctrl-z");
    assert_eq!(marks(&mut screen, CHANGE, true).len(), 4);
}

/// Nobody has to know the colours, and nobody has to look for what is only good to know.
#[test]
fn errors_are_wider_than_warnings_and_hide_them() {
    let (fake, mut screen) = open(&[]);
    let warnings = [20, 40, 40, 60].map(|line| problem(Severity::Warning, line));
    let others = [(Severity::Error, 40), (Severity::Info, 50), (Severity::Hint, 51), (Severity::Error, 99)];
    report(&fake, &mut screen, "one", "file", warnings.to_vec());
    report(&fake, &mut screen, "two", "file", others.map(|(severity, line)| problem(severity, line)).to_vec());
    report(&fake, &mut screen, "three", "file", vec![problem(Severity::Warning, 99)]);
    let places = |marks: Vec<(i32, f32)>| marks.into_iter().map(|(line, _)| line).collect::<Vec<_>>();
    assert_eq!(places(marks(&mut screen, WARNING, false)), [20, 60]);
    assert_eq!(places(marks(&mut screen, ERROR, false)), [40, 99]);
    let text = screen.cx.debug_bounds("text").unwrap();
    for (place, _) in [painted(&mut screen, WARNING), painted(&mut screen, ERROR)].concat() {
        assert_eq!(place.right(), text.right());
    }
}

/// Without a question to a tool, and before the next search has ended.
#[test]
fn marks_follow_an_edit_at_once() {
    let (fake, mut screen) = open(&[]);
    report(&fake, &mut screen, "ty", "file", vec![problem(Severity::Error, 50)]);
    screen.press("ctrl-f").type_text("a77");
    assert_eq!((found(&mut screen), marks(&mut screen, ERROR, false)[0].0), (vec![77], 50));
    screen.click("text").press("ctrl-home");
    screen.cx.update(|window, cx| {
        for _ in 0..25 {
            window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
        }
        window.draw(cx).clear(cx);
    });
    // Of 125 lines now, which are less high.
    assert_eq!((found(&mut screen), marks(&mut screen, ERROR, false)[0].0), (vec![82], 60));
    screen.press("escape");
    assert!(found(&mut screen).is_empty());
}

#[test]
fn a_press_on_a_mark_goes_to_its_line() {
    let (fake, mut screen) = open(&[change(30, 5, 0), change(64, 1, 1)]);
    report(&fake, &mut screen, "ty", "file", vec![problem(Severity::Error, 80), problem(Severity::Warning, 45)]);
    screen.press("ctrl-f").type_text("a77").click("text");
    for (width, index, line) in [(CHANGE, 1, 64), (ERROR, 0, 80), (CHANGE, 0, 30), (FOUND, 0, 77), (WARNING, 2, 45)] {
        let place = painted(&mut screen, width)[index].0;
        screen.cx.simulate_click(place.center(), Modifiers::none());
        assert_eq!(line_of_caret(&screen), line, "{place:?}");
    }
    // A pixel beside it is enough, but not three.
    let place = painted(&mut screen, ERROR)[0].0;
    screen.cx.simulate_click(point(place.left(), place.bottom() + px(3.0)), Modifiers::none());
    assert_eq!(line_of_caret(&screen), 45);
    screen.cx.simulate_click(point(place.left(), place.bottom()), Modifiers::none());
    assert_eq!(line_of_caret(&screen), 80);
}

/// The user wants to see the next match, and goes on typing in the bar. And the thumb can be held, whatever lies on it.
#[test]
fn the_thumb_leaves_the_keyboard_and_the_caret_where_they_are() {
    let (_fake, mut screen) = open(&[]);
    screen.press("ctrl-f").type_text("a");
    let (caret, thumb) = (screen.caret(), painted(&mut screen, THUMB)[0].0);
    let (held, to) = (thumb.center(), thumb.center() + point(px(0.0), px(100.0)));
    screen.cx.simulate_mouse_down(held, gpui::MouseButton::Left, Modifiers::none());
    screen.cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::none());
    screen.cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::none());
    assert_eq!(painted(&mut screen, THUMB)[0].0.top(), thumb.top() + px(100.0));
    screen.type_text("77");
    assert_eq!(found(&mut screen), [77]);
    assert!(screen.caret() != caret && !screen.text().contains("777"), "typing has gone into the field");
}

#[test]
fn marks_that_fall_on_one_place_are_drawn_once() {
    let changes: Vec<_> = (0..10_000).map(|index| change(index * 10, 1, 1)).collect();
    let (fake, mut screen) = open(&changes);
    fake.write("file", Some(&"ab\n".repeat(100_000)));
    fake.settle(&mut screen);
    let problems = (0..10_000).map(|index| problem(Severity::Error, index * 10)).collect();
    report(&fake, &mut screen, "ty", "file", problems);
    screen.press("ctrl-f").type_text("a");
    let most = (screen.cx.debug_bounds("text").unwrap().size.height / px(3.0)) as usize;
    for (width, count) in [(CHANGE, most), (ERROR, most), (FOUND, most / 10 + 1)] {
        let marks = painted(&mut screen, width);
        assert_eq!(marks.len(), count, "{width}"); // Only the first 10,000 finds are known.
        let rows = marks.windows(2).map(|pair| (pair[0].0.top(), pair[1].0.top()));
        assert!(rows.into_iter().all(|(one, next)| next >= one + px(3.0)));
    }
}

/// Also where several lines share a mark.
#[test]
fn all_marks_of_a_line_are_side_by_side() {
    let lines = (0..57).map(|index| index * 7);
    let (fake, mut screen) = open(&lines.clone().map(|line| change(line, 1, 1)).collect::<Vec<_>>());
    fake.write("file", Some(&"ab\n".repeat(400)));
    fake.settle(&mut screen);
    report(&fake, &mut screen, "ty", "file", lines.map(|line| problem(Severity::Error, line)).collect());
    let [changes, errors] = [CHANGE, ERROR].map(|width| {
        let marks = painted(&mut screen, width).into_iter();
        marks.map(|(place, _)| place.top()).collect::<Vec<_>>()
    });
    assert!(changes.len() > 50 && changes == errors, "{changes:?} {errors:?}");
}

#[test]
fn what_is_all_in_view_has_no_marks() {
    let (fake, mut screen) = open(&[change(0, 1, 0)]);
    screen.double_click("tree:short");
    fake.settle(&mut screen);
    report(&fake, &mut screen, "ty", "short", vec![problem(Severity::Error, 1)]);
    screen.press("ctrl-f").type_text("a");
    for width in [CHANGE, ERROR, FOUND, THUMB] {
        assert_eq!(painted(&mut screen, width), []);
    }
}

/// The guidelines ask for 3 for what is not text. On the thumb it can be a little less, because what is found there is in view.
#[test]
fn marks_are_easy_to_see_in_every_theme() {
    let (fake, mut screen) = open(&[change(0, 0, 1), change(1, 1, 0), change(3, 1, 1)]);
    report(&fake, &mut screen, "ty", "file", vec![problem(Severity::Error, 0), problem(Severity::Warning, 2)]);
    screen.press("ctrl-f").type_text("a1");
    for choice in all_themes() {
        screen.cx.update(|window, cx| {
            ui::choose(choice, cx);
            window.refresh();
        });
        screen.cx.run_until_parked();
        let behind = screen.cx.update(|window, _| window.painted_quads()[0].background.as_solid().unwrap());
        let thumb = painted(&mut screen, THUMB)[0].1;
        let kinds = [(THUMB, 1), (CHANGE, 3), (ERROR, 1), (FOUND, 11)];
        for (width, count) in kinds {
            let marks = painted(&mut screen, width);
            assert!(marks.len() >= count, "{width}");
            for (place, colour) in marks {
                let contrast = contrast(colour, behind);
                assert!(contrast >= 3.0, "{contrast} for {place:?} in {choice:?}");
            }
        }
        let on_thumb = contrast(painted(&mut screen, FOUND)[0].1, thumb);
        assert!(on_thumb > 2.8, "{on_thumb} in {choice:?}");
    }
}
