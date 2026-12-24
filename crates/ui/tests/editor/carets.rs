//! Moving, selecting, and working with several carets, on the keys of each system.

use crate::screen::{LINE, Screen};
use gpui::{Focusable, Modifiers, OperatingSystem, px, size};

const START: &str = "one two\nthree four| five\n\nsix";

#[track_caller]
fn check(os: OperatingSystem, cases: &[(&str, &str, &str)]) {
    for (key, moved, extended) in cases {
        for (key, expected) in [(key.to_string(), moved), (format!("shift-{key}"), extended)] {
            let mut screen = Screen::on(os, START, None, size(px(800.0), px(2.0 * LINE)));
            screen.press(&key);
            assert_eq!(screen.marked(), **expected, "{key} on {os:?}");
        }
    }
}

const EVERYWHERE: &[(&str, &str, &str)] = &[
    ("left", "one two\nthree fou|r five\n\nsix", "one two\nthree fou|r] five\n\nsix"),
    ("right", "one two\nthree four |five\n\nsix", "one two\nthree four[ |five\n\nsix"),
    ("up", "one two|\nthree four five\n\nsix", "one two|\nthree four] five\n\nsix"),
    ("down", "one two\nthree four five\n|\nsix", "one two\nthree four[ five\n|\nsix"),
    ("home", "one two\n|three four five\n\nsix", "one two\n|three four] five\n\nsix"),
    ("end", "one two\nthree four five|\n\nsix", "one two\nthree four[ five|\n\nsix"),
    ("pageup", "one two|\nthree four five\n\nsix", "one two|\nthree four] five\n\nsix"),
    ("pagedown", "one two\nthree four five\n\nsix|", "one two\nthree four[ five\n\nsix|"),
];

#[test]
fn the_motions_are_on_the_keys_that_linux_and_windows_use() {
    let keys = [
        ("ctrl-left", "one two\nthree |four five\n\nsix", "one two\nthree |four] five\n\nsix"),
        ("ctrl-right", "one two\nthree four five|\n\nsix", "one two\nthree four[ five|\n\nsix"),
        ("ctrl-home", "|one two\nthree four five\n\nsix", "|one two\nthree four] five\n\nsix"),
        ("ctrl-end", "one two\nthree four five\n\nsix|", "one two\nthree four[ five\n\nsix|"),
    ];
    for os in [OperatingSystem::Linux, OperatingSystem::Windows] {
        check(os, EVERYWHERE);
        check(os, &keys);
    }
}

#[test]
fn the_motions_are_on_the_keys_that_a_mac_uses() {
    check(OperatingSystem::Mac, EVERYWHERE);
    let keys = [
        ("alt-left", "one two\nthree |four five\n\nsix", "one two\nthree |four] five\n\nsix"),
        ("alt-right", "one two\nthree four five|\n\nsix", "one two\nthree four[ five|\n\nsix"),
        ("cmd-left", "one two\n|three four five\n\nsix", "one two\n|three four] five\n\nsix"),
        ("cmd-right", "one two\nthree four five|\n\nsix", "one two\nthree four[ five|\n\nsix"),
        ("cmd-up", "|one two\nthree four five\n\nsix", "|one two\nthree four] five\n\nsix"),
        ("cmd-down", "one two\nthree four five\n\nsix|", "one two\nthree four[ five\n\nsix|"),
    ];
    check(OperatingSystem::Mac, &keys);
}

#[test]
fn a_mac_uses_command_for_commands_and_option_for_words() {
    let mut screen = Screen::on(OperatingSystem::Mac, "one two|", None, size(px(800.0), px(200.0)));
    screen.press("alt-backspace").shows("one |").press("cmd-z").shows("one two|").press("cmd-shift-z").shows("one |");
    screen.press("cmd-a").shows("[one |").press("cmd-c right cmd-v").shows("one one |");
    screen.press("home alt-delete").shows("| one ").press("cmd-a cmd-x").shows("|");
    screen.press("cmd-v enter").shows(" one \n |");
}

#[test]
fn a_page_is_what_fits_in_the_window_and_at_least_one_line() {
    let numbers: String = (0..10).map(|number| format!("{number}\n")).collect();
    for (height, line) in [(5.0, 5), (5.9, 5), (0.5, 1)] {
        let mut screen = Screen::with(&format!("|{numbers}"), None, size(px(800.0), px(height * LINE)));
        screen.press("pagedown").shows(&numbers.replace(&line.to_string(), &format!("|{line}")));
        screen.press("pageup").shows(&format!("|{numbers}"));
    }
}

#[test]
fn a_caret_is_added_in_the_same_column_also_past_a_shorter_line() {
    let down = "ctrl-down ctrl-down ctrl-down";
    Screen::open("abc|de\nf\n\nghijk").hold_ctrl().press(down).shows("abc|de\nf|\n|\nghi|jk");
    Screen::open("\n\nabc|de\nf\n\nghijk\n\n\n").hold_ctrl().press(down).shows("\n\nabc|de\nf|\n|\nghi|jk\n\n\n");
    Screen::open("abcde\nf\nghi|jk").hold_ctrl().press("ctrl-up ctrl-up").shows("abc|de\nf|\nghi|jk");
}

