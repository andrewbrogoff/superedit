//! Whoever types code without looking at the screen gets what they typed, whatever the editor closes and steps over by itself.

use crate::screen::{LINE, Screen};
use gpui::{EntityInputHandler, OperatingSystem, px, size};
use proptest::prelude::*;
use std::{
    collections::HashMap,
    ops::Range,
    time::{Duration, Instant},
};
use text::{Buffer, Selection};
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
            "const a = <p>Total (net)</p>;",
            "const A = () => <b>say \"hi\" now</b>;",
            "return <div>{a && <b>Say \"hi\" now</b>}</div>;",
            "return <div>{a ? <b>x (y)</b> : <i>\"z\"</i>}</div>;",
            "x = \"\" + '' + ``;",
            "// don't (do [",
            "/* \"a */ b(c);",
            "a?.[0]?.(b, ...c);",
        ],
    ),
    (
        TypeScript,
        &[
            "const a: string = \"(\";",
            "let a: Array<string> = [\"{\"], b: string[] = ['}'];",
            "function f<T extends string>(a: T, b?: (c: string) => void): a is \"(\" {}",
            "const a = <string>b(\"c\");",
            "type A = `a ${B} (`;",
            "type A = { b: 'c'; d?: \"it's\" | string[]; e: `${string}-f` };",
            "type A<B> = B extends (infer C extends string)[] ? [C, \"(\"] : never;",
            "class A { @b(\"c(\") private readonly d: string = 'e'; }",
            "a = b as const satisfies Record<string, string[]>;",
            "enum A { B = \"(\", C = 'd' }",
            "a = b < c && d > e(\"f\");",
            "a = `b ${c as string} d`;",
            "declare module \"a\" { export const b: string; }",
            "a = b!.c(/\\(/, \"d\");",
        ],
    ),
    (
        Tsx,
        &[
            "const a = <B<string> c=\"d\">it's {e as string}</B>;",
            "const a = <T,>(b: string): T[] => [<b>\"c\" (d)</b>];",
            "const [a, b] = useState<string | null>(\"(\");",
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
            r##"let s = r#"abc"#;"##,
            r##"let s = br#""#;"##,
            r##"let j = r#"{"a": [1, "b"]}"#;"##,
            r##"assert_eq!(s, r#"{"a":1}"#);"##,
            r###"f(cr##"a"# (b" [c)"##, r#"("#);"###,
            r#"let s = b"a" == c"b";"#,
            "fn f<'a>(x: &'a [u8], y: &'static str) -> Vec<Option<&'a str>> { x[..(1 + 2)].len() }",
            r#"println!("{}", a["b"][0]);"#,
            "let f = |(a, b): (u8, [u8; 2])| { a };",
            r#"let s = "\"" + "\\";"#,
            "#[derive(Debug, Clone(a))]",
            "#![allow(a)]",
            r##"if s.starts_with("#") { g(h("user#"), 1); }"##,
            "a(b); // /* c",
            "s.split(')').any(|c| ['(', ')'].contains(&c));",
            r##"f(b')', r#")"#, [']'], /* ) */ '(')"##,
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
            "f(/* a (b */ c);",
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
            "/* a (b */ c { d: \"e\"; }",
            "a { color: red; /* (fallback */ }",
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
        JavaScript | TypeScript | Tsx => ["function f() {\n", "\n}\n"],
        Python => ["def f():\n", "\nx = 1\n"],
        _ => ["", "\n"],
    }
}

/// Opens a document with the caret between two parts.
fn open(language: Language, parts: [&str; 2]) -> Screen {
    let mut buffer = Buffer::new(&parts.concat()).unwrap();
    buffer.set_selections(vec![Selection { anchor: parts[0].len(), head: parts[0].len() }]).unwrap();
    Screen::show(OperatingSystem::Linux, buffer, Some(language), size(px(800.0), px(10.0 * LINE)))
}

/// Replaces a part of the document with a text, key by key and faster than another thread can read the code.
fn type_at_once(screen: &mut Screen, part: Range<usize>, text: &str) {
    screen.at_once(|screen, now| {
        now.editor(screen, |editor, window, cx| {
            editor.replace_text_in_range(Some(part), "", window, cx);
            text.chars().for_each(|sign| editor.replace_text_in_range(None, &sign.to_string(), window, cx));
        });
    });
}

