//! Scrolling back in a terminal, and selecting and copying its text, with the wheel, the mouse and the keys. The backend is not real.

use crate::terminals::{Story, started};
use crate::text_size::turn;
use gpui::{
    ClipboardItem, InputEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, point, px,
};
use protocol::Event;
use std::ops::RangeInclusive;

const CELL: gpui::Size<Pixels> = gpui::size(px(7.8), px(22.0));
const COPY: &str = if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-shift-c" };

impl Story {
    /// Prints rows with these numbers, and nothing after the last.
    fn count(&mut self, id: u64, numbers: RangeInclusive<usize>) {
        let rows: Vec<_> = numbers.map(|number| format!("row {number}")).collect();
        self.print(id, &format!("\r\n{}", rows.join("\r\n")));
    }

    /// The name that a screen reader says, and the rows.
    fn heard(&mut self) -> (String, Vec<String>) {
        let [_, name, text] =
            self.screen.drawn_fields().into_iter().find(|[role, ..]| role == "Terminal").expect("it is shown");
        (name, text.lines().map(String::from).collect())
    }

    /// Waits until the window shows this row first.
    #[track_caller]
    fn starts_with(&mut self, row: &str) {
        self.until(row, |story| story.heard().1.first().is_some_and(|first| first == row));
    }

    /// Reading the output alone does not mean the window has drawn the cells a press will use.
    fn show_for_selection(&mut self, id: u64, text: &str) {
        self.screen.fields();
        self.print(id, text);
        self.until("the text to select", |story| story.heard().1.join("\r\n") == text);
    }

    /// The middle of the left half of a cell.
    fn cell(&mut self, row: usize, column: usize) -> Point<Pixels> {
        let corner = self.screen.cx.debug_bounds("terminal").unwrap().origin + point(px(18.0), px(4.0));
        corner + point(CELL.width * (column as f32 + 0.25), CELL.height * (row as f32 + 0.5))
    }

    /// Waits until all is done that the thread of the terminal has to do so far. The window goes on without that.
    fn catch_up(&mut self, id: u64) {
        self.print(id, "\x1b[m");
        self.screen.cx.run_until_parked();
    }

    fn turn_wheel(&mut self, rows: f32) {
        let position = self.cell(1, 1);
        let delta = ScrollDelta::Pixels(point(px(0.0), CELL.height * rows));
        self.screen.cx.simulate_event(ScrollEvent { position, delta, ..ScrollEvent::default() });
    }

    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.screen.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        self.screen.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        self.screen.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    }

    fn copied(&mut self, id: u64) -> String {
        self.screen.press_exactly(COPY);
        self.catch_up(id);
        self.screen.cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default()
    }
}

/// A shell that has printed a hundred rows, of which the last ones are in view, and how many those are.
fn with_rows() -> (Story, u64, usize) {
    let (mut story, id) = Story::with_shell();
    story.screen.fields(); // From now on, a screen reader is there.
    story.count(id, 1..=100);
    story.until("the last row", |story| story.heard().1.last().is_some_and(|last| last == "row 100"));
    let rows = story.heard().1.len();
    (story, id, rows)
}

#[test]
fn the_user_scrolls_back_and_new_output_moves_nothing() {
    let (mut story, id, rows) = with_rows();
    let top = |back: usize| format!("row {}", 101 - rows - back);
    assert_eq!(story.heard().0, "Terminal, bash");
    assert!(!story.sees("button:Latest"));
    story.turn_wheel(2.5);
    story.starts_with(&top(2));
    story.turn_wheel(0.5);
    story.starts_with(&top(3));
    assert_eq!(story.heard().0, "Terminal, bash, scrolled back");
    story.count(id, 101..=120);
    assert_eq!(story.heard().1[0], top(3));
    let button = story.screen.cx.debug_bounds("button:Latest").unwrap().center();
    let delta = ScrollDelta::Pixels(point(px(0.0), -CELL.height));
    story.screen.cx.simulate_event(ScrollEvent { position: button, delta, ..ScrollEvent::default() });
    story.starts_with(&top(2));
    story.compose(""); // Some input methods say that all the time.
    story.catch_up(id);
    story.starts_with(&top(2));
    let (from, to) = (story.cell(0, 0), story.cell(0, 3));
    story.drag(from, to);
    story.screen.click("button:Latest");
    story.starts_with(&format!("row {}", 121 - rows));
    assert!(!story.sees("button:Latest"));
    assert_eq!(story.copied(id), "row", "a click on it is none on the text below");
    assert_eq!((story.heard().0.as_str(), story.typed(id)), ("Terminal, bash", String::new()));

    // Typing shows the prompt again, and so do a paste and an input method.
    for act in [
        |story: &mut Story| {
            story.screen.type_text("x");
        },
        |story: &mut Story| story.paste("y"),
        |story: &mut Story| story.compose("ni"),
    ] {
        story.turn_wheel(5.0);
        story.starts_with(&format!("row {}", 116 - rows));
        act(&mut story);
        story.starts_with(&format!("row {}", 121 - rows));
    }
    assert_eq!(story.typed(id), "xy");
}

