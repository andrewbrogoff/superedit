//! Soft wrap in a window: the button in the status bar, for which files it counts, and what is drawn beside the rows.

use crate::breakpoints::click_number;
use crate::fake::{Fake, path};
use crate::marks::places;
use crate::problems::{error, report, waves};
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use crate::text_size::turn;
use gpui::{Bounds, Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent, point, px, size};
use protocol::{ChangeKind, FileStatus, LineChange, Side};
use std::fs;
use std::path::Path;

const KEPT: &str = "soft-wrap.json";

/// Each of these lines needs several rows in a window of [`open`].
fn long(name: &str) -> String {
    format!("{name} {}\nsecond\n", "word ".repeat(40))
}

/// Opens files in a window with room for about sixty columns.
fn open(names: &[&str], state_dir: &Path) -> (Fake, Screen) {
    let texts: Vec<_> = names.iter().map(|name| (*name, long(name))).collect();
    let fake = Fake::with_files(&texts.iter().map(|(name, text)| (*name, text.as_str())).collect::<Vec<_>>());
    let mut screen = fake.open(state_dir);
    fake.bring_back(&mut screen);
    for name in names {
        screen.double_click(&format!("tree:{name}"));
        fake.settle(&mut screen);
    }
    screen.cx.simulate_resize(size(px(800.0), px(500.0)));
    (fake, screen)
}

/// How many rows the first line has. This puts the caret into the second one.
fn rows(screen: &mut Screen) -> usize {
    let first = screen.text().find('\n').unwrap();
    screen.press("ctrl-home");
    (1..30).find(|_| screen.press("down").caret() > first).unwrap()
}

#[test]
fn it_is_on_for_markdown_and_off_for_everything_else() {
    let names = ["a.md", "b.MARKDOWN", "c.rs", "d.txt", "md"];
    let (_, mut screen) = open(&names, &empty_folder("wrap"));
    for name in names {
        screen.click(&format!("tab:{name}"));
        let is_wrapped = name.starts_with(['a', 'b']);
        assert_eq!(rows(&mut screen) > 2, is_wrapped, "{name}");
        let state = if is_wrapped { "On" } else { "Off" };
        let files = ["files without an ending".into(), format!(".{} files", name[2.min(name.len())..].to_lowercase())];
        assert!(screen.sees(&format!("button:Soft wrap in {}: {state}", files[usize::from(name.contains('.'))])));
    }
    screen.press("alt-insert");
    assert!(screen.sees("button:Soft wrap in files without an ending: Off"), "a document without a file");
}

#[test]
fn the_button_changes_all_files_of_its_kind_and_keeps_the_keyboard_where_it_is() {
    let (_, mut screen) = open(&["a.rs", "b.rs", "c.py", "d.md"], &empty_folder("wrap"));
    screen.click("tab:a.rs").click("button:Soft wrap in .rs files: Off");
    for (name, is_wrapped) in [("a.rs", true), ("b.rs", true), ("c.py", false), ("d.md", true)] {
        assert_eq!(rows(screen.click(&format!("tab:{name}"))) > 2, is_wrapped, "{name}");
    }
    screen.click("button:Soft wrap in .md files: On").type_text("x");
    assert!(screen.text().contains("\nxsecond"), "the keyboard is still in the text");
    assert_eq!((rows(&mut screen), screen.sees("button:Soft wrap in .md files: Off")), (1, true));
    // Two clicks before the window is drawn again are two changes.
    screen.click_twice_at_once("button:Soft wrap in .md files: Off");
    assert!(screen.sees("button:Soft wrap in .md files: Off"));
}

#[test]
fn the_keyboard_gets_to_the_button_and_stays_there() {
    let (_, mut screen) = open(&["a.rs"], &empty_folder("wrap"));
    let is_wrapped = |screen: &mut Screen| screen.sees("button:Soft wrap in .rs files: On");
    // From the tree over the button that closes the tab.
    screen.press("alt-1 tab tab").press_button();
    assert!(is_wrapped(&mut screen));
    screen.press_button();
    assert!(!is_wrapped(&mut screen), "it keeps the keyboard when it shows another name");
}

