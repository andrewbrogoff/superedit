//! Whoever types code without looking at the screen gets what they typed, whatever the editor closes and steps over by itself.

use crate::screen::{LINE, Screen};
use gpui::{EntityInputHandler, px, size};
use proptest::prelude::*;
use std::{collections::HashMap, time::Duration};
use ui::Language::{self, *};

/// Lines in which quotes, brackets and what looks like them stand close together.
const LINES: &[(Language, &[&str])] = &[
    (
        Python,
        &[
            r#"s = "{""#,
            r#"d = {"a": "{", 'b': '}'}"#,
            "x = '{'",
            r#"x = "it's""#,
            r#"f"{a}""#,
            r#"f"{d['a']} {b(c)[1]}""#,
            r#""{}".format(1)"#,
            r##"# ""##,
            r##"x = "a"  # don't (do ["##,
            r#"x = """a (b) "c" d""""#,
            r#"x = rb'\(' + u"" + '' + f''"#,
            r#"print(f"{a!r:>{b}}", end="")"#,
            "x = [(a, b) for a, (b, _) in c.items() if a[0] == {1: (2,)}]",
            r"re.split(r'\s*\(', x)",
            r#"x = '\'' + "\"" + "\\""#,
        ],
    ),
    (
        JavaScript,
        &[
            r#"s = "{";"#,
            r#"d = {"a": "{", 'b': '}'};"#,
            "x = '{';",
            r#"x = "it's";"#,
            r"const re = /\(\d+\)/;",
            r#"x = /"/g;"#,
            r"x.split(/\(/);",
            r#"x.replace(/"/g, '\\"');"#,
            "x = `${a}`;",
            "x = `a ${b(c)} ${`d ${e}`} f`;",
            "x = gql`a { b(c: \"d\") }`;",
            "x = /(a|[(\"'])+$/.test(b);",
            "}, [open, () => { stop(\"\\\"\") }]);",
            "a = b / (c) / d(\"e\");",
            "return <p className=\"a\">{b(\"c\")}</p>;",
            "x = \"\" + '' + ``;",
            "// don't (do [",
            "/* \"a */ b(c);",
            "a?.[0]?.(b, ...c);",
        ],
    ),
    (
        Rust,
        &[
            r#"let s = "{";"#,
            r#"let d = format!("{{");"#,
            r"let c = '{';",
            r"x.split('(');",
            r#"let q = '"';"#,
            r"let c = '\'';",
            r"let c = b'[';",
            r"let c = '\\';",
            r#"let x = match c { '(' => ")", '[' => "]", _ => "" };"#,
            "// (",
            "/// don't \"do",
            r##"let s = r#"a"b"#;"##,
            r#"let s = b"a" == c"b";"#,
            "fn f<'a>(x: &'a [u8], y: &'static str) -> Vec<Option<&'a str>> { x[..(1 + 2)].len() }",
            r#"println!("{}", a["b"][0]);"#,
            "let f = |(a, b): (u8, [u8; 2])| { a };",
            r#"let s = "\"" + "\\";"#,
            "#[derive(Debug, Clone(a))]",
        ],
    ),
    (
        C,
        &[
            r#"char *s = "{";"#,
            "char c = '{';",
            r"char c = '\'';",
            r#"char *s = "it's";"#,
            r#"printf("%d (%s)\n", a[0], "b");"#,
            "// (",
            r#"char *s = L"a" "b" u8"c";"#,
            "int a[2] = {(1), b[(2)]};",
            r#"#include "a.h""#,
            "#define A(b) ((b) + '\"')",
            "/* don't */ f(a);",
        ],
    ),
    (
        Cpp,
        &[
            r#"auto s = "{";"#,
            "auto n = 8'000;",
            r#"auto s = L"a";"#,
            r#"auto s = u8"b";"#,
            r#"auto s = R"(c)";"#,
            "auto c = '(';",
            "auto f = [&](int a) { return b[a](); };",
            "std::vector<int> v{1, (2)};",
            r#"auto s = R"x(a "b" (c))x";"#,
        ],
    ),
    (
        Zig,
        &[
            r#"const s = "{";"#,
            "const c = '{';",
            r"const c = '\'';",
            r#"const s = "it's";"#,
            r#"std.debug.print("{s}\n", .{a});"#,
            "// (",
            r#"const a = [_][]const u8{ "b", "c" };"#,
            r#"const a = @import("std").fs;"#,
            r#"\\don't (do "it"#,
        ],
    ),
    (
        Css,
        &[
            "@media x { a { color: red; } }",
            r#"a[href="x"]:not(.b)::before { content: "\"("; }"#,
            "a { b: url(c.png) var(--d, 'e'); }",
            "/* don't ( */ a { b: calc((1px + 2px) * 3); }",
        ],
    ),
    (
        Html,
        &[
            r#"<a href="x">it's (b) "c"</a>"#,
            "<a href='x' title=\"a 'b' (c)\">{d}</a>",
            "<!-- don't ( -->",
            "<script>x(\"a(\", 'b');</script>",
            "<style>a { b: \"c\"; }</style>",
        ],
    ),
];