/// Types a text into one between others. With `at_once`, no key waits until another thread has read the code.
fn type_into(language: Language, [before, after]: [&str; 2], text: &str, at_once: bool) -> String {
    let mut screen = open(language, [before, after]);
    if at_once {
        type_at_once(&mut screen, before.len()..before.len(), text);
    } else {
        screen.type_text(text);
    }
    around_caret(&screen).join("|")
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
        TypeScript,
        r#"import type { Price } from "./prices.ts";

@Injectable({ name: "it's" })
export class Basket<T extends Price> implements Iterable<T> {
  private readonly names = new Map<string, T[]>();

  constructor(private limit: number, public label?: string) {}

  find(name: string, by: (one: T) => boolean = () => true): T | undefined {
    const all = this.names.get(name) ?? [];
    if (all.length > this.limit || name === "(") {
      throw new Error(`${name as string} has (${all.length})`);
    }
    return all.find(by)!;
  }
}

type Key = `${"a" | "b"}-${string}`;
declare function parse(text: string, keys: Record<Key, string>): [string, Price];"#,
    ),
    (
        Tsx,
        r#"type Props = { names: string[]; onClose?: (why: "key" | "click") => void };

export const Panel: FC<Props> = ({ names, onClose }) => {
  const [text, setText] = useState<string>("");
  return (
    <List<string> title="Don't" onClick={() => onClose?.("click")}>
      {names.map((name) => <p key={name}>{name as string} (1)</p>)}
    </List>
  );
};"#,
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

/// What a user does next: keys with blanks between them, and then a text.
type Step<'text> = (&'static str, &'text str);

/// Types lines one after the other. The user goes to a closing bracket that has a line of its own already. In Python and between tags,
/// they choose the level themselves if the editor cannot know it. Returns the text, and what the user did.
fn type_lines(language: Language, code: &str) -> (String, Vec<Step<'_>>) {
    let mut screen = Screen::with("|", Some(language), size(px(800.0), px(10.0 * LINE)));
    let mut steps: Vec<Step> = Vec::new();
    let press = |steps: &mut Vec<Step<'_>>, screen: &mut Screen, keys| {
        screen.press(keys);
        steps.push((keys, ""));
    };
    for (number, line) in code.lines().enumerate() {
        let wanted = line.trim_start();
        let level = line.len() - wanted.len();
        let [_, behind] = around_caret(&screen);
        let below = behind.split_once('\n').map(|(_, below)| below.trim_start());
        if wanted.starts_with([')', ']', '}']) && below.is_some_and(|below| below.starts_with(&wanted[..1])) {
            press(&mut steps, &mut screen, "down end home");
        } else {
            press(&mut steps, &mut screen, if number > 0 { "enter" } else { "home" });
        }
        let depth = |screen: &Screen| around_caret(screen)[0].rsplit('\n').next().unwrap().len();
        let is_free = language == Python || line.contains('<') && matches!(language, JavaScript | Tsx | Html);
        while is_free && !wanted.is_empty() && depth(&screen) != level {
            let key = if depth(&screen) > level { "backspace" } else { "tab" };
            press(&mut steps, &mut screen, key);
        }
        screen.type_text(wanted);
        steps.last_mut().unwrap().1 = wanted;
    }
    (around_caret(&screen).join("|"), steps)
}

/// Does all of that before another thread has read the code again.
fn do_quickly(screen: &mut Screen, steps: &[Step]) {
    screen.at_once(|screen, now| {
        for (keys, text) in steps {
            keys.split_terminator(' ').for_each(|key| now.key(screen, key));
            now.editor(screen, |editor, window, cx| {
                text.chars().for_each(|sign| editor.replace_text_in_range(None, &sign.to_string(), window, cx));
            });
        }
    });
}

/// So many lines that it takes too long to read them for a key.
fn many_lines(language: Language) -> String {
    let line = match language {
        Python => "x = 1\n",
        Html => "<p>a</p>\n",
        Css => "a { b: c }\n",
        Zig => "const a = 1;\n",
        _ => "a;\n",
    };
    line.repeat(8_000)
}