#[test]
fn a_file_with_another_ending_is_another_kind() {
    let (fake, mut screen) = open(&["a.txt"], &empty_folder("wrap"));
    assert_eq!(rows(&mut screen), 1);
    screen.click("tree:a.txt").press("shift-f6 ctrl-a").type_text("a.md").press("enter");
    fake.settle(&mut screen);
    assert!(screen.sees("button:Soft wrap in .md files: On"));
    screen.click("tab:a.md");
    assert!(rows(&mut screen) > 2);
}

#[test]
fn the_next_window_knows_the_choice_and_the_last_one_counts() {
    let state_dir = empty_folder("wrap");
    let (_, mut first) = open(&["a.rs", "b.md"], &state_dir);
    let (_, mut second) = open(&["a.rs", "b.md"], &state_dir);
    first.click("tab:a.rs").click("button:Soft wrap in .rs files: Off");
    wait_for_file(&state_dir.join(KEPT), "\"rs\":true");
    // The second one knows nothing of that, and must leave it as it is.
    second.click("tab:b.md").click("button:Soft wrap in .md files: On");
    wait_for_file(&state_dir.join(KEPT), "\"md\":false");
    first.click("button:Soft wrap in .rs files: On").click("button:Soft wrap in .rs files: Off");
    wait_for_file(&state_dir.join(KEPT), "\"rs\":true");
    first.kill();
    second.kill();
    let (_, mut next) = open(&["a.rs", "b.md"], &state_dir);
    assert_eq!(rows(&mut next), 1, "b.md");
    assert!(rows(next.click("tab:a.rs")) > 2);
}

#[test]
fn a_damaged_file_counts_as_never_written() {
    let state_dir = empty_folder("wrap");
    fs::write(state_dir.join(KEPT), "{\"md\": 7").unwrap();
    let (_, mut screen) = open(&["a.md"], &state_dir);
    assert!(rows(&mut screen) > 2);
}

#[test]
fn a_view_of_differences_has_no_button() {
    let (fake, mut screen) = open(&["a.md"], &empty_folder("wrap"));
    fake.change_repo(&mut screen, |repo| {
        repo.files = vec![FileStatus { path: path("a.md"), staged: None, unstaged: Some(ChangeKind::Modified) }];
        *repo.hunks(&path("a.md"), Side::Unstaged) = vec![crate::fake::hunk(0, 0, "+x")];
    });
    screen.press("alt-0 down down down enter");
    fake.settle(&mut screen);
    assert!(screen.sees("front:a.md (changes)"));
    assert!(!screen.sees("button:Soft wrap in .md files: On"));
}

fn scroll(screen: &mut Screen, rows: f32) {
    let position = screen.cx.debug_bounds("text").unwrap().center();
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-22.0 * rows)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
}

#[test]
fn what_is_beside_a_line_goes_along_all_its_rows() {
    let (fake, mut screen) = open(&["a.md"], &empty_folder("wrap"));
    let first = rows(&mut screen);
    let high = first as f32;
    fake.change_repo(&mut screen, |repo| {
        let changes = [(0, 0), (0, 1), (1, 1)].map(|(start, added)| LineChange { start, added, removed: 1 });
        repo.changed_lines.insert(path("a.md"), changes.to_vec());
    });
    assert_eq!(places(&mut screen), [(0.0, 0.0), (0.0, high), (high, 1.0)]);
    // The number is only at the first row, but a click beside any other one means this line too.
    click_number(&mut screen, 1);
    assert_eq!(screen.breakpoints(), [0]);
    click_number(&mut screen, first as u32);
    assert_eq!(screen.breakpoints(), [0, 1]);
    // What is gone was above the line, and that place is out of view now.
    screen.cx.simulate_resize(size(px(800.0), px(150.0)));
    scroll(&mut screen, 1.0);
    assert_eq!(places(&mut screen), [(0.0, high - 1.0), (high - 1.0, 1.0)]);
}

#[test]
fn a_problem_has_its_wavy_line_in_each_row_and_one_without_a_text_has_one() {
    let (fake, mut screen) = open(&["a.md"], &empty_folder("wrap"));
    screen.press("ctrl-home down");
    let second = screen.caret() as u32;
    let items = |range| vec![error(0, range, "wrong")];
    report(&fake, &mut screen, "ty", "a.md", items((second - 5, second + 4)));
    assert_eq!(waves(&mut screen), [(0, second as i32 - 5, 5), (1, 0, 4)]);
    report(&fake, &mut screen, "ty", "a.md", items((second, second)));
    assert_eq!(waves(&mut screen), [(1, 0, 1)]);
}