#[test]
fn no_caret_is_added_above_the_first_line_or_below_the_last() {
    Screen::open("a|bc").hold_ctrl().press("ctrl-up").shows("a|bc").press("ctrl-down").shows("a|bc");
    Screen::open("a|bc\nd|ef").hold_ctrl().press("ctrl-up").shows("a|bc\nd|ef").press("ctrl-down").shows("a|bc\nd|ef");
}

#[test]
fn escape_keeps_the_caret_that_was_added_last() {
    Screen::open("a\n|b\nc").hold_ctrl().press("ctrl-down").let_go().press("escape").shows("a\nb\n|c");
    Screen::open("a\n|b\nc").hold_ctrl().press("ctrl-up").let_go().press("escape").shows("|a\nb\nc");
}

#[test]
fn the_view_follows_the_caret_that_was_added_last() {
    let mut screen = Screen::with("ab|\nc\nd\ne\nf", None, size(px(800.0), px(3.0 * LINE)));
    screen.hold_ctrl().press("ctrl-down ctrl-down ctrl-down").let_go();
    assert_eq!(screen.carets(), [(0, 1), (1, 1), (2, 1)], "lines 2 to 4 are in view");
    screen.type_text("x");
    assert_eq!(screen.carets(), [(0, 2), (1, 2), (2, 2)]);
}

/// Each system has its own key for this, and the other key does nothing.
#[test]
fn up_and_down_add_carets_only_while_a_key_is_held_that_was_pressed_twice() {
    let (ctrl, option) = (Modifiers::control(), Modifiers::alt());
    for (os, key, name, other, other_name) in [
        (OperatingSystem::Linux, ctrl, "ctrl", option, "alt"),
        (OperatingSystem::Windows, ctrl, "ctrl", option, "alt"),
        (OperatingSystem::Mac, option, "alt", ctrl, "ctrl"),
    ] {
        let mut screen = Screen::on(os, "a\nb\n|c\nd\ne", None, size(px(800.0), px(200.0)));
        let (up, down) = (format!("{name}-up"), format!("{name}-down"));
        screen.holds(other).holds(Modifiers::none()).holds(other);
        screen.press(&format!("{other_name}-up")).holds(Modifiers::none()).shows("a\nb\n|c\nd\ne");
        // On a Mac, this also extends the selection, and `home` takes that back.
        screen.holds(key).press(&up).holds(Modifiers::none()).press("home").shows("a\nb\n|c\nd\ne");

        screen.holds(key).holds(Modifiers::none()).holds(key);
        screen.press(&up).press(&down).press(&up).shows("|a\n|b\n|c\n|d\ne");
        // Another key does not end it, but letting go of this one does, even if the other one is still held.
        screen.holds(key | Modifiers::shift()).holds(key).press(&down).shows("|a\n|b\n|c\n|d\n|e");
        screen.press("escape").shows("a\nb\nc\nd\n|e");
        screen.holds(key | Modifiers::shift()).holds(Modifiers::shift()).holds(Modifiers::none());
        screen.holds(key).press(&up).press("home").shows("a\nb\nc\nd\n|e");
    }
}

/// The key can be let go where this window does not hear of it.
#[test]
fn losing_the_keyboard_ends_the_adding_of_carets() {
    let lose_focus: fn(&mut Screen) = |screen| {
        let focus = screen.cx.read(|cx| screen.editor.focus_handle(cx));
        screen.cx.update(|window, cx| window.blur(cx));
        screen.cx.run_until_parked();
        screen.cx.update(|window, cx| window.focus(&focus, cx));
    };
    let lose_window: fn(&mut Screen) = |screen| {
        screen.cx.deactivate_window();
        screen.cx.update(|window, _| window.activate_window());
    };
    for lose in [lose_focus, lose_window] {
        let mut screen = Screen::open("a\nb\n|c");
        screen.cx.update(|window, _| window.activate_window());
        screen.cx.run_until_parked();
        screen.hold_ctrl().press("ctrl-up").shows("a\n|b\n|c");
        lose(&mut screen);
        screen.cx.run_until_parked();
        screen.press("ctrl-up").shows("a\n|b\n|c").press("up").shows("|a\n|b\nc");
    }
}

#[test]
fn selecting_all_does_not_scroll() {
    let mut screen = Screen::with("|a\nb\nc\nd\ne", None, size(px(800.0), px(3.0 * LINE)));
    screen.press("ctrl-a").shows("[a\nb\nc\nd\ne|");
    assert_eq!(screen.selections(), [(0, 0, 2), (1, 0, 2), (2, 0, 2)]);
}