#[test]
fn keys_scroll_unless_a_program_has_the_whole_screen() {
    let (mut story, id, rows) = with_rows();
    let last = format!("row {}", 101 - rows);
    story.screen.press_exactly("shift-pageup");
    story.starts_with(&format!("row {}", 101 - 2 * rows));
    story.screen.press_exactly("shift-pagedown");
    story.starts_with(&last);
    story.screen.press_exactly("shift-home");
    story.until("the oldest row", |story| story.heard().1.contains(&"row 1".into()));
    story.screen.press_exactly("shift-end");
    story.starts_with(&last);
    story.screen.press_exactly("ctrl-shift-home");
    assert_eq!(story.typed(id), "\x1b[1;6H", "with others it is for the program");

    // Such as less, which gets the wheel as arrows.
    story.print(id, "\x1b[?1049h");
    story.screen.press_exactly("shift-pageup");
    story.turn_wheel(2.0);
    story.turn_wheel(-1.0);
    story.print(id, "\x1b[?1h");
    story.turn_wheel(-1.0);
    assert_eq!(story.typed(id), "\x1b[1;6H\x1b[5;2~\x1b[A\x1b[A\x1b[B\x1bOB");
    story.print(id, "\x1b[?1007l");
    story.turn_wheel(3.0); // The program wants none of that.
    story.print(id, "\x1b[?1007h");
    story.turn_wheel(0.2);
    story.print(id, "\x1b[?1000h\x1b[?1006h");
    story.turn_wheel(3.0); // It wants to hear of the wheel itself.
    story.print(id, "\x1b[?1000l");
    assert_eq!(story.typed(id).len(), 24);
    assert!(story.inputs(id).iter().all(|input| !input.is_empty()), "a part of a row is nothing yet");

    // What an ended shell has printed can still be read.
    story.say(Event::TerminalEnded { id, code: Some(0), reason: String::new() });
    story.turn_wheel(3.0);
    assert_eq!(story.typed(id).len(), 24);
    story.print(id, "\x1b[?1049l");
    story.screen.press_exactly("shift-home");
    story.until("the oldest row", |story| story.heard().1.contains(&"row 1".into()));
}

#[test]
fn the_scrollbar_covers_half_the_height_when_half_the_rows_are_in_view() {
    let (mut story, id) = Story::with_shell();
    story.screen.fields();
    let area = story.screen.cx.debug_bounds("terminal").unwrap();
    let rows = ((area.size.height - px(4.0)) / CELL.height) as usize;
    // The first row is blank.
    story.count(id, 1..=2 * rows - 1);
    story.starts_with(&format!("row {rows}"));
    let top = point(area.right() - px(10.0), area.center().y);
    let bottom = point(area.right() - px(4.0), area.bottom());
    story.screen.cx.update(|window, _| {
        let expected = gpui::Bounds::from_corners(top, bottom).scale(window.scale_factor());
        let bar = window.painted_quads().into_iter().rfind(|quad| quad.bounds == expected).expect("the lower half");
        assert_eq!(bar.corner_radii, gpui::Corners::all(bar.bounds.size.width * 0.5));
    });
}