/// A panel takes its room from the text, and larger letters have less of it. Both are other rows for a long line.
#[test]
fn the_view_does_not_creep_when_a_panel_opens_and_closes_or_the_letters_grow_and_shrink() {
    let fake = Fake::with_files(&[("a.md", &"word ".repeat(20_000))]);
    let mut screen = fake.open(&empty_folder("wrap"));
    screen.double_click("tree:a.md");
    fake.settle(&mut screen);
    scroll(&mut screen, 100.0);
    let click = |screen: &mut Screen, place: fn(Bounds<Pixels>) -> Point<Pixels>| {
        let area = screen.cx.debug_bounds("text").unwrap();
        screen.cx.simulate_click(place(area), Modifiers::none());
        screen.caret()
    };
    let corner = |area: Bounds<Pixels>| area.origin + point(px(60.0), px(11.0));
    let before = click(&mut screen, corner);
    let width = |screen: &mut Screen| screen.cx.debug_bounds("text").unwrap().size.width;
    let beside_panel = width(screen.press("alt-1"));
    for _ in 0..3 {
        assert!(width(screen.press("alt-1")) > beside_panel);
        assert_eq!(width(screen.press("alt-1")), beside_panel);
    }
    assert_eq!(click(&mut screen, corner), before);
    // The mouse is there when it turns the wheel.
    let before = click(&mut screen, |area| area.center());
    for _ in 0..3 {
        turn(&mut screen, "text", 4);
        turn(&mut screen, "text", -4);
    }
    assert_eq!(click(&mut screen, |area| area.center()), before);
}

/// In which row of the view the caret is.
fn caret_row(screen: &mut Screen) -> f32 {
    let area = screen.cx.debug_bounds("text").unwrap();
    screen.cx.update(|window, _| {
        let scale = window.scale_factor();
        let quads = window.painted_quads().into_iter().map(|quad| quad.bounds.map(|side| px(side.as_f32() / scale)));
        let mut carets = quads.filter(|quad| quad.size.width == px(2.0) && area.contains(&quad.origin));
        ((carets.next().unwrap().top() - area.top()) / px(22.0)).round()
    })
}

/// The line has hundreds of rows, and the first place is far below the first of them. The next one is in view then.
#[test]
fn a_jump_out_of_view_shows_some_rows_above_its_goal() {
    let text = format!("{}needle {}needle {}\n", "word ".repeat(4000), "word ".repeat(60), "word ".repeat(4000));
    let fake = Fake::with_files(&[("a.md", &text)]);
    let mut screen = fake.open(&empty_folder("wrap"));
    screen.double_click("tree:a.md");
    fake.settle(&mut screen);
    screen.press("ctrl-f").type_text("needle");
    fake.settle(&mut screen);
    screen.press("escape");
    assert_eq!((screen.caret(), caret_row(&mut screen)), (20_006, 6.0));
    screen.press("ctrl-f enter");
    fake.settle(&mut screen);
    screen.press("escape");
    assert_eq!(screen.caret(), 20_313);
    assert!(caret_row(&mut screen) > 7.0, "nothing has moved");
}

/// A drag beyond the lower edge goes on through the rows of the same line.
#[test]
fn a_drag_selects_over_rows() {
    let (_, mut screen) = open(&["a.md"], &empty_folder("wrap"));
    let corner = screen.cx.debug_bounds("text").unwrap().origin;
    let place = |row: f32| corner + point(px(60.0), px(22.0 * row + 11.0));
    screen.cx.simulate_mouse_down(place(0.0), MouseButton::Left, Modifiers::none());
    screen.cx.simulate_mouse_move(place(1.0), MouseButton::Left, Modifiers::none());
    screen.cx.simulate_mouse_up(place(1.0), MouseButton::Left, Modifiers::none());
    let selected = screen.caret();
    screen.press("ctrl-home down");
    assert!(selected > screen.caret() && selected < screen.caret() + 10, "the caret is in the second row");
}