/// What stands around the line that is typed.
fn around(language: Language) -> [&'static str; 2] {
    match language {
        Rust => ["fn f() {\n", "\n}\n"],
        C | Cpp => ["void f() {\n", "\n}\n"],
        JavaScript => ["function f() {\n", "\n}\n"],
        Python => ["def f():\n", "\nx = 1\n"],
        _ => ["", "\n"],
    }
}

/// Types a text into one between others. With `at_once`, no key waits until another thread has read the code.
fn type_into(language: Language, [before, after]: [&str; 2], text: &str, at_once: bool) -> String {
    let mut screen = Screen::with(&format!("{before}|{after}"), Some(language), size(px(800.0), px(10.0 * LINE)));
    if at_once {
        screen.at_once(|screen, now| {
            for sign in text.chars() {
                now.editor(screen, |editor, window, cx| {
                    editor.replace_text_in_range(None, &sign.to_string(), window, cx)
                });
            }
        });
    } else {
        screen.type_text(text);
    }
    screen.marked().replace('‹', "[").replace('›', "]")
}

#[test]
fn each_line_comes_out_as_it_was_typed() {
    let mut wrong = String::new();
    for (language, lines) in LINES {
        for line in *lines {
            for parts in [["", ""], around(*language)] {
                for at_once in [false, true] {
                    let result = type_into(*language, parts, line, at_once);
                    let expected = parts.join(&format!("{line}|"));
                    if result != expected {
                        wrong += &format!("{language:?} {at_once} {expected:?}\n       became {result:?}\n");
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

/// Pieces of code over several lines, as their authors would write them.
const PIECES: &[(Language, &str)] = &[
    (
        Python,
        r#"import re

class Reader(Base, metaclass=ABCMeta):
    """Reads "things" (one at a time)."""

    names: dict[str, list[int]] = {"a": [1], 'b': []}

    def __init__(self, path: str = "") -> None:
        self.lines = [line.strip("(\"") for line in open(path)]
        if not self.lines: # don't
            raise ValueError(f"{path!r} has {len(self.lines)} lines")

    def find(self, sign='"'):
        return {
            key: (value, [sign]),
            "other": max(
                1,
                2
            )
        }
x = Reader("a")"#,
    ),
    (
        JavaScript,
        r#"import React, { useEffect } from "react";

export default function Panel({ open, names = ["it's"] }) {
  const [text, setText] = useState("");
  useEffect(() => {
    if (!open || /["'(]/.test(text)) {
      return;
    } else {
      setText(`${names.map((name) => `"${name}"`).join(", ")}`);
    }
  }, [open, () => { stop("\"") }]);
  // Don't (ever) show it.
  return (
    <div className="panel" onClick={() => close({ now: true })}>
      <p>{text}</p>
    </div>
  );
}"#,
    ),
    (
        Rust,
        r#"use std::{fmt, io};

/// Doesn't "read" (yet).
#[derive(Debug, Clone)]
pub struct Reader<'a> {
    text: &'a str,
    signs: Vec<(char, Option<[u8; 2]>)>,
}

impl<'a> Reader<'a> {
    fn next(&mut self) -> Result<char, io::Error> {
        let sign = match self.text.chars().next() {
            Some('(') => ')',
            Some('"' | '\'') => '"',
            _ => return Err(io::Error::other(format!("{{{}}}", self.text))),
        };
        self.signs.iter().filter(|(open, _)| *open == sign).for_each(|one| {
            println!("{one:?}");
        });
        Ok(sign)
    }
}"#,
    ),
    (
        C,
        r#"#include <stdio.h>
#define MAX(a, b) ((a) > (b) ? (a) : (b))

static const char *names[] = {"it's", "(", "\""};

int main(int argc, char **argv) {
    for (int i = 0; i < MAX(argc, 2); i++) {
        if (argv[i][0] == '"' || argv[i][0] == '\'') {
            printf("%s (%d)\n", names[i % 3], (int)sizeof(names));
        }
    }
    return 0; /* don't */
}"#,
    ),
    (
        Cpp,
        r#"#include "reader.h"

namespace a::b {
    template <typename T> class Reader : public Base<T> {
        std::vector<std::pair<int, T>> all{{1, {}}, {2, T(8'000)}};
        auto find(const T &one) {
            auto text = R"(a "b")" + std::string(u8"(");
            return std::find_if(all.begin(), all.end(), [&](auto &other) {
                return other.second == one && text[0] != '(';
            });
        }
    };
}"#,
    ),
    (
        Zig,
        r#"const std = @import("std");

pub fn main() !void {
    const names = [_][]const u8{ "it's", "(" };
    for (names, 0..) |name, index| {
        if (name[0] == '(' or name[0] == '\'') {
            std.debug.print("{s} {d}\n", .{ name, index });
        }
    }
}"#,
    ),
    (
        Css,
        r#"@media (min-width: 10px) {
  a[href="x"]::before {
    content: "it's (";
    width: calc((1px + 2px) * 3);
  }
  /* don't */
}"#,
    ),
    (
        Html,
        r#"<div class="a" title='it"s'>
it's (a) "page"
<script>
x("a(", { b: 'c' });
</script>
</div>"#,
    ),
];

/// Types lines one after the other. The user goes to a closing bracket that has a line of its own already. In Python and between tags,
/// they choose the level themselves if the editor cannot know it.
fn type_lines(language: Language, code: &str) -> String {
    let mut screen = Screen::with("|", Some(language), size(px(800.0), px(10.0 * LINE)));
    for (number, line) in code.lines().enumerate() {
        let wanted = line.trim_start();
        let level = line.len() - wanted.len();
        let (_, behind) = around_caret(&screen);
        let below = behind.split_once('\n').map(|(_, below)| below.trim_start());
        if wanted.starts_with([')', ']', '}']) && below.is_some_and(|below| below.starts_with(&wanted[..1])) {
            screen.press("down end home");
        } else if number > 0 {
            screen.press("enter");
        }
        let depth = |screen: &Screen| around_caret(screen).0.rsplit('\n').next().unwrap().len();
        let is_free = language == Python || line.contains('<') && matches!(language, JavaScript | Html);
        while is_free && !wanted.is_empty() && depth(&screen) != level {
            screen.press(if depth(&screen) > level { "backspace" } else { "tab" });
        }
        screen.type_text(wanted);
    }
    screen.marked().replace('‹', "[").replace('›', "]")
}

/// What stands before and behind the only caret.
fn around_caret(screen: &Screen) -> (String, String) {
    let (text, marked) = (screen.text(), screen.marked().replace('‹', "[").replace('›', "]"));
    let caret = text.bytes().zip(marked.bytes()).take_while(|(one, other)| one == other).count();
    (text[..caret].into(), text[caret..].into())
}

#[test]
fn a_piece_of_code_comes_out_as_it_was_typed() {
    for (language, code) in PIECES {
        let result = type_lines(*language, code);
        assert!(result == format!("{code}|"), "{language:?} became\n{result}");
    }
}

/// Presses keys and types texts in turn, beginning with keys.
#[track_caller]
fn check(language: Language, before: &str, steps: &[&str], after: &str) {
    let mut screen = Screen::with(before, Some(language), size(px(800.0), px(10.0 * LINE)));
    for (number, step) in steps.iter().enumerate() {
        match *step {
            "" => {}
            "pause" => drop(screen.wait(Duration::from_secs(2))),
            step if number % 2 == 0 => drop(screen.press(step)),
            step => drop(screen.type_text(step)),
        }
    }
    assert_eq!(screen.marked(), after, "{steps:?} in {before:?}");
}

/// Only a sign that is still needed there is stepped over.
#[test]
fn a_sign_is_added_where_one_is_missing() {
    check(Rust, "foo(bar(1|), g(2));", &["", ")"], "foo(bar(1)|, g(2));");
    check(Rust, "foo(bar(1|), g(2);", &["", ")"], "foo(bar(1)|), g(2);");
    check(Rust, "{ foo(bar(1|) }", &["", ")"], "{ foo(bar(1)|) }");
    check(Rust, "foo(bar(1|) + \"(\");", &["", ")"], "foo(bar(1)| + \"(\");");
    check(Rust, "a|);", &["", ")"], "a)|);");
    check(JavaScript, "a = \"b '|' c\";", &["", "'"], "a = \"b ''|' c\";");
    check(JavaScript, "// \"a|\"", &["", "\""], "// \"a\"|\"");
}

/// Not all of a document is searched for one key. If the opening bracket is too far away, the closing one there is believed.
#[test]
fn an_opening_bracket_can_be_far_away() {
    let far = "a;\n".repeat(20_000);
    check(Rust, &format!("b {{\n{far}|}}"), &["", "}"], &format!("b {{\n{far}}}|"));
    check(Rust, &format!("b(c, (|)); {far}"), &["", ")"], &format!("b(c, ()|); {far}"));
    // All carets share the search, so with a second one the bracket is too far away to take its indentation.
    let near = "a;\n".repeat(5_000);
    check(Rust, &format!("b {{\n{near}  |"), &["", "}"], &format!("b {{\n{near}}}|"));
    check(Rust, &format!("|\nb {{\n{near}  |"), &["", "}"], &format!("}}|\nb {{\n{near}  }}|"));
}

/// There is no difference between a bracket that the editor has closed and any other.
#[test]
fn coming_back_to_a_bracket_or_a_text_changes_nothing() {
    check(JavaScript, "if (a|) {", &["", " && b(c))"], "if (a && b(c))| {");
    check(JavaScript, "foo(\"a|\")", &["", "\""], "foo(\"a\"|)");
    check(JavaScript, "‹1, 2|›", &["", ", 3]"], "‹1, 2, 3›|");
    check(Python, "|", &["", "foo(a", "end home end left", ", b)"], "foo(a, b)|");
    check(Python, "[abc|", &["", "(", "right", ")"], "(abc)|");
    check(Rust, "foo(bar(1|);", &["", ")"], "foo(bar(1)|);");
    check(Rust, "\"b\\|\"", &["", "\""], "\"b\\\"|\"");
    check(Rust, "r\"b\\|\";", &["", "\""], "r\"b\\\"|;");
    check(C, "a = |;", &["", "''"], "a = ''|;");
    check(Python, "\"\"\"b|\"\"\"", &["", "\"\"\""], "\"\"\"b\"\"\"|");
    check(JavaScript, "|", &["", "( x", "pause", ")"], "( x)|");
    check(JavaScript, "|", &["", "( x", "pause", ")", "ctrl-z"], "|");
    check(Rust, "|", &["", "f(", "backspace ctrl-z", ")"], "f()|");
    check(Rust, "|", &["", "f(", "ctrl-z ctrl-shift-z", ")"], "f()|");
    // One caret steps over its bracket, and the other one types one.
    let mut screen = Screen::with("|\n", Some(Rust), size(px(800.0), px(10.0 * LINE)));
    screen.type_text("f(").hold_ctrl().press("ctrl-down").let_go().type_text(")").shows("f()|\n)|");
    screen.press("ctrl-z").shows("f(|)\n|");
}

#[test]
fn a_closing_bracket_in_its_own_line_finds_its_place() {
    let typed = ["", "foo(a,", "enter", "b", "enter", ");"];
    check(Rust, "fn f() {\n    |\n}", &typed, "fn f() {\n    foo(a,\n    b\n    );|\n}");
    let typed = ["", "a {color: red;", "enter", "}"];
    check(Css, "@media x {\n  |\n}", &typed, "@media x {\n  a {color: red;\n  }|\n}");
    check(Rust, "|", &["", "{", "enter", "x;", "down end home", "}"], "{\n    x;\n}|");
    check(Rust, "a {\n        |}", &["", "}"], "a {\n}|");
    // It moves without a new sign, and Undo moves it back.
    check(Rust, "a {\n        |}", &["", "}", "ctrl-z"], "a {\n        |}");
}

/// One statement with random strings and brackets in it. It is code that the language allows, because in other code the reader of the
/// code can take a quote for the end of a string that is its beginning.
fn statement(language: Language) -> impl Strategy<Value = String> {
    let mut words = vec!["a", "1", "é", r#""""#, r#""it's""#, r#"" (""#, r#""\"} ""#, "a + b", r#"a + "{" + b"#];
    words.extend(match language {
        Python => &["'('", r"'\''", "''", r#"f"{a} (""#, r#"f'{a["b"]}'"#, r#"rb'"'"#, r#""""a "b" [""""#][..],
        JavaScript => &["'('", r"'\''", "''", r#"`${a} (${b("c")}`"#, "``", r#"gql`"`"#, r#"/["(]\//"#],
        Rust => &["'('", r"'\''", r#"b"[""#, r#"b'"'"#, r##"r#""a""#"##, "a as &'a b"],
        C | Cpp => &["'('", r"'\''", r#"L"(""#, r#"u8"""#],
        Zig => &["'('", r"'\''", r#"'"'"#],
        _ => &["'('", r"'\''", "''"],
    });
    let brackets: &[[&str; 2]] = match language {
        Python => &[["f(", ")"], ["[", "]"], ["a[", "]"], ["{", "}"], ["{b: [", "]}"]],
        JavaScript => &[["f(", ")"], ["[", "]"], ["a[f(", ")]"], ["{ b: [", "] }"], ["(a) => { f(", "); }"]],
        Rust => &[["f(", ")"], ["[", "]"], ["a[f(", ")]"], ["{ f(", ") }"], ["A { b: (", ") }"], ["|a| [", "]"]],
        C => &[["f(", ")"], ["a[f(", ")]"], ["(A[]){", "}"]],
        Cpp => &[["f(", ")"], ["a[f(", ")]"], ["A{", "}"], ["[&](int a) { return f(", "); }"]],
        Zig => &[["f(", ")"], ["a[f(", ")]"], [".{", "}"], [".{ .b = f(", ") }"]],
        _ => &[["f(", ")"]],
    };
    let [start, end] = match language {
        Python => ["x = ", ""],
        Rust => ["let x = ", ";"],
        Zig => ["const x = ", ";"],
        Css => ["a { b: ", "; }"],
        _ => ["x = ", ";"],
    };
    let word = prop::sample::select(words).prop_map(String::from);
    word.prop_recursive(4, 24, 4, move |inner| {
        let inside = prop::collection::vec(inner, 0..4).prop_map(|parts| parts.join(", "));
        (prop::sample::select(brackets), inside).prop_map(|(around, inside)| around.join(&inside))
    })
    .prop_map(move |value| [start, end].join(&value))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// Backspace takes back a letter, and Undo more, but what is typed again then comes out as it should.
    #[test]
    fn random_code_comes_out_as_it_was_typed(
        (language, code) in prop::sample::select(vec![Python, JavaScript, Rust, C, Cpp, Zig, Css])
            .prop_flat_map(|language| (Just(language), statement(language))),
        others in prop::collection::vec(0..60usize, 1..200),
    ) {
        let mut screen = Screen::with("|", Some(language), size(px(800.0), px(10.0 * LINE)));
        // How much of the code is typed when the screen looks like this.
        let mut seen = HashMap::from([(screen.marked(), 0)]);
        let mut others = others.into_iter();
        let mut typed = 0;
        while let Some(sign) = code[typed..].chars().next() {
            match others.next() {
                Some(0 | 1) if typed > 0 => {
                    screen.press("backspace");
                    typed = code[..typed].char_indices().last().unwrap().0;
                }
                Some(2) if typed > 0 => {
                    screen.press("ctrl-z");
                    typed = seen[&screen.marked()];
                }
                Some(3) => drop(screen.wait(Duration::from_secs(2))),
                _ => {
                    screen.type_text(&sign.to_string());
                    typed += sign.len_utf8();
                }
            }
            let expected = with_signs(&code[..typed]) + "|";
            prop_assert!(screen.marked().starts_with(&expected), "{:?}: {} instead of {}", language, screen.marked(), expected);
            seen.insert(screen.marked(), typed);
        }
        prop_assert_eq!(screen.marked(), with_signs(&code) + "|", "{:?}", language);
    }
}

/// In marked texts, `[` stands for a selection.
fn with_signs(code: &str) -> String {
    code.replace('[', "‹").replace(']', "›")
}