/// Opens a document between many lines, does something quickly, and returns what is there then.
fn result_between_many_lines(language: Language, marked: &str, steps: &[Step]) -> String {
    let far = many_lines(language);
    let (before, behind) = marked.split_once('|').unwrap();
    let mut screen = open(language, [&format!("{far}{before}"), &format!("{behind}\n{far}")]);
    do_quickly(&mut screen, steps);
    let [before, behind] = around_caret(&screen);
    // Nothing is behind the caret if it has gone to the end.
    format!("{}|{}", &before[far.len()..], behind.strip_suffix(&format!("\n{far}")).unwrap_or(&behind))
}

/// What stands before and behind the only caret.
fn around_caret(screen: &Screen) -> [String; 2] {
    screen.cx.read(|cx| {
        let buffer = screen.editor.read(cx).buffer();
        let caret = buffer.selections()[0].head;
        [0..caret, caret..buffer.len()].map(|part| buffer.slice(part).unwrap())
    })
}

#[test]
fn a_piece_of_code_comes_out_as_it_was_typed() {
    for (language, code) in PIECES {
        let (result, steps) = type_lines(*language, code);
        assert!(result == format!("{code}|"), "{language:?} became\n{result}");
        let result = result_between_many_lines(*language, "|", &steps);
        assert!(result == format!("{code}|"), "{language:?}, typed quickly, became\n{result}");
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
    check(Rust, "a|);", &["", ")"], "a)|;");
    check(C, "#define A (\nb(1|);", &["", ")"], "#define A (\nb(1)|;");
    check(Rust, "a|);", &["", "("], "a(|);");
    check(Rust, "x = foo|) + 1;", &["", "(a"], "x = foo(a|) + 1;");
    check(C, "a = | b);", &["", "("], "a = (| b);");
    check(C, "a = |; b);", &["", "("], "a = (|; b);");
    check(JavaScript, "f(\n  g(a |)\n);", &["", "("], "f(\n  g(a (|))\n);");
    // One in an unfinished text closes nothing, so the one behind the caret is still needed.
    check(Rust, "f(b'|);", &["", ")"], "f(b')|);");
    for (language, text) in [
        (Rust, "r#\""),
        (Rust, "r\""),
        (Rust, "/* a "),
        (Rust, "/**"),
        (JavaScript, "`"),
        (JavaScript, "/"),
        (Python, "\""),
    ] {
        check(language, &format!("f({text}|);"), &["", ")"], &format!("f({text})|);"));
    }
    // This only divides.
    for division in ["a /b", "a‹0› /b", "1 /b", "a/b"] {
        check(JavaScript, &format!("f({division}|);"), &["", ")"], &format!("f({division})|;"));
        check(JavaScript, &format!("f({division}|;"), &["", ")"], &format!("f({division})|;"));
    }
    check(C, "if (a) {|\n  b();\n}\n", &["backspace", "{"], "if (a) {|\n  b();\n}\n");
    check(C, "f() {\n  if (a) |\n    b();\n  }\n}\n", &["", "{"], "f() {\n  if (a) {|\n    b();\n  }\n}\n");
    check(C, "f() {\n  if (a) |\n    b();\n}\n", &["", "{"], "f() {\n  if (a) {|}\n    b();\n}\n");
    check(JavaScript, "a = \"b '|' c\";", &["", "'"], "a = \"b ''|' c\";");
    for language in [Python, JavaScript, Rust, C, Css, Zig] {
        check(language, "a = \"b|'\"", &["", "'"], "a = \"b'|'\"");
        check(language, "a = \"b'|'\"", &["backspace"], "a = \"b|'\"");
        check(language, "a = \"b\\|\"", &["", "\""], "a = \"b\\\"|\"");
    }
    // Nor the first quote of a text.
    check(Rust, "f(\"a\", b|\"\");", &["", "\""], "f(\"a\", b\"|\"\");");
    check(JavaScript, "|\"\";", &["", "\""], "\"|\"\";");
    // One that is missing in a line does not matter in the lines below.
    for language in [Python, JavaScript, Rust, C] {
        check(language, "x = foo(bar(1)\ny = |\n", &["", "g(2)"], "x = foo(bar(1)\ny = g(2)|\n");
        check(language, "x = foo(bar(1)\ny = g(h(2|)\n", &["", ")"], "x = foo(bar(1)\ny = g(h(2)|)\n");
    }
    check(JavaScript, "f(g(() => {\n  a;\n}|);\n", &["", ")"], "f(g(() => {\n  a;\n})|);\n");
    check(Python, "print(\"abc\\|\")", &["", "\""], "print(\"abc\\\"|\")");
    check(JavaScript, "// \"a|\"", &["", "\""], "// \"a\"|\"");
}

/// This takes about as long as to open the document. Going from the top of the code to each of the brackets takes 200 times longer.
#[test]
fn a_bracket_in_deeply_nested_code_does_not_take_long() {
    let start = Instant::now();
    let mut screen = open(JavaScript, [&"f(".repeat(2_000), &")".repeat(2_000)]);
    let opening = start.elapsed();
    screen.at_once(|screen, now| {
        let start = Instant::now();
        now.key(screen, "(");
        assert!(start.elapsed() < 20 * opening);
    });
}

/// Ten of these keys take less time than to open the document, so none of them reads all of the comment.
#[test]
fn a_bracket_in_a_very_long_comment_does_not_take_long() {
    let start = Instant::now();
    let mut screen = open(C, ["/* a", &[&*" b\n".repeat(1_000_000), "*/"].concat()]);
    let opening = start.elapsed();
    screen.at_once(|screen, now| {
        now.key(screen, "("); // Once, the text is copied for the other thread.
        let start = Instant::now();
        (0..10).for_each(|_| now.key(screen, "("));
        assert!(start.elapsed() < opening);
    });
    assert_eq!(screen.text()[..17], *"/* a((((((((((( b");
}

/// Not all of a document is searched for one key. The tree knows some of the rest. Otherwise the closing bracket there is believed.
#[test]
fn the_other_bracket_can_be_far_away() {
    let far = "a;\n".repeat(20_000);
    check(Rust, &format!("b {{\n{far}|}}"), &["", "}"], &format!("b {{\n{far}}}|"));
    check(Rust, &format!("b(c, (|)); {far}"), &["", ")"], &format!("b(c, ()|); {far}"));
    check(Rust, &format!("a;\nb |\n{far}}}"), &["", "{"], &format!("a;\nb {{|}}\n{far}}}"));
    for (language, start) in [(Rust, "fn b() {"), (C, "int b() {"), (JavaScript, "function b() {")] {
        check(language, &format!("{start}\n{far}a |\n}}"), &["", "{"], &format!("{start}\n{far}a {{|}}\n}}"));
    }
    let near = "a;\n".repeat(5_000);
    check(Rust, &format!("b {{\n{near}  |"), &["", "}"], &format!("b {{\n{near}}}|"));
    check(Rust, &format!("b {{\n{far}  |"), &["", "}"], &format!("b {{\n{far}  }}|"));
    // Several carets share the search.
    let more = "a;\n".repeat(3_000);
    check(Rust, &format!("|\nb {{\n{more}  |"), &["", "}"], &format!("}}|\nb {{\n{more}}}|"));
    check(Rust, &format!("|\nb {{\n{near}  |"), &["", "}"], &format!("}}|\nb {{\n{near}  }}|"));
    let comment = |line| format!("{line};\n/*\n{near}{line}");
    check(Rust, &comment("a |"), &["", "("], &format!("a (|);\n/*\n{near}a (|)"));
    check(Rust, &format!("/*\n{near}a |"), &["", "("], &format!("/*\n{near}a (|"));

    let lines = "x = 1\n".repeat(10_000);
    check(Python, &format!("y = foo(bar(1|)\n{lines}"), &["", ")"], &format!("y = foo(bar(1)|)\n{lines}"));
    check(Python, &format!("y = foo(bar(1|))\n{lines}"), &["", ")"], &format!("y = foo(bar(1)|)\n{lines}"));
    let inside = "    x = 1\n".repeat(10_000);
    let function = |line| format!("def f():\n    y = {line}\n{inside}");
    check(Python, &function("foo(bar(1|)"), &["", ")"], &function("foo(bar(1)|)"));
    check(JavaScript, &format!("y = foo(bar(1|);\n{far}"), &["", ")"], &format!("y = foo(bar(1)|);\n{far}"));
    // The start of the document is far away, but a closing bracket that nothing there has opened is still free.
    check(Python, &format!("{lines}def read|():\n    x\n"), &["delete", "("], &format!("{lines}def read(|):\n    x\n"));
    for language in [Rust, C, JavaScript] {
        let block = |line| format!("{far}{line}\n  a(b);\n  if (c) {{ d; }}\n}}\n{far}");
        check(language, &block("f() |{"), &["delete", "{"], &block("f() {|"));
        let inside = |line| format!("a {{\n{far}{line}\n  a(b);\n}}\n}}\n");
        check(language, &inside("f() |{"), &["delete", "{"], &inside("f() {|"));
    }
    // Many carets behave like one.
    let ten = |line: &str| format!("{line}\n{near}").repeat(10);
    check(JavaScript, &ten("y = foo(bar(1|);"), &["", ")"], &ten("y = foo(bar(1)|);"));
    check(JavaScript, &ten("y = foo(bar(1|));"), &["", ")"], &ten("y = foo(bar(1)|);"));
    // In a long list, also behind a mistake.
    let list = "‹1›,\n".repeat(10_000);
    for start in ["", "} ", "( "] {
        let code = |line| format!("{start}y = ‹{line},\n{list}›;\n");
        check(JavaScript, &code("‹1|›"), &["", "]"], &code("‹1›|"));
    }
}

/// It takes too long to read such a document for each key. Until another thread has done it, only what is near the caret is read.
#[test]
fn quick_typing_between_many_lines_comes_out_as_it_was_typed() {
    let mut wrong = String::new();
    for (language, lines) in LINES {
        let far = many_lines(*language);
        let mut screen = open(*language, [&far, &["\n", &*far].concat()]);
        for line in *lines {
            type_at_once(&mut screen, far.len()..far.len(), line);
            let [before, behind] = around_caret(&screen);
            let result = format!("{}|{}", &before[far.len()..], behind.strip_suffix(&far).unwrap());
            if result != format!("{line}|\n") {
                wrong += &format!("{language:?} {line:?} became {result:?}\n");
            }
            type_at_once(&mut screen, far.len()..far.len() + result.len() - 2, "");
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

/// The other thread has read the document, and then a few signs change what the code around them is.
#[test]
fn quick_typing_between_many_lines_sees_what_is_around_it() {
    #[track_caller]
    fn check(language: Language, before: &str, steps: &[Step], after: &str) {
        assert_eq!(result_between_many_lines(language, before, steps), after, "{steps:?} in {before:?}");
    }
    // Whoever types slowly gets the closing signs too.
    check(Python, "|", &[("", "a(b(")], "a(b(|))");
    check(Rust, "|", &[("", "a(\"")], "a(\"|\")");
    check(C, "char c = '|';", &[("", "a'")], "char c = 'a'|;");
    check(Rust, "let s = |\"C:\\\";", &[("", "r"), ("end left left", "\"")], "let s = r\"C:\\\"|;");
    check(Python, "s = |\"{n}\"", &[("", "f"), ("end left left", "(")], "s = f\"{n(|)}\"");
    check(Python, "s = f|\"{n }\"", &[("backspace end left left", "(")], "s = \"{n (|}\"");
    check(Python, "| a()", &[("", "#"), ("end left backspace", "")], "# a|)");
    check(Python, "|a(", &[("", "#"), ("end enter", "")], "#a(\n|");
    check(Rust, "|", &[("", "x"), ("ctrl-end", "f(a.b(), '\"')")], &format!("x\n{}f(a.b(), '\"')|", many_lines(Rust)));
    // The other bracket is in another line.
    for language in [Python, JavaScript, Rust, C] {
        check(language, "f(\n    |)", &[("", "g(1)")], "f(\n    g(1)|)");
        check(language, "f(|\n)", &[("", "g(1, ")], "f(g(1, |)\n)");
        check(language, "f(|);", &[("", &"a".repeat(3_000)), ("", "g(1)")], &format!("f({}g(1)|);", "a".repeat(3_000)));
    }
    check(
        Rust,
        "|",
        &[("", "{"), ("enter", "a {"), ("enter", "b = \"{\";"), ("down end home", "}"), ("down end home", "}")],
        "{\n    a {\n        b = \"{\";\n    }\n}|",
    );
    check(C, "a {\n    |\n", &[("", "b('{');"), ("enter", "}")], "a {\n    b('{');\n}|\n");
    // The line begins or ends in a text.
    check(Python, "x = \"\"\"s\nt\"\"\"; |", &[("", "f(\"a\")")], "x = \"\"\"s\nt\"\"\"; f(\"a\")|");
    check(C, "/*\n a */ |", &[("", "f(\"a\")")], "/*\n a */ f(\"a\")|");
    check(Rust, "/* a\n|\n*/", &[("", "b (\"c")], "/* a\nb (\"c|\n*/");
    check(Python, "|", &[("", "\"\"\"a"), ("enter", "b('c')")], "\"\"\"a\nb('c')|\"\"\"");
    check(C, "|", &[("", "/* a"), ("enter", "b (\"c")], "/* a\nb (\"c|");
    check(
        JavaScript,
        "a = <div>\n    {|}\n</div>;",
        &[("", "f(\"x\", '')")],
        "a = <div>\n    {f(\"x\", '')|}\n</div>;",
    );
    check(JavaScript, "a = `b ${|}\nc`;", &[("", "x(")], "a = `b ${x(|)}\nc`;");
    // Or it is in a text that is too long to be read for a key.
    let long = |line: &str| line.repeat(900);
    let tags = |line| format!("a = <div>\n{0}    {{{line}}}\n{0}</div>;", long("    <i>value</i>\n"));
    check(JavaScript, &tags("|"), &[("", "f(\"x\", '')")], &tags("f(\"x\", '')|"));
    let string = |line| format!("f\"\"\"a\n{0}{{{line}}}\n{0}\"\"\"", long("some value or other\n"));
    check(Python, &string("|"), &[("", "f(d['k'], \"\")")], &string("f(d['k'], \"\")|"));
    let comments = |line| format!("/*\n{0}*/ {line}; /*\n{0}*/", long("a comment (with \"some\n"));
    check(C, &comments("|"), &[("", "f(\"x\", ')')")], &comments("f(\"x\", ')')|"));
    check(
        C,
        &comments("a").replacen("with", "|with", 1),
        &[("", "(\"")],
        &comments("a").replacen("with", "(\"|with", 1),
    );
    check(JavaScript, "a = `b\n${|}`;", &[("", "f(\"x\")")], "a = `b\n${f(\"x\")|}`;");
    check(Python, "f\"\"\"a\n{|}\"\"\"", &[("", "d['k']")], "f\"\"\"a\n{d['k']|}\"\"\"");
}

/// Each caret knows its own line, also if there are several in it.
#[test]
fn quick_typing_between_many_lines_works_with_several_carets() {
    let far = many_lines(Rust);
    let text = |typed: &str| format!("{far}a({typed}|, {typed}|);\nb = c({typed}|);\n{far}d({typed}|);\n");
    let mut screen = Screen::with(&text(""), Some(Rust), size(px(800.0), px(10.0 * LINE)));
    do_quickly(&mut screen, &[("", "f(\"(\", ')', g(1))")]);
    assert!(screen.marked() == text("f(\"(\", ')', g(1))"), "{}", &screen.marked()[far.len()..far.len() + 100]);
}

/// So many changes at once are too much for a tree. Until the document is read again, each caret only knows its own line.
#[test]
fn quick_typing_with_a_thousand_carets_comes_out_as_it_was_typed() {
    let check = |language, before: &str, typed: &str, behind: &str| {
        let text = |typed| format!("{before}{typed}|{behind}\n").repeat(1_000);
        let mut screen = Screen::with(&text(""), Some(language), size(px(800.0), px(10.0 * LINE)));
        do_quickly(&mut screen, &[("", typed)]);
        assert!(screen.marked() == text(typed), "{language:?} {}", &screen.marked()[..100]);
    };
    for language in [Python, JavaScript, Rust] {
        check(language, "delta = f(", "now(\")\")", " - MAX_REQUEST_TIMEOUT)");
    }
    check(Python, "f(\n    other_argument,\n    ", "now()", ")");
    // The closing one is there already, as after a deleted name. The braces show that it belongs to nothing else.
    check(Rust, "{ ", "f(", ") }");
    // The comment ends before the next line, which no caret is in.
    check(Rust, "f(", "g()", " // (a)\n)");
}

/// While the other thread reads, the user goes on typing. Its tree still says that the line begins in a text.
#[test]
fn a_text_over_several_lines_is_seen_without_a_pause_in_typing() {
    let far = many_lines(Python);
    let mut screen = open(Python, [&far, &["\n", &*far].concat()]);
    for sign in ["\"", "\"", "\"", "\n"].into_iter().chain(["b"; 40]).chain(["("]) {
        screen.before_a_step(|screen, now| {
            now.editor(screen, |editor, window, cx| editor.replace_text_in_range(None, sign, window, cx));
        });
    }
    let [before, behind] = around_caret(&screen);
    assert!(before.ends_with("bbb(") && behind.starts_with("\"\"\"\n"), "{:?}", &behind[..6]);
}

/// Some of the pieces cut out of finished code go wrong when they are typed again. Mostly, the cut goes through a text: its rest looks
/// like code, and the code behind it like a text. These two are known, and there may be no others.
#[test]
fn a_piece_that_is_typed_again_comes_out_as_it_was() {
    let mut wrong = String::new();
    for (language, code) in PIECES.iter().filter(|(language, _)| *language != Html) {
        let mut screen = open(*language, [code, ""]);
        // Everywhere in the code, and up to eleven bytes long.
        for start in (0..code.len()).step_by(5) {
            let end = start + 1 + start % 11;
            let Some(piece) = code.get(start..end).filter(|piece| !piece.contains('\n')) else { continue };
            type_at_once(&mut screen, start..end, piece);
            let result = around_caret(&screen).join("|");
            if result != [&code[..end], &code[end..]].join("|") {
                wrong += &format!("{language:?} {piece:?} after {:?}\n", &code[start.saturating_sub(20)..start]);
                screen = open(*language, [code, ""]);
            }
        }
    }
    let known = [r#"Python "\"" after "lass=ABCMeta):\n    \"""#, r#"JavaScript "e({" after " onClick={() => clos""#];
    assert_eq!(wrong.lines().collect::<Vec<_>>(), known);
}

/// Where two brackets close something side by side, one is taken away and typed again. The one that is left must not stand in for it.
/// It only does where more of them are open in the lines above, because the missing one could be theirs. Only these two are known.
#[test]
fn a_bracket_beside_the_same_one_is_not_mistaken_for_it() {
    let mut wrong = String::new();
    let lines = LINES.iter().flat_map(|(language, lines)| lines.iter().map(move |line| (language, line)));
    for (language, code) in PIECES.iter().map(|(language, code)| (language, code)).chain(lines) {
        for place in ["))", "]]", "}}"].iter().flat_map(|pair| code.match_indices(pair)).map(|(place, _)| place) {
            let mut screen = open(*language, [&code[..place], &code[place + 1..]]);
            screen.type_text(&code[place..=place]);
            if screen.text() != *code {
                wrong += &format!("{language:?} {:?}\n", &code[place.saturating_sub(15)..place + 2]);
            }
        }
    }
    let known = [r#"Cpp ", T>> all{{1, {}}""#, r#"Cpp "}, {2, T(8'000)}}""#];
    assert_eq!(wrong.lines().collect::<Vec<_>>(), known);
}

/// The same with a bracket missing somewhere, when one of the next lines is typed again. Only these two are known.
#[test]
fn a_missing_bracket_does_not_matter_in_other_lines() {
    let mut wrong = String::new();
    for (language, code) in PIECES.iter().filter(|(language, _)| *language != Html) {
        for (place, sign) in code.char_indices().filter(|(_, sign)| "()[]{}".contains(*sign)).step_by(2) {
            let broken = [&code[..place], &code[place + 1..]].concat();
            let mut screen = open(*language, [&broken, ""]);
            let mut start = place + broken[place..].find('\n').unwrap_or(0) + 1;
            for line in broken[start.min(broken.len())..].split_inclusive('\n').take(4) {
                let text = line.trim();
                let count_of = |sign: &str| text.matches(sign).count();
                let is_whole =
                    [["(", ")"], ["[", "]"], ["{", "}"]].iter().all(|[open, close]| count_of(open) == count_of(close));
                let begin = start + line.len() - line.trim_start().len();
                start += line.len();
                if !is_whole {
                    continue; // Such as the start of a block, whose end is far away.
                }
                type_at_once(&mut screen, begin..begin + text.len(), text);
                if screen.text() != broken {
                    wrong += &format!(
                        "{language:?} {text:?} without {sign} in {:?}\n",
                        &code[place.saturating_sub(20)..place]
                    );
                    screen = open(*language, [&broken, ""]);
                }
            }
        }
    }
    let known = [
        r#"JavaScript "} else {" without ( in "te(\"\");\n  useEffect(""#,
        r#"JavaScript "} else {" without { in "/[\"'(]/.test(text)) ""#,
    ];
    assert_eq!(wrong.lines().collect::<Vec<_>>(), known);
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
    // What comes after a pause is a step of its own, also if it begins with a sign that is there.
    for carets in ["|", "|\n|"] {
        let all = |line: &str| carets.replace('|', line);
        check(JavaScript, carets, &["", "f(x", "pause", ");", "ctrl-z"], &all("f(x)|"));
        check(JavaScript, carets, &["", "f(x", "pause", ")", "backspace ctrl-z"], &all("f(x)|"));
        check(JavaScript, carets, &["", "f(x", "pause", ")", "backspace ctrl-z ctrl-z"], carets);
    }
    check(JavaScript, "|", &["", "f(x)", "ctrl-z ctrl-shift-z"], "f(x)|");
    let mut screen = Screen::with("f(|)", Some(JavaScript), size(px(800.0), px(10.0 * LINE)));
    screen.cx.write_to_clipboard(gpui::ClipboardItem::new_string("value".into()));
    screen.press("ctrl-v").type_text(");").shows("f(value);|").press("ctrl-z").shows("f(value)|");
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
    check(Rust, "    |", &["", "{", "enter home down", "}"], "    {\n        \n    }|");
    check(Python, "a = {\n|    }", &["", "}"], "a = {\n    }|");
    check(Rust, "a(b |  )", &["", ")"], "a(b )|  )");
    // Not in a text or a comment that has its end already.
    check(JavaScript, "a {\n  b = `\n    |`;\n}", &["", "}"], "a {\n  b = `\n    }|`;\n}");
    check(C, "a {\n  /*\n    | */\n}", &["", "}"], "a {\n  /*\n    }| */\n}");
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
        TypeScript | Tsx => &["'('", r#"`${a as string} (${b("c")}`"#, "a!", r#""(" as string"#, "a<string, '('>"],
        Rust => &["'('", r"'\''", r#"b"[""#, r#"b'"'"#, r##"r#""a""#"##, "a as &'a b"],
        C | Cpp => &["'('", r"'\''", r#"L"(""#, r#"u8"""#],
        Zig => &["'('", r"'\''", r#"'"'"#],
        _ => &["'('", r"'\''", "''"],
    });
    let brackets: &[[&str; 2]] = match language {
        Python => &[["f(", ")"], ["[", "]"], ["a[", "]"], ["{", "}"], ["{b: [", "]}"]],
        JavaScript => &[["f(", ")"], ["[", "]"], ["a[f(", ")]"], ["{ b: [", "] }"], ["(a) => { f(", "); }"]],
        TypeScript | Tsx => &[["f<string>(", ")"], ["[", "] as string[]"], ["(a: string): '(' => { f(", "); }"]],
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
        (language, code) in prop::sample::select(vec![Python, JavaScript, TypeScript, Tsx, Rust, C, Cpp, Zig, Css])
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