#[test]
fn the_scrollbar_can_be_dragged_and_clicked() {
    let (mut story, id, rows) = with_rows();
    let area = story.screen.cx.debug_bounds("terminal").unwrap();
    let bar = |y| point(area.right() - px(7.0), y);
    story.drag(bar(area.bottom() - px(2.0)), bar(area.top() - px(50.0)));
    story.until("the oldest row", |story| story.heard().1.contains(&"row 1".into()));
    story.screen.cx.update(|window, _| {
        let top = point(area.right() - px(10.), area.top()).scale(window.scale_factor());
        assert!(window.painted_quads().iter().any(|quad| quad.bounds.origin == top), "the thumb is at the top");
    });
    story.screen.cx.simulate_mouse_down(bar(area.top() + px(20.0)), MouseButton::Left, Modifiers::none());
    story.screen.cx.simulate_mouse_move(bar(area.top() + px(20.0)), MouseButton::Left, Modifiers::none());
    assert!(story.heard().1.contains(&"row 1".into()));
    story.screen.cx.simulate_mouse_move(bar(area.bottom() + px(9.0)), MouseButton::Left, Modifiers::none());
    story.starts_with(&format!("row {}", 101 - rows));
    story.screen.cx.simulate_mouse_move(bar(area.top()), None, Modifiers::none());
    story.screen.cx.simulate_mouse_move(bar(area.top()), MouseButton::Left, Modifiers::none());
    story.catch_up(id);
    assert!(!story.sees("button:Latest"));
    story.screen.cx.simulate_click(bar(area.center().y), Modifiers::none());
    story.until("the middle", |story| {
        story.heard().1.iter().any(|row| ["row 48", "row 49", "row 50"].contains(&&**row))
    });
    story.screen.cx.simulate_resize(gpui::size(px(700.), px(284.)));
    story.say(Event::TerminalEnded { id, code: Some(0), reason: String::new() });
    let area = story.screen.cx.debug_bounds("terminal").unwrap();
    assert!(area.size.height > px(0.) && area.size.height < px(24.));
    // The terminal hears of its new size on a thread of its own, and until then the bar is that of the old one.
    story.until("the small terminal", |story| story.heard().1.len() <= 1);
    story.drag(point(area.right() - px(7.), area.top() + px(1.)), area.bottom_right());
    story.until("the latest row again", |story| !story.sees("button:Latest"));
}

#[test]
fn what_the_mouse_selects_is_copied() {
    let (mut story, id) = Story::with_shell();
    story.show_for_selection(id, "one two-three\r\n  four\r\nfive");
    story.screen.cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    assert_eq!(story.copied(id), "before", "nothing is selected");
    let (from, to) = (story.cell(0, 4), story.cell(1, 4));
    story.screen.cx.simulate_click(from, Modifiers::shift());
    story.screen.cx.simulate_click(to, Modifiers::shift());
    assert_eq!(story.copied(id), "two-three\n  fo", "the first one begins it");
    story.drag(from + point(CELL.width * 0.5, px(0.0)), to + point(CELL.width * 0.5, px(0.0)));
    assert_eq!(story.copied(id), "wo-three\n  fou", "from the right half of a cell to that of another");
    story.drag(from, to);
    let position = story.cell(2, 2);
    story.screen.cx.simulate_click(position, Modifiers::shift());
    assert_eq!(story.copied(id), "two-three\n  four\nfi");
    story.screen.click_again(from, 1).click_again(from, 2);
    assert_eq!(story.copied(id), "two-three");
    story.screen.click_again(from, 3);
    assert_eq!(story.copied(id), "one two-three");
    story.screen.cx.simulate_click(from, Modifiers::none());
    story.screen.cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    assert_eq!(story.copied(id), "before", "a click selects nothing");
    assert_eq!(story.typed(id), "", "the program gets none of it");
    let (mouse, modifiers) = (&mut story.screen.cx, Modifiers::none());
    mouse.simulate_mouse_down(from, MouseButton::Left, modifiers);
    mouse.simulate_mouse_down(from, MouseButton::Right, modifiers);
    mouse.simulate_mouse_move(from, MouseButton::Right, modifiers);
    mouse.simulate_mouse_up(from, MouseButton::Right, modifiers);
    mouse.simulate_mouse_move(to, MouseButton::Left, modifiers);
    mouse.simulate_mouse_up(to, MouseButton::Left, modifiers);
    assert_eq!(story.copied(id), "two-three\n  fo");
    let margin = point(story.screen.cx.debug_bounds("terminal").unwrap().right() - px(7.0), from.y);
    story.drag(margin, from);
    assert_eq!(story.copied(id), "two-three", "without older rows the scrollbar takes no clicks");
}

