//! The commands for writing code, on the keys of each system. The rules for whole lines are tested in the `text` crate.

use crate::screen::{LINE, Screen};
use gpui::{OperatingSystem, px, size};
use text::Buffer;
use ui::Language;

fn open(marked: &str, language: Language) -> Screen {
    Screen::with(marked, Some(language), size(px(800.0), px(10.0 * LINE)))
}

/// Presses a key, and then undoes what it did.
#[track_caller]
fn check(language: Option<Language>, key: &str, before: &str, after: &str) {
    let mut screen = Screen::with(before, language, size(px(800.0), px(10.0 * LINE)));
    screen.press(key);
    assert_eq!(screen.marked(), after, "{key} in {language:?}");
    if screen.text() != screen.press("ctrl-z").text() {
        assert_eq!(screen.marked(), before, "undoing {key} in {language:?}");
    }
}

#[test]
fn each_command_is_on_the_key_that_each_system_uses() {
    let rust = Some(Language::Rust);
    let cases = [
        ("ctrl-d", "cmd-d", "a|\nb\nc", "a\na|\nb\nc"),
        ("ctrl-y", "cmd-backspace", "a|\nb\nc", "|b\nc"),
        ("alt-shift-down", "alt-shift-down", "a|\nb\nc", "b\na|\nc"),
        ("alt-shift-up", "alt-shift-up", "a\nb|\nc", "b|\na\nc"),
        ("ctrl-/", "cmd-/", "  a|\nb", "  // a|\nb"),
        ("shift-enter", "shift-enter", "  a|b\nc", "  ab\n  |\nc"),
        ("enter", "enter", "  a|b\nc", "  a\n  |b\nc"),
        ("tab", "tab", "[a\nb|", "    [a\n    b|"),
        ("shift-tab", "shift-tab", "    a|", "a|"),
        ("alt-j", "ctrl-g", "a [b| b", "a [b| [b|"),
        ("alt-j alt-shift-j", "ctrl-g ctrl-shift-g", "a [b| b", "a [b| b"),
        ("ctrl-w", "alt-up", "ab|c d", "[abc| d"),
        ("ctrl-w ctrl-shift-w", "alt-up alt-down", "ab|c d", "ab|c d"),
    ];
    for (others, mac, before, after) in cases {
        for (os, keys) in
            [(OperatingSystem::Linux, others), (OperatingSystem::Windows, others), (OperatingSystem::Mac, mac)]
        {
            let mut screen = Screen::on(os, before, rust, size(px(800.0), px(200.0)));
            screen.press(keys);
            assert_eq!(screen.marked(), after, "{keys} on {os:?}");
        }
    }
}

#[test]
fn each_language_has_its_own_comments() {
    use Language::*;
    for (language, signs) in
        [(Python, "# "), (JavaScript, "// "), (Rust, "// "), (C, "// "), (Cpp, "// "), (Zig, "// ")]
    {
        check(Some(language), "ctrl-/", "a|", &format!("{signs}a|"));
    }
    check(Some(Rust), "ctrl-/", "/// a|", "a|");
    check(Some(Html), "ctrl-/", "<p>|</p>", "<!-- <p>|</p> -->");
    check(Some(Css), "ctrl-/", "a |{ b: c }", "/* a |{ b: c } */");
    check(None, "ctrl-/", "a|", "a|");
}

#[test]
fn script_and_style_in_html_have_the_comments_of_their_own_language() {
    let page = "<script>\n  a();\n</script>\n<style>\n  b { }\n</style>\n<p>";
    let changed = |line: &str, commented: &str| {
        let caret = |line: &str| format!("{line}|");
        check(Some(Language::Html), "ctrl-/", &page.replace(line, &caret(line)), &page.replace(line, commented));
    };
    changed("  a();", "  // a();|");
    changed("  b { }", "  /* b { } */|");
    changed("<p>", "<!-- <p> -->|");
    changed("</style>", "<!-- </style> -->|");
}

