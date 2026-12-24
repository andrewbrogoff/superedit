//! Moving, selecting, and working with several carets, on the keys of each system.

use crate::screen::{LINE, Screen};
use gpui::{OperatingSystem, px, size};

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
    screen.press("cmd-v enter").shows(" one \n|").press("cmd-alt-up").shows("| one \n|");
    screen.press("escape").shows("| one \n").press("cmd-alt-down").shows("| one \n|");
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
    for keys in ["ctrl-alt-down ctrl-alt-down ctrl-alt-down", "alt-shift-down alt-shift-down alt-shift-down"] {
        Screen::open("abc|de\nf\n\nghijk").press(keys).shows("abc|de\nf|\n|\nghi|jk");
        Screen::open("\n\nabc|de\nf\n\nghijk\n\n\n").press(keys).shows("\n\nabc|de\nf|\n|\nghi|jk\n\n\n");
    }
    for keys in ["ctrl-alt-up ctrl-alt-up", "alt-shift-up alt-shift-up"] {
        Screen::open("abcde\nf\nghi|jk").press(keys).shows("abc|de\nf|\nghi|jk");
    }
}

#[test]
fn no_caret_is_added_above_the_first_line_or_below_the_last() {
    Screen::open("a|bc").press("ctrl-alt-up").shows("a|bc").press("ctrl-alt-down").shows("a|bc");
    Screen::open("a|bc\nd|ef").press("ctrl-alt-up").shows("a|bc\nd|ef").press("ctrl-alt-down").shows("a|bc\nd|ef");
}

#[test]
fn escape_keeps_the_caret_that_was_added_last() {
    Screen::open("a\n|b\nc").press("ctrl-alt-down escape").shows("a\nb\n|c");
    Screen::open("a\n|b\nc").press("ctrl-alt-up escape").shows("|a\nb\nc");
}

#[test]
fn the_view_follows_the_caret_that_was_added_last() {
    let mut screen = Screen::with("ab|\nc\nd\ne\nf", None, size(px(800.0), px(3.0 * LINE)));
    screen.press("ctrl-alt-down ctrl-alt-down ctrl-alt-down");
    assert_eq!(screen.carets(), [(0, 1), (1, 1), (2, 1)], "lines 2 to 4 are in view");
    screen.type_text("x");
    assert_eq!(screen.carets(), [(0, 2), (1, 2), (2, 2)]);
}

#[test]
fn selecting_all_does_not_scroll() {
    let mut screen = Screen::with("|a\nb\nc\nd\ne", None, size(px(800.0), px(3.0 * LINE)));
    screen.press("ctrl-a").shows("[a\nb\nc\nd\ne|");
    assert_eq!(screen.selections(), [(0, 0, 2), (1, 0, 2), (2, 0, 2)]);
}