#[test]
fn a_later_copy_in_another_tab_supersedes_the_first() {
    let (mut story, first) = Story::with_shell();
    story.show_for_selection(first, "one");
    let (from, to) = (story.cell(0, 0), story.cell(0, 3));
    story.drag(from, to);
    story.screen.press_exactly("ctrl-shift-t");
    let second = story.answer(started());
    story.show_for_selection(second, "two");
    story.screen.cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    let copy_both = |story: &mut Story| {
        story.screen.press("ctrl-tab");
        // Send both requests before the window can take either answer.
        story.screen.cx.update(|window, cx| {
            for key in [COPY, "ctrl-tab", COPY] {
                assert!(window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx));
            }
        });
        story.catch_up(second);
        story.catch_up(first);
        story.screen.cx.read_from_clipboard().unwrap().text().unwrap()
    };
    assert_eq!(copy_both(&mut story), "before", "the second terminal has no selection yet");
    story.drag(from, to);
    assert_eq!(copy_both(&mut story), "two");
}

#[test]
fn a_late_terminal_copy_cannot_overwrite_an_editor_copy_or_cut() {
    use crate::screen::on_this_system;

    for action in ["ctrl-c", "ctrl-x"] {
        let (mut story, id) = Story::with_shell();
        story.show_for_selection(id, "from the shell");
        let (from, to) = (story.cell(0, 0), story.cell(0, 4));
        story.drag(from, to);
        // Focus the editor and copy before the window polls the pending clipboard task.
        story.screen.cx.update(|window, cx| {
            use gpui::Focusable;
            assert!(window.dispatch_keystroke(Keystroke::parse(COPY).unwrap(), cx));
            let editor = story.screen.workspace.read(cx).editor().unwrap().read(cx).focus_handle(cx);
            window.focus(&editor, cx);
            for key in ["ctrl-a", action] {
                let press = Keystroke::parse_with_os(&on_this_system(key), cx.platform_info().os).unwrap();
                assert!(window.dispatch_keystroke(press, cx), "{key}");
            }
        });
        story.catch_up(id);
        assert_eq!(story.screen.cx.read_from_clipboard().unwrap().text().unwrap(), crate::terminals::TEXT, "{action}");
    }
}

/// No more events come while the mouse stays there.
#[test]
fn dragging_beyond_the_edge_scrolls() {
    let (mut story, id, rows) = with_rows();
    let (from, area) = (story.cell(rows - 1, 3), story.screen.cx.debug_bounds("terminal").unwrap());
    let above = point(area.left(), area.top() - px(60.0));
    story.screen.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    story.screen.cx.simulate_mouse_move(above, MouseButton::Left, Modifiers::none());
    story.until("the oldest row", |story| {
        story.screen.wait(50);
        story.heard().1.contains(&"row 1".into())
    });
    let text = story.copied(id);
    story.screen.cx.simulate_mouse_up(above, MouseButton::Left, Modifiers::none());
    assert!(text.trim_start().starts_with("row 1\nrow 2\n") && text.ends_with("\nrow 99\nrow"), "{text}");
    story.screen.press_exactly("shift-end");
    story.screen.wait(500);
    story.starts_with(&format!("row {}", 101 - rows));
}

#[test]
fn hiding_the_terminal_ends_the_drag() {
    let (mut story, id, rows) = with_rows();
    let from = story.cell(rows - 1, 3);
    let above = point(from.x, story.screen.cx.debug_bounds("terminal").unwrap().top() - CELL.height);
    // The keys of the terminal and of another panel, which takes its place.
    for (back, hides) in [(1, "alt-7"), (2, "alt-6")] {
        story.screen.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        story.screen.cx.simulate_mouse_move(above, MouseButton::Left, Modifiers::none());
        // Advance just one tick. Waiting for a frame with the clock running could queue more scrolls.
        story.screen.wait(30);
        let first = format!("row {}", 101 - rows - back);
        story.starts_with(&first);
        story.screen.press(hides);
        story.screen.wait(500);
        story.catch_up(id);
        story.screen.press("alt-7");
        story.starts_with(&first);
    }
}