/// Its end sign would also end the comment around it.
#[test]
fn a_line_inside_a_longer_comment_is_left_alone_if_comments_have_an_end() {
    check(Some(Language::Css), "ctrl-/", "/* a\nb|\nc */", "/* a\nb|\nc */");
    check(Some(Language::Html), "ctrl-/", "<!-- a\nb|\nc -->", "<!-- a\nb|\nc -->");
    check(Some(Language::Css), "ctrl-/", "/* a| */", "a|");
}

#[test]
fn tab_indents_as_the_lines_around_do_or_as_is_usual() {
    check(None, "tab", "a\n\tb\n|", "a\n\tb\n\t|");
    check(None, "tab", "a\n  b\n|", "a\n  b\n  |");
    check(None, "tab", "|", "    |");
    check(Some(Language::Python), "tab", "|", "    |");
    check(Some(Language::Html), "tab", "|", "  |");
    check(Some(Language::Rust), "tab", "fn a() {\n\tb\n[c\nd|", "fn a() {\n\tb\n\t[c\n\td|");
    // A selection inside a line is replaced, as by anything else that is typed.
    check(None, "tab", "a[b|c", "a    |c");
}

#[test]
fn the_view_follows_a_moved_line() {
    let mut screen = Screen::with("a|\nb\nc\nd\ne", None, size(px(800.0), px(2.0 * LINE)));
    screen.press("alt-shift-down alt-shift-down alt-shift-down").shows("b\nc\nd\na|\ne");
    assert_eq!(screen.carets(), [(1, 1)]);
}

#[test]
fn a_command_starts_its_own_undo_step() {
    let mut screen = Screen::open("|");
    screen.type_text("a").press("ctrl-d").type_text("b").shows("a\nab|");
    screen.press("ctrl-z").shows("a\na|").press("ctrl-z").shows("a|").press("ctrl-z").shows("|");
}

#[test]
fn occurrences_are_added_one_by_one_and_dropped_in_the_reverse_order() {
    let mut screen = Screen::open("a b1 b |b b");
    screen.press("alt-j").shows("a b1 b [b| b").press("alt-j").shows("a b1 b [b| [b|");
    screen.press("alt-j").shows("a b1 [b| [b| [b|").press("alt-j").shows("a b1 [b| [b| [b|");
    screen.press("alt-shift-j").shows("a b1 b [b| [b|").press("alt-shift-j").shows("a b1 b [b| b");
    screen.press("alt-shift-j").shows("a b1 b [b| b");
    screen.press("alt-j alt-j escape").shows("a b1 [b| b b");
    Screen::open("|a\nb").hold_ctrl().press("ctrl-down").let_go().press("alt-shift-j").shows("|a\nb");
}

#[test]
fn every_caret_selects_its_word_before_others_are_added() {
    Screen::open("ab| c|d\n|").press("alt-j").shows("[ab| [cd|\n|");
    Screen::open(" | a").press("alt-j").shows(" | a");
}

#[test]
fn the_view_follows_the_occurrence_that_was_added() {
    let mut screen = Screen::with("[a|\n\n\n\na", None, size(px(800.0), px(2.0 * LINE)));
    screen.press("alt-j");
    assert_eq!(screen.selections(), [(1, 0, 1)]);
}

const STEPS: &[&str] = &[
    "// é\nfn a() { b(\"one t|wo\", 1); }\n",
    "// é\nfn a() { b(\"one [two|\", 1); }\n",
    "// é\nfn a() { b(\"[one two|\", 1); }\n",
    "// é\nfn a() { b([\"one two\"|, 1); }\n",
    "// é\nfn a() { b[(\"one two\", 1)|; }\n",
    "// é\nfn a() { [b(\"one two\", 1)|; }\n",
    "// é\nfn a() { [b(\"one two\", 1);| }\n",
    "// é\nfn a() [{ b(\"one two\", 1); }|\n",
    "// é\n[fn a() { b(\"one two\", 1); }|\n",
    "[// é\nfn a() { b(\"one two\", 1); }|\n",
    "[// é\nfn a() { b(\"one two\", 1); }\n|",
];

