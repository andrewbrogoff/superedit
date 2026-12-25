//! What the editor does by itself with brackets while the user writes code.

use crate::screen::{LINE, Screen};
use gpui::{px, size};
use ui::Language::{self, *};

const ALL: [Language; 8] = [Python, JavaScript, Html, Css, Rust, C, Cpp, Zig];

fn open(language: Language, marked: &str) -> Screen {
    Screen::with(marked, Some(language), size(px(800.0), px(10.0 * LINE)))
}

/// Presses some keys, and then undoes all of it at once.
#[track_caller]
fn check(language: Language, keys: &str, before: &str, after: &str) {
    let mut screen = open(language, before);
    screen.press(keys);
    assert_eq!(screen.marked(), after, "{keys} in {language:?}");
    assert_eq!(screen.press("ctrl-z").marked(), before, "undoing {keys} in {language:?}");
}

#[test]
fn enter_goes_a_level_deeper_after_an_opening_bracket() {
    for language in ALL {
        let unit = if matches!(language, JavaScript | Html | Css) { "  " } else { "    " };
        for bracket in ["(", "‹", "{"] {
            check(language, "enter", &format!(" a{bracket}|b"), &format!(" a{bracket}\n {unit}|b"));
        }
    }
    check(Rust, "enter", "fn a() { |\n", "fn a() { \n    |\n");
    check(Rust, "enter", "if a {\n  b;\n  c {|\n", "if a {\n  b;\n  c {\n    |\n"); // As the lines around it.
    check(Rust, "enter", "fn a() {}|\n", "fn a() {}\n|\n");
    check(Rust, "enter", "{|\n{|\n", "{\n    |\n{\n    |\n");
    Screen::open("a {|").press("enter").shows("a {\n|"); // Plain text.
}

#[test]
fn enter_between_two_brackets_gives_the_closing_one_its_own_line() {
    check(Rust, "enter", "  fn a() {|}\n", "  fn a() {\n      |\n  }\n");
    check(Rust, "enter", "a({ [b| })\n", "a({ \n    |\n})\n");
    check(JavaScript, "enter", "f(‹|›)\r\n", "f(‹\r\n  |\r\n›)\r\n");
    check(Rust, "enter", "a(|}\n", "a(\n    |}\n");
    check(Html, "enter", "<p>|</p>\n", "<p>\n  |\n</p>\n");
    check(JavaScript, "enter", "a = <p>|</p>;\n", "a = <p>\n  |\n</p>;\n");
    check(Html, "enter", "<p>|<br>", "<p>\n|<br>");
    check(Cpp, "enter", "a >|</ b", "a >\n|</ b");
}

#[test]
fn enter_goes_a_level_deeper_after_a_colon_in_python() {
    check(Python, "enter", "def a():|\n", "def a():\n    |\n");
    check(Python, "enter", "if a:\n  b\n  if c: # d|\n", "if a:\n  b\n  if c: # d\n    |\n");
    check(Python, "enter", "a = 'b:|'\n", "a = 'b:\n|'\n");
    check(JavaScript, "enter", "case a:|\n", "case a:\n|\n");
}

#[test]
fn a_bracket_in_a_string_or_a_comment_is_none() {
    for (language, comment) in
        [(Python, "# a (|\n"), (JavaScript, "// a (|\n"), (Rust, "/// a (|\n"), (Html, "<!-- (|-->\n")]
    {
        check(language, "enter", comment, &comment.replace('|', "\n|"));
    }
    for language in [Python, JavaScript, Rust, C, Cpp, Zig] {
        for string in ["a = \"(|\";\n", "a = \"\\n(|\";\n", "a = '(|';\n"] {
            check(language, "enter", string, &string.replace('|', "\n|"));
        }
    }
    check(JavaScript, "enter", "a = /(|)/;\n", "a = /(\n|)/;\n");
    // But code in a string is code.
    check(Python, "enter", "a = f'{b(|)}'\n", "a = f'{b(\n    |\n)}'\n");
    check(JavaScript, "enter", "a = `${b(|)}`\n", "a = `${b(\n  |\n)}`\n");
    // A comment behind the bracket does not matter, but one that began in another line has its own indentation.
    check(Rust, "enter", "a( // b|\n", "a( // b\n    |\n");
    check(Rust, "enter", "a( /* b */ /* c */ |\n", "a( /* b */ /* c */ \n    |\n");
    check(Rust, "enter", "a( /*\nb */|\n", "a( /*\nb */\n|\n");
}

#[test]
fn a_line_below_starts_a_level_deeper_too() {
    check(Rust, "shift-enter", "fn |a() {\n}", "fn a() {\n    |\n}");
    check(Python, "shift-enter", "  if |a:\nb", "  if a:\n      |\nb");
    check(Rust, "shift-enter", "a|(b)\n", "a(b)\n|\n");
}

#[test]
fn a_closing_bracket_goes_back_to_the_line_of_its_opening_one() {
    for language in [JavaScript, Css, Rust, C, Cpp, Zig] {
        check(language, "}", "  a {\n      b {}\n      |\nc", "  a {\n      b {}\n  }|\nc");
    }
    check(Rust, ")", "  a(\n      b(1)\n      |\n", "  a(\n      b(1)\n  )|\n");
    check(JavaScript, "]", "  a = ‹\n      b‹1›,\n      |\n", "  a = ‹\n      b‹1›,\n  ›|\n");
    // A selection is replaced, and each caret has its own bracket.
    check(Rust, "}", "a {\n    [b|\n  c {\n    |\n", "a {\n}|\n  c {\n  }|\n");
    // Brackets in strings and comments do not count.
    check(Rust, "}", "  a {\n    \"{\"; '{' // {\n    |\n", "  a {\n    \"{\"; '{' // {\n  }|\n");
}

#[test]
fn a_closing_bracket_stays_where_it_is_typed_otherwise() {
    check(Rust, "}", "  a {\n    b |\n", "  a {\n    b }|\n");
    check(Rust, "}", "a {}\n    |\n", "a {}\n    }|\n");
    check(Rust, ")", "a {\n    |\n", "a {\n    )|\n");
    check(Python, ")", "a(\n    |\n", "a(\n    )|\n");
    Screen::open("a {\n    |").type_text("}").shows("a {\n    }|");
}