#[test]
fn a_terminal_that_closes_during_a_drag_leaves_the_other_alone() {
    let (mut story, id, _) = with_rows();
    let (from, to) = (story.cell(0, 0), story.cell(0, 3));
    story.drag(from, to);
    story.screen.press_exactly("ctrl-shift-t");
    story.answer(started());
    story.screen.click("button:Close bash 2");
    story.screen.cx.simulate_mouse_down(to, MouseButton::Left, Modifiers::none());
    story.screen.press("alt-1");
    story.fake.work(&mut story.screen); // The answer comes after the keyboard has left the panel.
    assert!(story.sees("terminal front:bash") && story.sees("keyboard:a"));
    let above = point(from.x, from.y - CELL.height * 3.0);
    story.screen.cx.simulate_mouse_move(above, MouseButton::Left, Modifiers::none());
    story.screen.wait(100);
    story.screen.cx.simulate_mouse_up(above, MouseButton::Left, Modifiers::none());
    story.screen.press("alt-7");
    assert_eq!(story.copied(id), "row");
    assert!(!story.sees("button:Latest"));
}

/// The rows scroll away under a mouse that stays where it is, and nobody has dragged anything.
#[test]
fn a_click_selects_nothing_also_while_more_is_printed_or_another_tab_comes() {
    let (mut story, id, _) = with_rows();
    story.screen.cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    let (place, other) = (story.cell(1, 1), story.cell(2, 5));
    story.screen.cx.simulate_mouse_down(place, MouseButton::Left, Modifiers::none());
    story.count(id, 101..=103);
    story.screen.cx.simulate_mouse_up(place, MouseButton::Left, Modifiers::none());
    assert_eq!(story.copied(id), "before");
    // A hand that trembles while the button is down.
    story.screen.cx.simulate_mouse_down(place, MouseButton::Left, Modifiers::none());
    story.count(id, 104..=106);
    story.screen.cx.simulate_mouse_move(place + point(px(1.0), px(1.0)), MouseButton::Left, Modifiers::none());
    story.screen.cx.simulate_mouse_up(place, MouseButton::Left, Modifiers::none());
    assert_eq!(story.copied(id), "before");
    // A program writes over what is just being selected.
    story.screen.cx.simulate_mouse_down(place, MouseButton::Left, Modifiers::none());
    story.screen.cx.simulate_mouse_move(other, MouseButton::Left, Modifiers::none());
    story.print(id, "\x1b[2J\x1b[H1 %\r\n2 %\r\n3 %\r\n4 %");
    story.catch_up(id);
    story.screen.cx.simulate_mouse_move(place, MouseButton::Left, Modifiers::none());
    story.screen.cx.simulate_mouse_move(other, MouseButton::Left, Modifiers::none());
    story.screen.cx.simulate_mouse_up(other, MouseButton::Left, Modifiers::none());
    assert_eq!(story.copied(id), "before", "only another press selects something else");
    story.screen.press_exactly("ctrl-shift-t");
    let second = story.answer(started());
    story.count(second, 1..=100);
    story.screen.cx.simulate_mouse_down(place, MouseButton::Left, Modifiers::none());
    story.screen.press("ctrl-tab");
    story.screen.cx.simulate_mouse_move(place, MouseButton::Left, Modifiers::none());
    story.screen.cx.simulate_mouse_move(other, MouseButton::Left, Modifiers::none());
    assert_eq!(story.copied(id), "before");
}