#[test]
fn the_selection_grows_with_the_code_and_shrinks_over_the_same_steps() {
    let mut screen = open(STEPS[0], Language::Rust);
    for step in &STEPS[1..] {
        screen.press("ctrl-w").shows(step);
    }
    screen.press("ctrl-w").shows(STEPS[STEPS.len() - 1]);
    for step in STEPS[..STEPS.len() - 1].iter().rev() {
        screen.press("ctrl-shift-w").shows(step);
    }
    screen.press("ctrl-shift-w").shows(STEPS[0]);
}

#[test]
fn each_selection_grows_and_all_come_back() {
    let mut screen = open("f(|a, |b); c(|d)", Language::JavaScript);
    screen.press("ctrl-w").shows("f([a|, [b|); c([d|)").press("ctrl-w").shows("f[(a, b)|; c[(d)|");
    screen.press("ctrl-shift-w ctrl-shift-w").shows("f(|a, |b); c(|d)");
}

#[test]
fn another_change_of_the_text_or_the_selection_ends_the_steps_back() {
    for (key, after) in [("right", "ab| c"), ("shift-right", "[ab |c"), ("x", "x| c"), ("escape ctrl-z", "[ab| c")] {
        let mut screen = Screen::open("a|b c");
        screen.press("ctrl-w").shows("[ab| c").press(key).shows(after);
        if key != "escape ctrl-z" {
            screen.press("ctrl-shift-w").shows(after);
        }
    }
    // The same selection in another text.
    let mut screen = Screen::open("a|b c");
    screen.press("ctrl-w ctrl-x ctrl-z").shows("[ab| c").press("ctrl-shift-w").shows("[ab| c");
}

#[test]
fn plain_text_grows_by_word_line_and_everything() {
    let mut screen = Screen::open("one\ntw|o three\nfour");
    screen.press("ctrl-w").shows("one\n[two| three\nfour").press("ctrl-w").shows("one\n[two three|\nfour");
    screen.press("ctrl-w").shows("[one\ntwo three\nfour|").press("ctrl-w").shows("[one\ntwo three\nfour|");
}

/// Nobody waits for a large document to be read.
#[test]
fn code_that_is_not_read_yet_grows_like_plain_text() {
    let mut screen = open("f(a|);\ng();", Language::JavaScript);
    screen.at_once(|screen, now| {
        now.key(screen, "x");
        now.key(screen, "ctrl-w");
        now.key(screen, "ctrl-w");
    });
    screen.shows("[f(ax);|\ng();");
}

/// With CR LF, a Rust comment ends between the two, where a selection cannot. Extending must not stop there.
#[test]
fn a_comment_before_cr_lf_is_no_dead_end() {
    let mut screen = open("a();\r\n// o|ne two\r\nb();", Language::Rust);
    screen.press("ctrl-w").shows("a();\r\n// [one| two\r\nb();").press("ctrl-w").shows("a();\r\n[// one two|\r\nb();");
    screen.press("ctrl-w").shows("[a();\r\n// one two\r\nb();|");
}

/// Otherwise one would lose the place one is reading.
#[test]
fn extending_does_not_scroll() {
    let mut screen = Screen::with("a|\nb\nc\nd\ne", None, size(px(800.0), px(2.0 * LINE)));
    screen.press("ctrl-w ctrl-w").shows("[a\nb\nc\nd\ne|");
    assert_eq!(screen.selections(), [(0, 0, 2), (1, 0, 2)]);
}

#[test]
fn a_command_that_makes_the_document_too_large_says_so() {
    let buffer = Buffer::new(&"x".repeat(text::MAX_BYTES / 2 + 1)).unwrap();
    let mut screen = Screen::show(OperatingSystem::Linux, buffer, None, size(px(800.0), px(200.0)));
    screen.press("ctrl-d");
    assert!(screen.cx.has_pending_prompt());
    assert_eq!(screen.text().len(), text::MAX_BYTES / 2 + 1);
}