/// The window is not drawn anew before the next click comes.
#[test]
fn a_click_can_come_after_the_last_terminal_was_closed() {
    let (mut story, id) = Story::with_shell();
    story.say(Event::TerminalEnded { id, code: Some(1), reason: String::new() });
    let position = story.cell(1, 1);
    story.screen.cx.update(|window, cx| {
        #[cfg(target_os = "linux")]
        cx.write_to_primary(ClipboardItem::new_string("text".into()));
        let close = if cfg!(target_os = "macos") { "cmd-w" } else { "ctrl-shift-w" };
        window.dispatch_keystroke(Keystroke::parse(close).unwrap(), cx);
        for button in [MouseButton::Left, MouseButton::Middle] {
            let press = MouseDownEvent { button, position, click_count: 1, ..MouseDownEvent::default() };
            window.dispatch_event(press.to_platform_input(), cx);
        }
    });
    assert!(!story.sees("terminal"));
}

#[cfg(target_os = "linux")]
#[test]
fn copying_and_releasing_the_mouse_do_not_cancel_each_other() {
    let (mut story, id) = Story::with_shell();
    story.show_for_selection(id, "one");
    let (from, to) = (story.cell(0, 0), story.cell(0, 3));
    story.screen.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    story.screen.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    story.screen.cx.update(|window, cx| {
        assert!(window.dispatch_keystroke(Keystroke::parse(COPY).unwrap(), cx));
        let release = gpui::MouseUpEvent { button: MouseButton::Left, position: to, ..Default::default() };
        window.dispatch_event(release.to_platform_input(), cx);
    });
    story.catch_up(id);
    let primary = story.screen.cx.update(|_, cx| cx.read_from_primary());
    assert_eq!(primary.unwrap().text().unwrap(), "one");
    assert_eq!(story.screen.cx.read_from_clipboard().unwrap().text().unwrap(), "one");
}

#[cfg(target_os = "linux")]
#[test]
fn the_newest_primary_selection_request_wins_across_windows() {
    use crate::{
        fake::Fake,
        screen::{Screen, empty_folder},
    };
    use gpui::{MouseUpEvent, VisualTestContext, size};
    let (mut first, first_id) = Story::with_shell();
    let fake = Fake::default();
    let handle = first.screen.cx.cx.open_window(size(px(2000.), px(600.)), |window, cx| {
        ui::Workspace::new(fake.connect(), empty_folder("another-terminal-selection"), window, cx)
    });
    let screen = Screen {
        cx: VisualTestContext::from_window(handle.into(), &first.screen.cx.cx),
        workspace: handle.root(&mut first.screen.cx.cx).unwrap(),
    };
    let mut second = Story { screen, fake, printed: Default::default() };
    second.screen.open_folder(crate::fake::FOLDER);
    second.fake.work(&mut second.screen);
    if second.sees("button:Trust") {
        second.screen.click("button:Trust");
    }
    second.screen.press("alt-7");
    let second_id = second.answer(started());
    first.show_for_selection(first_id, "one");
    second.show_for_selection(second_id, "two");
    let (from, to, there) = (first.cell(0, 0), first.cell(0, 3), second.cell(0, 0));
    let mods = Modifiers::none();
    first.screen.cx.simulate_mouse_down(from, MouseButton::Left, mods);
    first.screen.cx.simulate_mouse_move(to, MouseButton::Left, mods);
    second.screen.cx.simulate_mouse_down(there, MouseButton::Left, mods);
    first.screen.cx.update(|window, cx| {
        cx.write_to_primary(ClipboardItem::new_string("before".into()));
        let release = |position| MouseUpEvent { button: MouseButton::Left, position, ..Default::default() };
        window.dispatch_event(release(to).to_platform_input(), cx);
        gpui::AnyWindowHandle::from(handle)
            .update(cx, |_, window, cx| window.dispatch_event(release(there).to_platform_input(), cx))
            .unwrap();
    });
    first.catch_up(first_id);
    second.catch_up(second_id);
    assert_eq!(first.screen.cx.update(|_, cx| cx.read_from_primary()).unwrap().text().unwrap(), "before");
}

/// What is selected is there for the middle button in every window, and the clipboard keeps what it has.
#[cfg(target_os = "linux")]
#[test]
fn the_middle_button_pastes_what_is_selected() {
    let (mut story, id) = Story::with_shell();
    story.show_for_selection(id, "one\r\ntwo");
    story.screen.cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    let (from, to) = (story.cell(0, 0), story.cell(0, 3));
    story.drag(from, to);
    story.catch_up(id);
    let middle = |story: &mut Story| {
        story.screen.cx.simulate_mouse_down(from, MouseButton::Middle, Modifiers::none());
        story.screen.cx.simulate_mouse_up(from, MouseButton::Middle, Modifiers::none());
        story.catch_up(id);
    };
    middle(&mut story);
    assert_eq!(story.typed(id), "one");
    assert_eq!(story.screen.cx.read_from_clipboard().unwrap().text().unwrap(), "before");
    story.screen.cx.simulate_click(from, Modifiers::none());
    middle(&mut story);
    assert_eq!(story.typed(id), "oneone", "a click leaves it as it is");
    let end = story.cell(1, 3);
    story.drag(from, end);
    story.catch_up(id);
    middle(&mut story);
    assert!(story.sees("question:Paste 2 lines into bash?"));
    story.screen.click("button:Cancel").fields();
    story.count(id, 1..=100);
    story.until("the last row", |story| story.heard().1.last().is_some_and(|last| last == "row 100"));
    let other = ClipboardItem::new_string("of another program".into());
    story.screen.cx.update(|_, cx| cx.write_to_primary(other.clone()));
    let area = story.screen.cx.debug_bounds("terminal").unwrap();
    story.screen.cx.simulate_click(point(area.right() - px(7.0), area.top()), Modifiers::none());
    story.catch_up(id);
    let selected = story.screen.cx.update(|_, cx| cx.read_from_primary());
    assert_eq!(selected, Some(other), "the scrollbar selects nothing");
}

/// The smallest letters and the largest ones.
#[test]
fn the_mouse_finds_its_place_among_letters_of_another_size() {
    for (size, row) in [(8, 14.0), (32, 54.0)] {
        let (mut story, id, rows) = with_rows();
        let column = 0.6 * size as f32;
        turn(&mut story.screen, "terminal", size - 13);
        story.screen.wait(200);
        story.until("another number of rows", |story| story.heard().1.len() != rows);
        let rows = story.heard().1.len();
        let top = |back: usize| format!("row {}", 101 - rows - back);
        let area = story.screen.cx.debug_bounds("terminal").unwrap();
        assert_eq!(rows, ((area.size.height.as_f32() - 4.0) / row) as usize);
        story.starts_with(&top(0));
        // The middle of the left half of a cell.
        let cell = |line: usize, letter: usize| {
            let place = point(px((letter as f32 + 0.25) * column), px((line as f32 + 0.5) * row));
            area.origin + point(px(18.0), px(4.0)) + place
        };

        story.screen.click_again(cell(rows - 1, 4), 1).click_again(cell(rows - 1, 4), 2);
        assert_eq!(story.copied(id), "100", "{size}");
        story.drag(cell(rows - 2, 1), cell(rows - 1, 5));
        assert_eq!(story.copied(id), "ow 99\nrow 1", "{size}");

        // A touchpad says how far the fingers have moved, and the rows go with them.
        let delta = ScrollDelta::Pixels(point(px(0.0), px(2.0 * row)));
        story.screen.cx.simulate_event(ScrollEvent { position: cell(0, 0), delta, ..Default::default() });
        story.starts_with(&top(2));

        // As many rows beyond the edge as the mouse is.
        story.screen.cx.simulate_mouse_down(cell(0, 3), MouseButton::Left, Modifiers::none());
        let above = point(cell(0, 0).x, area.top() - px(row));
        story.screen.cx.simulate_mouse_move(above, MouseButton::Left, Modifiers::none());
        story.screen.wait(30);
        story.starts_with(&top(3));
        story.screen.cx.simulate_mouse_up(above, MouseButton::Left, Modifiers::none());
        assert_eq!(story.copied(id), format!("{}\nrow", top(3)), "{size}");

        let bar = |y| point(area.right() - px(7.0), y);
        story.drag(bar(area.bottom() - px(8.0)), bar(area.top() - px(50.0)));
        story.until("the oldest row", |story| story.heard().1.contains(&"row 1".into()));
        story.drag(bar(area.top() + px(5.0)), bar(area.bottom() + px(50.0)));
        story.starts_with(&top(0));
    }
}
