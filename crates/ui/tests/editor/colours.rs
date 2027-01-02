//! Syntax colours, and that they stay right while the text is edited.

use crate::painted::{Painted, paint_after};
use crate::picture::{all_themes, contrast};
use crate::screen::{LINE, Screen, press_key};
use gpui::{OperatingSystem, px, size};
use proptest::prelude::*;
use std::time::Duration;
use text::Buffer;
use ui::{Language, Syntax};

/// `paint_after` has the keys of the system that runs the tests.
const SELECT_ALL: &str = if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" };

const PYTHON: &str = "# note\ndef area(r):\n    return 3.14 * r ** 2 if r else f\"{r}\\n\"\nLIMIT = 'é'\n";
const JAVASCRIPT: &str =
    "// note\nconst area = (r) => `${r} é`;\nclass Shape { size() { return 42; } }\nlet tag = <nav/>;\n";
// The next two have less than ten lines, because more would widen the column of line numbers, which a test below relies on.
const TYPESCRIPT: &str = "// note
import type { Price } from './é'; await load<Price>(0); await a.fill<Price>();
type Name = `a${Price}b`;
@sealed export class Shape<T extends Price> {
  constructor(private readonly size: number) {}
  grow = (by?: string): void => `${by} é`; }
declare function area(shape: Shape<42>): shape is never;
let box = <Box>LIMIT; interface Box { open(): void } abstract class Lid { abstract shut(): void }
";
const TSX: &str = "// note
const Page = ({ a }: Props) => <nav title=\"é\" id={a as string}>text</nav>;
const two = <T,>(a: T) => 42;
";
const HTML: &str = "<!-- note -->\n<p class=\"é\">text</p>
<style>.box { margin: 4px }</style>
<script>let area = `é${42}`; // é</script><p>é</p>
<script type=importmap>{ \"size\": true }</script>
";
const CSS: &str = "/* note */\n.box > a { color: \"é\"; margin: 4px }\n@media print { b { top: 0 } }\n";
const RUST: &str = "// note\nfn area(r: f64) -> Shape { let s = \"é\\n\"; if r > 1.0 { size(s) } }\n";
const C: &str = "// note\n#define LIMIT 4\nint area(char *s) { return s[LIMIT] + 42; }\nstruct p { int x; };\n";
const CPP: &str = "// note\nclass Shape { public: int area() { return 42; } };\nauto s = \"é\";\n";
const ZIG: &str = "// note\nconst Shape = struct { size: u8 };\nfn area(limit: u8) u8 { return limit + 42; }\n";
const JSON: &str = "{\n  \"name\": \"é\\n\",\n  \"size\": [42, true, null]\n}\n";
const TOML: &str = "# note\n[package.\"a b\"]\nname = \"é\"\n\"size\" = 42\nfast = true\n[['list']]\n";
const YAML: &str = "# note\nname: é\nsize: 42\nlist:\n  - \"word\"\n  - true\n";
const MARKDOWN: &str =
    "# Title\nA `code` and a [link](https://example.org/é).\n- one\n```\nfenced\n```\n```rust\nfn é() {}\n```";
const SHELL: &str = "#!/bin/sh\n# note\nif true; then\n  echo \"é\" > out\nfi\nreadonly a=b\n";

/// After so long without a change, a document is read afresh.
const REST: Duration = Duration::from_secs(5);

const SAMPLES: &[(Language, &str)] = &[
    (Language::Python, PYTHON),
    (Language::JavaScript, JAVASCRIPT),
    (Language::TypeScript, TYPESCRIPT),
    (Language::Tsx, TSX),
    (Language::Html, HTML),
    (Language::Css, CSS),
    (Language::Rust, RUST),
    (Language::C, C),
    (Language::Cpp, CPP),
    (Language::Zig, ZIG),
    (Language::Json, JSON),
    (Language::Toml, TOML),
    (Language::Yaml, YAML),
    (Language::Markdown, MARKDOWN),
    (Language::Shell, SHELL),
];

fn open(text: &str, language: Language) -> Screen {
    let buffer = Buffer::new(text).unwrap();
    Screen::show(OperatingSystem::Linux, buffer, Some(language), size(px(800.0), px(10.0 * LINE)))
}

impl Screen {
    fn syntax(&self) -> Vec<Syntax> {
        self.cx.read(|cx| {
            let editor = self.editor.read(cx);
            editor.syntax(0..editor.buffer().len())
        })
    }

    /// What a word is, which must be the same for all of it.
    #[track_caller]
    fn syntax_of(&self, word: &str) -> Syntax {
        let start = self.text().find(word).unwrap();
        let syntax = &self.syntax()[start..start + word.len()];
        assert!(syntax.iter().all(|one| *one == syntax[0]), "{word} is several things");
        syntax[0]
    }
}

/// Both have a background of their own, and the selection is on top.
#[test]
fn a_selection_can_be_seen_on_the_line_of_the_caret() {
    for choice in all_themes() {
        let behind = |keys| {
            let painted = paint_after(keys, choice, "word", None, 800.0);
            painted.iter().find(|painted| painted.character == 'w').unwrap().behind
        };
        let contrast = contrast(behind(SELECT_ALL), behind(""));
        assert!(contrast > 1.2, "{contrast} in {choice:?}");
    }
}

#[test]
fn every_language_has_its_colours() {
    let expected: &[(Language, &[(&str, Syntax)])] = &[
        (
            Language::Python,
            &[
                ("# note", Syntax::Comment),
                ("def", Syntax::Keyword),
                ("area", Syntax::Function),
                ("3.14", Syntax::Number),
                ("\\n", Syntax::Number),
                ("'é'", Syntax::String),
            ],
        ),
        (
            Language::JavaScript,
            &[
                ("// note", Syntax::Comment),
                ("const", Syntax::Keyword),
                ("area", Syntax::Function),
                ("{r}", Syntax::Plain),
                (" é`", Syntax::String),
                ("42", Syntax::Number),
                ("nav", Syntax::Keyword),
            ],
        ),
        (
            Language::TypeScript,
            &[
                ("// note", Syntax::Comment),
                ("type", Syntax::Keyword),
                ("Price", Syntax::Type),
                ("sealed", Syntax::Function),
                ("class", Syntax::Keyword),
                ("extends", Syntax::Keyword),
                ("readonly", Syntax::Keyword),
                ("number", Syntax::Type),
                ("grow", Syntax::Function),
                ("string", Syntax::Type),
                ("void", Syntax::Type),
                ("{by}", Syntax::Plain),
                (" é`", Syntax::String),
                ("`a", Syntax::String),
                ("${", Syntax::Plain),
                ("b`", Syntax::String),
                ("declare", Syntax::Keyword),
                ("area", Syntax::Function),
                ("42", Syntax::Number),
                ("is", Syntax::Keyword),
                ("LIMIT", Syntax::Number),
                ("interface", Syntax::Keyword),
                ("open", Syntax::Function),
                ("shut", Syntax::Function),
                ("load", Syntax::Function),
                ("fill", Syntax::Function),
            ],
        ),
        (
            Language::Tsx,
            &[
                ("// note", Syntax::Comment),
                ("Page", Syntax::Type),
                ("Props", Syntax::Type),
                ("nav", Syntax::Keyword),
                ("title", Syntax::Function),
                ("\"é\"", Syntax::String),
                ("as", Syntax::Keyword),
                ("string", Syntax::Type),
                ("text", Syntax::Plain),
                ("two", Syntax::Function),
                ("42", Syntax::Number),
            ],
        ),
        (
            Language::Html,
            &[
                ("<!-- note -->", Syntax::Comment),
                ("p", Syntax::Keyword),
                ("class", Syntax::Function),
                ("é", Syntax::String),
                ("text", Syntax::Plain),
                (".box", Syntax::Plain),
                ("4", Syntax::Number),
                ("let", Syntax::Keyword),
                ("`é", Syntax::String),
                ("42", Syntax::Number),
                ("// é", Syntax::Comment),
                ("\"size\"", Syntax::Plain),
                ("true", Syntax::Number),
            ],
        ),
        (
            Language::Css,
            &[
                ("/* note */", Syntax::Comment),
                ("color", Syntax::Plain),
                ("\"é\"", Syntax::String),
                ("@media", Syntax::Keyword),
            ],
        ),
        (
            Language::Rust,
            &[
                ("// note", Syntax::Comment),
                ("fn", Syntax::Keyword),
                ("area", Syntax::Function),
                ("Shape", Syntax::Type),
                ("\"é", Syntax::String),
                ("\\n", Syntax::Number),
            ],
        ),
        (
            Language::C,
            &[
                ("// note", Syntax::Comment),
                ("return", Syntax::Keyword),
                ("area", Syntax::Function),
                ("int", Syntax::Type),
                ("LIMIT", Syntax::Number),
                ("42", Syntax::Number),
            ],
        ),
        (
            Language::Cpp,
            &[
                ("// note", Syntax::Comment),
                ("class", Syntax::Keyword),
                ("int", Syntax::Type),
                ("return", Syntax::Keyword),
                ("42", Syntax::Number),
                ("\"é\"", Syntax::String),
            ],
        ),
        (
            Language::Zig,
            &[
                ("// note", Syntax::Comment),
                ("return", Syntax::Keyword),
                ("Shape", Syntax::Type),
                ("size", Syntax::Plain),
                ("42", Syntax::Number),
            ],
        ),
        (
            Language::Json,
            &[
                ("\"name\"", Syntax::Plain),
                ("\"é", Syntax::String),
                ("\\n", Syntax::Number),
                ("42", Syntax::Number),
                ("true", Syntax::Number),
                ("null", Syntax::Number),
            ],
        ),
        (
            Language::Toml,
            &[
                ("# note", Syntax::Comment),
                ("package.\"a b\"", Syntax::Type),
                ("'list'", Syntax::Type),
                ("name", Syntax::Plain),
                ("\"é\"", Syntax::String),
                ("\"size\"", Syntax::Plain),
                ("42", Syntax::Number),
                ("true", Syntax::Number),
            ],
        ),
        (
            Language::Yaml,
            &[
                ("# note", Syntax::Comment),
                ("name", Syntax::Plain),
                ("é", Syntax::String),
                ("42", Syntax::Number),
                ("\"word\"", Syntax::String),
                ("true", Syntax::Number),
            ],
        ),
        (
            Language::Markdown,
            &[
                ("#", Syntax::Keyword),
                ("Title", Syntax::Type),
                ("A ", Syntax::Plain),
                ("`code`", Syntax::String),
                ("https://example.org/é", Syntax::Function),
                ("-", Syntax::Keyword),
                ("one", Syntax::Plain),
                ("fenced", Syntax::String),
                ("fn", Syntax::Keyword),
                ("{}", Syntax::Plain),
            ],
        ),
        (
            Language::Shell,
            &[
                ("# note", Syntax::Comment),
                ("if", Syntax::Keyword),
                ("echo", Syntax::Function),
                ("\"é\"", Syntax::String),
                ("out", Syntax::Plain),
                ("readonly", Syntax::Keyword),
            ],
        ),
    ];
    assert_eq!(expected.len(), SAMPLES.len());
    for ((language, text), (_, words)) in SAMPLES.iter().zip(expected) {
        let screen = open(text, *language);
        for (word, syntax) in *words {
            assert_eq!(screen.syntax_of(word), *syntax, "{word} in {language:?}");
        }
    }
}

/// What a browser would not run stays plain, unless it is data that we know. The `type` counts more than the name of the tag.
#[test]
fn the_type_of_a_script_or_a_style_decides_its_language() {
    // In each language, other words have a colour.
    const WORDS: &str = "let a = true; let b: string; let c = <i>d</i>; @media e {}";
    let colours = |text: &str, language| {
        let (start, syntax) = (text.find(WORDS).unwrap(), open(text, language).syntax());
        ["true", "let", "string", "i>", "media"].map(|word| syntax[start + WORDS.find(word).unwrap()])
    };
    use Language::*;
    let [script, types, tags, json, style, shader] =
        [JavaScript, TypeScript, Tsx, Json, Css, C].map(|language| colours(WORDS, language));
    let plain = [Syntax::Plain; 5];
    let all = [script, types, tags, json, style, shader, plain];
    assert!((1..all.len()).all(|next| !all[..next].contains(&all[next])), "{all:?}");
    for (tag, expected) in [
        ("script", script),
        ("SCRIPT TYPE=''", script),
        ("script type", script),
        ("script defer src=a type=module", script),
        ("script type=\" Text/JavaScript \"", script),
        ("script type=application/x-javascript", script),
        ("script type=text/javascript1.5", script),
        ("script type=text/javascript1.6", plain),
        ("script type=text/livescript", script),
        ("script type=application/livescript", plain),
        ("script type=text/babel", script),
        ("script type=text/jsx", script),
        ("script lang=json", script),
        ("script lang=ts", types),
        ("script type=module lang=\"TypeScript\"", types),
        ("script type='text/typescript'", types),
        ("script type=application/x-typescript", types),
        ("script type=text/tsx", tags),
        ("script type=application/json", json),
        ("script type=text/json", json),
        ("script type=application/ld+json", json),
        ("script type=application/notjson", plain),
        ("script type=importmap", json),
        ("script type=speculationrules", json),
        ("script type=x-shader/x-vertex", shader),
        ("script type=x-shader/x-fragment", shader),
        ("script type=text/template", plain),
        ("script type=text/x-handlebars lang=ts", plain),
        ("script data-type=text/template", script),
        ("style", style),
        ("Style type=text/css media=print", style),
        ("style type=text/less", style),
        ("style type=text/tailwindcss", style),
    ] {
        let name = tag.split(' ').next().unwrap();
        assert_eq!(colours(&format!("<{tag}>{WORDS}</{name}>"), Language::Html), expected, "{tag}");
        assert_eq!(colours(&format!("<{tag}>{WORDS}"), Language::Html), expected, "{tag} without an end");
    }
}

/// Each script is read for itself, and ends where it does in a browser.
#[test]
fn a_mistake_in_a_script_does_not_change_what_follows() {
    let after = "<p class=\"a\">let</p>\r\n<style></style><script>\r\nconst b = 42;\r\n</script>\r\n";
    for script in ["", "é", "if (", "a = `", "/*", "a = '", "}", "<!--", "a = '</p>"] {
        for page in ["", "\u{feff}", "<div>\n"] {
            let screen = open(&format!("{page}<script>{script}</script>{after}"), Language::Html);
            for (word, syntax) in [
                ("class", Syntax::Function),
                ("let", Syntax::Plain),
                ("const", Syntax::Keyword),
                ("42", Syntax::Number),
            ] {
                assert_eq!(screen.syntax_of(word), syntax, "{word} after {script} in {page}");
            }
        }
    }
}

/// People write the names in several ways. In a quote, its signs stand between the lines of the code.
#[test]
fn a_block_of_markdown_that_names_its_language_has_its_colours() {
    for (fence, expected) in [
        ("```rust", Syntax::Keyword),
        ("~~~ Rust,ignore", Syntax::Keyword),
        ("```rs title=a", Syntax::Keyword),
        ("```{.js}", Syntax::Keyword),
        ("```javascript", Syntax::Keyword),
        ("```typescript", Syntax::Keyword),
        ("- ```rust", Syntax::Keyword),
        ("```python", Syntax::Plain),
        ("```shell", Syntax::Function),
        ("```c++", Syntax::Type),
        ("```", Syntax::String),
        ("```klingon", Syntax::String),
        ("> ```rust", Syntax::String),
    ] {
        let before = if fence.starts_with('-') {
            "  "
        } else if fence.starts_with('>') {
            "> "
        } else {
            ""
        };
        let end = if fence.contains('~') { "~~~" } else { "```" };
        let text = format!("{fence}\n{before}let a;\n{before}let a;\n{before}{end}\n\nb `code`\n");
        let screen = open(&text, Language::Markdown);
        assert_eq!(screen.syntax_of("let"), expected, "{fence}");
        assert_eq!(screen.syntax()[text.rfind("let").unwrap()], expected, "{fence}");
        assert_eq!(screen.syntax_of("`code`"), Syntax::String, "{fence}");
    }
}

#[test]
fn each_block_of_markdown_has_the_colours_of_its_own_language() {
    let screen =
        open("```css\n@media a {}\n```\n\n- ```python\n  def b(): pass\n  ```\n\n~~~js\nlet c", Language::Markdown);
    for word in ["@media", "def", "let"] {
        assert_eq!(screen.syntax_of(word), Syntax::Keyword, "{word}");
    }
}

/// Each costs memory and time, so there is a last one.
#[test]
fn only_the_first_20_000_pieces_of_other_languages_have_their_colours() {
    for (piece, language, beyond) in [
        ("<script>1</script>\n", Language::Html, Syntax::Plain),
        ("```js\n1\n```\n", Language::Markdown, Syntax::String),
    ] {
        let syntax = open(&piece.repeat(20_001), language).syntax();
        let colour = |count: usize| syntax[piece.len() * (count - 1) + piece.find('1').unwrap()];
        assert_eq!([1, 20_000, 20_001].map(colour), [Syntax::Number, Syntax::Number, beyond], "{language:?}");
    }
}

/// Each `+` holds all that is before it. The way down to the first number would take longer than a frame.
#[test]
fn code_inside_of_very_much_other_code_is_plain() {
    for (count, expected) in [(40_000, Syntax::Number), (60_000, Syntax::Plain)] {
        let screen = open(&format!("{}1", "1+".repeat(count)), Language::JavaScript);
        let colour = |place: usize| screen.cx.read(|cx| screen.editor.read(cx).syntax(place..place + 1)[0]);
        assert_eq!([0, count * 2].map(colour), [expected, Syntax::Number], "{count}");
    }
}

/// The names in Zig's rules for capitals must not match every name.
#[test]
fn a_small_name_in_zig_is_not_a_type() {
    let screen = open("const a = b;", Language::Zig);
    assert_eq!(screen.syntax_of("b"), Syntax::Plain);
}

/// Markdown's second grammar is too slow for more, and nobody reads such a paragraph for its colours.
#[test]
fn a_paragraph_of_markdown_that_takes_too_long_is_plain_and_the_next_one_is_not() {
    let long = |bytes: usize| format!("{}`long`", "word ".repeat(bytes).split_at(bytes - 6).0);
    let signs = |count: usize| format!("{}`long`", "*a ".repeat(count));
    for (paragraph, expected) in [
        (long(10_000), Syntax::String),
        (long(10_001), Syntax::Plain),
        (signs(500), Syntax::String),
        (signs(501), Syntax::Plain),
    ] {
        let screen = open(&format!("{paragraph}\n\nA `short` one.\n"), Language::Markdown);
        assert_eq!(screen.syntax_of("`long`"), expected, "{} bytes", paragraph.len());
        assert_eq!(screen.syntax_of("`short`"), Syntax::String);
    }
}

/// Between the list and what is above it, nothing in the tree of the code says where to go on.
#[test]
fn a_list_far_below_the_paragraph_before_it_has_its_colours() {
    for empty_lines in [1, 200, 20_000] {
        let text = format!("a\n\nb\n{}- `c`\n`d`\n", "\n".repeat(empty_lines));
        let screen = open(&text, Language::Markdown);
        let list = text.find("- ").unwrap()..text.len();
        let syntax = screen.cx.read(|cx| screen.editor.read(cx).syntax(list));
        assert_eq!(syntax[2..5], [Syntax::String; 3], "{empty_lines}");
    }
}

#[test]
fn comments_in_markdown_have_their_colour_and_other_tags_do_not() {
    let screen = open("<!-- block\n`a` -->\n\nb <!-- inside --> <i>c</i>\n\n<p>\n", Language::Markdown);
    for (word, syntax) in [("block", Syntax::Comment), ("inside", Syntax::Comment), ("<p>", Syntax::Plain)] {
        assert_eq!(screen.syntax_of(word), syntax, "{word}");
    }
    assert_ne!(screen.syntax_of("<i>"), Syntax::Comment);
}

#[test]
fn code_in_a_table_has_its_colour() {
    let screen = open("| a | `top` |\n| - | - |\n| `low` | b |\n", Language::Markdown);
    for (word, syntax) in [("`top`", Syntax::String), ("`low`", Syntax::String), ("b", Syntax::Plain)] {
        assert_eq!(screen.syntax_of(word), syntax, "{word}");
    }
}

/// The editor remembers paragraphs by their text, and forgets them when there are too many.
#[test]
fn each_of_many_paragraphs_has_its_own_colours() {
    let text: String = (0..2500).map(|number| format!("{number} `a` b\n\n")).collect();
    let syntax = open(&text, Language::Markdown).syntax();
    for (at, sign) in text.char_indices() {
        assert_eq!(syntax[at] == Syntax::String, "`a".contains(sign), "{at}");
    }
}

/// The way down to the start of a sum goes through all of it.
#[test]
fn what_stands_above_very_deep_code_keeps_its_colours() {
    let screen = open(&format!("const start = 42;\n{}1;", "1+".repeat(60_000)), Language::JavaScript);
    let syntax = screen.cx.read(|cx| screen.editor.read(cx).syntax(0..16_384));
    assert_eq!((syntax[0], syntax[16_000]), (Syntax::Keyword, Syntax::Plain));
}

/// Nobody writes this, but one line of it would end the program in the grammar.
#[test]
fn yaml_that_nests_too_deep_is_plain_until_it_does_not() {
    let screen = |levels| open(&format!("{}1", "- ".repeat(levels)), Language::Yaml);
    assert_eq!(screen(120).syntax_of("1"), Syntax::Number);
    for levels in [121, 300, 10_000] {
        assert_eq!(screen(levels).syntax_of("1"), Syntax::Plain, "{levels}");
    }
    let mut screen = open(&format!("a: 1\n{}", "- ".repeat(300)), Language::Yaml);
    assert_eq!(screen.syntax_of("1"), Syntax::Plain);
    screen.press("ctrl-end shift-home backspace");
    assert_eq!((screen.text(), screen.syntax_of("1")), ("a: 1\n".into(), Syntax::Number));
    assert_eq!(screen.press("ctrl-z").syntax_of("1"), Syntax::Plain);
    // Nor does Enter give it the lines around the caret.
    for key in ["ctrl-end", "x", "enter"] {
        press_only(&mut screen, key);
    }
}

/// What counts is how many levels are open at once: each line ends those that begin behind its own start.
#[test]
fn a_long_yaml_file_with_many_short_levels_has_colours() {
    let steps: String = (0..100).map(|level| format!("{}é:\n", " ".repeat(level))).collect();
    for text in ["a:\n  - b: 1\n".repeat(200), "a: 1\r".repeat(200), steps.repeat(2)] {
        assert_eq!(open(&format!("{text}z: 42\n"), Language::Yaml).syntax_of("42"), Syntax::Number);
    }
    // A letter of two bytes is one column. The lists of the first line that begin at column 52 to 120 are open in the second one too.
    let deep = format!("z: 42\n{}: {}\n{}{}", "é".repeat(50), "- ".repeat(80), " ".repeat(120), "- ".repeat(90));
    assert_eq!(open(&deep, Language::Yaml).syntax_of("42"), Syntax::Plain);
    assert_eq!(open(&deep[..deep.len() - 30], Language::Yaml).syntax_of("42"), Syntax::Number);
    // A column that does not fit in 16 bits counts as none. So these lines open more and more levels, and the grammar would end the program.
    let blanks = [131_072, 65_736, 400].map(|blanks| " ".repeat(blanks));
    let far: String = blanks.iter().map(|blanks| format!("{blanks}{}\n", "- ".repeat(90))).collect();
    assert_eq!(open(&format!("z: 42\n{far}"), Language::Yaml).syntax_of("42"), Syntax::Plain);
    // A comment ends no level, wherever it stands. A file with these lines ended the program at every start, because its tab was opened again.
    for comment in ["# c", "#", "   # - c: d"] {
        let blanks = [0, 200, 400].map(|blanks| " ".repeat(blanks));
        let lists: String = blanks.iter().map(|blanks| format!("{blanks}{}\n{comment}\n", "- ".repeat(100))).collect();
        assert_eq!(open(&format!("z: 42\n{lists}"), Language::Yaml).syntax_of("42"), Syntax::Plain, "{comment}");
    }
    let harmless = format!("{}z: 42\n", "# - - a: b\na: 1 # - - b\n".repeat(200));
    assert_eq!(open(&harmless, Language::Yaml).syntax_of("42"), Syntax::Number);
    // Text in the column of a list does not end it.
    let stairs: String = (0..130).map(|level| format!("{0}-\n{0}x\n", " ".repeat(level))).collect();
    assert_eq!(open(&format!("z: 42\n{stairs}"), Language::Yaml).syntax_of("42"), Syntax::Plain);
}

/// YAML's grammar counts lines in 16 bits. One line more, and it gives up on the whole file.
#[test]
fn a_yaml_file_has_colours_up_to_its_last_line_if_it_has_no_more_than_32768() {
    let screen = open(&"a: 1\n".repeat(32_768), Language::Yaml);
    assert_eq!(screen.syntax().last(), Some(&Syntax::Plain));
    assert_eq!(screen.syntax()[32_768 * 5 - 2], Syntax::Number);
}

/// The sign of the quote at the start of the second line does not end the code.
#[test]
fn code_over_two_lines_of_a_quote_has_its_colour() {
    let screen = open("> a `one\n> two` b\n", Language::Markdown);
    let syntax = screen.syntax();
    let text = screen.text();
    assert_eq!(syntax[text.find("`one").unwrap()], Syntax::String);
    assert_eq!(syntax[text.find("two`").unwrap()], Syntax::String);
    assert_eq!(syntax[text.find(" b").unwrap() + 1], Syntax::Plain);
    // The view can begin in the middle of it.
    let below = text.find("two`").unwrap();
    let seen = screen.cx.read(|cx| screen.editor.read(cx).syntax(below..text.len()));
    assert_eq!(seen, syntax[below..]);
}

#[test]
fn text_without_a_language_is_plain() {
    assert_eq!(Screen::open("fn").syntax(), [Syntax::Plain; 2]);
}

/// Presses a key without giving the other thread any time.
fn press_only(screen: &mut Screen, key: &'static str) {
    screen.cx.update(|window, cx| press_key(key, window, cx));
}

#[test]
fn colours_stay_on_their_words_while_the_document_is_read_again() {
    let mut screen = open(" \"é\" 1", Language::Rust);
    let (string, number) = (screen.syntax_of("\"é\""), screen.syntax_of("1"));
    press_only(&mut screen, "x");
    press_only(&mut screen, "enter");
    assert_eq!((screen.syntax_of("\"é\""), screen.syntax_of("1")), (string, number));
    press_only(&mut screen, "backspace");
    assert_eq!((screen.syntax_of("\"é\""), screen.syntax_of("1")), (string, number));
}

#[test]
fn colours_stay_on_their_words_also_with_several_carets() {
    let mut screen = Screen::with("|\"é\" |2", Some(Language::Rust), size(px(800.0), px(LINE)));
    press_only(&mut screen, "tab");
    screen.shows("    |\"é\"     |2");
    let mut expected = vec![Syntax::Plain; 14];
    expected[4..8].fill(Syntax::String);
    expected[13] = Syntax::Number;
    assert_eq!(screen.syntax(), expected);
}

/// No key waits until all of a large document has been read again. So its colours come a moment later.
#[test]
fn a_key_in_a_large_document_does_not_wait_for_the_colours() {
    let far = "a;\n".repeat(20_000);
    let marked = format!("{far}|\"b\" 1 \"c\";\n{far}");
    let mut screen = Screen::with(&marked, Some(Language::Rust), size(px(800.0), px(10.0 * LINE)));
    press_only(&mut screen, "\"");
    press_only(&mut screen, "(");
    let text = screen.text();
    assert_eq!(&text[far.len()..text.len() - far.len()], "\"(\"b\" 1 \"c\";\n");
    assert_eq!(screen.syntax_of("1"), Syntax::Number);
    screen.cx.run_until_parked();
    assert_eq!(screen.syntax_of("1"), Syntax::String);
}

/// Nor do the colours of a script wait for a key above it, at its edges or across them.
#[test]
fn colours_of_a_script_stay_on_their_words_while_the_page_is_read_again() {
    let page = "<p>é</p>\n<script>\nlet a = 42;\n// é\n</script>\n<script>let b</script>";
    // From the top, how far down and right the caret goes, and what is pressed then.
    for keys in [
        "x enter",
        "down end enter a",
        "down home shift-down x",
        "down down enter",
        "down down shift-end x",
        "down down end shift-down x",
        "down down down shift-end x",
        "down down down end shift-down x",
        "down down down down home a",
        "down down down down shift-down x",
    ] {
        let mut screen = open(page, Language::Html);
        let keys: Vec<&'static str> = keys.split(' ').collect();
        keys.iter().for_each(|key| press_only(&mut screen, key));
        for (word, syntax) in [("let a", Syntax::Keyword), ("42", Syntax::Number), ("let b", Syntax::Keyword)] {
            let Some(place) = screen.text().find(word) else { continue };
            assert_eq!(screen.syntax()[place], syntax, "{word} after {keys:?}");
        }
        if screen.text().contains("// é") {
            assert_eq!(screen.syntax_of("// é"), Syntax::Comment, "after {keys:?}");
        }
        screen.cx.run_until_parked();
        assert_eq!(screen.syntax(), open(&screen.text(), Language::Html).syntax(), "{keys:?}");
    }
}

/// Most scripts are not read again after a key. These must be.
#[test]
fn a_script_is_read_again_when_its_type_or_a_single_letter_changes() {
    for (page, typed) in [
        ("<script lang=[js|>let a: string;</script>", "ts"),
        ("<script type=[module|>let a = true;</script>", "importmap"),
        ("<script>[l|et a;</script>", "s"),
        ("<script>/[*| a; let b;</script>", "/"),
        ("<script>f(a|</script>", ", true)"),
        ("<script>let a; // b|</script>", "c"),
        ("<script>|</script><script>let b</script>", "let a"),
    ] {
        let mut screen = Screen::with(page, Some(Language::Html), size(px(800.0), px(10.0 * LINE)));
        let before = screen.syntax();
        screen.type_text(typed);
        assert_eq!(screen.syntax(), open(&screen.text(), Language::Html).syntax(), "{page}");
        assert_ne!(screen.syntax(), before, "{page}");
    }
}

/// Without its end, the script goes on to the end of the next one.
#[test]
fn an_end_tag_that_is_deleted_and_typed_again_changes_the_colours_both_times() {
    let page = "<script>\nlet a;\n|</script>\n<p class=\"b\">let</p>\n<style>c { top: 42 }</style>\n";
    let mut screen = Screen::with(page, Some(Language::Html), size(px(800.0), px(10.0 * LINE)));
    let fresh = screen.syntax();
    screen.press("shift-end delete");
    assert_eq!(screen.syntax(), open(&screen.text(), Language::Html).syntax());
    assert_ne!(screen.syntax_of("class"), Syntax::Function);
    for key in ["<", "/", "s", "c", "r", "i", "p", "t", ">"] {
        screen.press(key);
    }
    assert_eq!(screen.text(), page.replace('|', ""));
    assert_eq!(screen.syntax(), fresh);
    assert_eq!(screen.syntax_of("class"), Syntax::Function);
}

/// Until the text is read again, no colour is better than a wrong one.
#[test]
fn after_a_thousand_edits_at_once_the_colours_are_right_again() {
    let mut screen = open(&"a(1);\n".repeat(1200), Language::Rust);
    screen.press("ctrl-a");
    for keys in ["ctrl-/", "tab", "ctrl-/", "ctrl-z"] {
        press_only(&mut screen, keys);
        assert!(screen.syntax().iter().all(|one| *one == Syntax::Plain), "{keys}");
        screen.cx.run_until_parked();
        assert_eq!(screen.syntax(), open(&screen.text(), Language::Rust).syntax(), "{keys}");
    }
}

/// To see that this line cannot be a comment, the key reads the text itself. The other thread is then reading an older one.
#[test]
fn a_tree_of_an_older_text_is_not_used() {
    let mut screen = open("<style>\nb {}\n</style>\n<p>a</p>\n", Language::Html);
    for key in ["x", "y", "down", "down", "ctrl-/"] {
        press_only(&mut screen, key);
    }
    screen.cx.run_until_parked();
    assert_eq!(screen.text(), "xy<style>\nb {}\n</style>\n<p>a</p>\n");
    assert_eq!(screen.syntax(), open(&screen.text(), Language::Html).syntax());
}

/// The document is read afresh once, and not again and again while nobody touches it.
#[test]
fn a_document_at_rest_leaves_nothing_to_do() {
    let mut screen = open("a", Language::Rust);
    screen.press("x");
    let is_busy =
        |screen: &Screen| screen.cx.executor().dispatcher().as_test().unwrap().scheduler().has_pending_tasks();
    assert!(is_busy(&screen));
    screen.wait(REST);
    assert!(!is_busy(&screen));
}

/// What a user may do between two drawings: press a key, give the other thread some time, or take a rest.
fn action() -> impl Strategy<Value = &'static str> {
    let keys = "left right up down ctrl-left ctrl-right shift-ctrl-right shift-down home end ctrl-home backspace delete \
        ctrl-backspace ctrl-z ctrl-shift-z ctrl-c ctrl-v enter tab space ctrl+ctrl-down escape a é 1 _ \" ' ` / * < > { } ( ) ; = # \\";
    let keys: Vec<_> = keys.split_whitespace().collect();
    let tags = prop::sample::select(vec!["<script>", "</script>", "<style>", "</style>", "```rust"]);
    prop_oneof![8 => prop::sample::select(keys), 1 => tags, 2 => Just("wait"), 1 => Just("rest")]
}

impl Screen {
    fn act(&mut self, action: &'static str) {
        match action {
            "wait" => _ = self.cx.executor().tick(),
            "rest" => _ = self.wait(REST),
            // Letter by letter, as a user does it.
            tag if tag.starts_with("<s") || tag.starts_with("</") || tag.starts_with("```") => {
                (0..tag.len()).for_each(|at| press_only(self, &tag[at..=at]));
            }
            key => press_only(self, key),
        }
    }
}

/// In broken code, tree-sitter can come to another tree if it reads only what changed: after this one key, `return` had no colour.
/// That is so until a rest.
#[test]
fn broken_code_has_its_colours_after_a_rest() {
    let mut screen = open("a>ape { public: int area() { return 42; } };\n", Language::Cpp);
    screen.act("delete");
    screen.act("rest");
    assert_eq!(screen.syntax_of("return"), Syntax::Keyword);
}

/// The broken class can make `return` an identifier until a rest. Undoing the edits must fix it at once.
#[test]
fn return_is_a_keyword_again_after_edits_with_two_carets() {
    let keys =
        ["a", "{", "wait", "ctrl+ctrl-down", "backspace", "ctrl-z", "shift-ctrl-right", "wait", "}", "down", "(", ";"];
    let edited = || {
        let mut screen = open(CPP, Language::Cpp);
        keys.iter().for_each(|key| screen.act(key));
        screen.cx.run_until_parked();
        screen
    };

    let mut repaired = edited();
    keys.iter().for_each(|_| repaired.act("ctrl-z"));
    repaired.cx.run_until_parked();
    assert_eq!(repaired.text(), CPP);
    assert_eq!(repaired.syntax_of("return"), Syntax::Keyword);
    assert_eq!(edited().wait(REST).syntax_of("return"), Syntax::Keyword);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(50))]

    /// Reading only what changed finds the same colours as reading everything if the code has no mistake, however broken it was before.
    /// In broken code that is so only after a rest.
    #[test]
    fn after_random_edits_the_colours_are_those_of_a_fresh_editor(
        sample in 0..SAMPLES.len(),
        actions in prop::collection::vec(action(), 1..40),
    ) {
        let (language, text) = SAMPLES[sample];
        let steps: usize = actions.iter().map(|action| action.len()).sum();
        let mut screen = open(text, language);
        let fresh = screen.syntax();
        actions.iter().for_each(|action| screen.act(action));
        screen.cx.run_until_parked();
        (0..steps).for_each(|_| screen.act("ctrl-z"));
        screen.cx.run_until_parked();
        prop_assert_eq!(screen.text(), text);
        prop_assert_eq!(screen.syntax(), fresh, "after {:?}", actions);
        (0..steps).for_each(|_| screen.act("ctrl-shift-z"));
        screen.cx.run_until_parked();
        screen.act("rest");
        prop_assert_eq!(screen.syntax(), open(&screen.text(), language).syntax(), "{}", screen.text());
    }

    /// Only the lines in view are looked at. In broken code, what is around them must still count.
    #[test]
    fn the_colours_of_a_line_do_not_depend_on_what_else_is_asked_for(
        sample in 0..SAMPLES.len(),
        cuts in prop::collection::vec((any::<prop::sample::Index>(), 1..30_usize), 1..30),
        at_a_time in 1..10_usize,
    ) {
        let (language, text) = SAMPLES[sample];
        let signs: Vec<_> = text.chars().collect();
        let pieces = cuts.iter().map(|(start, length)| signs[start.index(signs.len())..].iter().take(*length));
        lines_have_their_colours(&pieces.flatten().collect::<String>(), language, at_a_time);
    }
}

/// Asks for so many lines at a time, and compares that with asking for all of them at once.
fn lines_have_their_colours(text: &str, language: Language, at_a_time: usize) {
    let screen = open(text, language);
    let (text, all) = (screen.text(), screen.syntax());
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let mut start = 0;
    for lines in lines.chunks(at_a_time) {
        let part = start..start + lines.concat().len();
        start = part.end;
        let alone = screen.cx.read(|cx| screen.editor.read(cx).syntax(part.clone()));
        assert_eq!(alone, all[part], "{lines:?} in {text}");
    }
}

/// Each call is a part of the next one, so what is in view has more calls around it than there is room for.
#[test]
fn a_chain_of_calls_that_is_longer_than_the_view_has_its_colours() {
    for (start, call, language) in
        [("fn a() { b", ".route(\"/a\", get(a))", Language::Rust), ("b", ".then(1)", Language::JavaScript)]
    {
        for at_a_time in [1, 50, 60] {
            lines_have_their_colours(&format!("{start}\n{}", format!("    {call}\n").repeat(150)), language, at_a_time);
        }
    }
}

/// The call begins out of view, and is longer than the line in which it ends.
#[test]
fn what_follows_a_long_call_has_its_colours() {
    lines_have_their_colours(
        "fn a() {\n    b(\n        1000, 2000, 3000,\n    ) + \"c\"; // d\n}\n",
        Language::Rust,
        1,
    );
}

/// The attribute gives everything inside of it its colour, however deep that is, also where there is nothing but empty lines.
#[test]
fn a_word_deep_inside_an_attribute_has_the_colour_of_the_attribute() {
    let text = format!("#[a{}\n\n\n\nword\n{}]\nfn b() {{}}\n", "(\n".repeat(120), ")\n".repeat(120));
    assert_eq!(open(&text, Language::Rust).syntax_of("word"), Syntax::Function);
    lines_have_their_colours(&text, Language::Rust, 1);
}

/// Without the end of the bracket, each line is a call of what the one before it returns.
#[test]
fn hundreds_of_calls_in_each_other_have_their_colours() {
    lines_have_their_colours(&format!("x = (\n{}", "a(1)\n".repeat(300)), Language::Python, 1);
}

/// The rest of the document is then a part of the mistake.
#[test]
fn words_keep_their_colours_behind_a_mistake() {
    let screen = open(&format!("fn a() {{ b.crow); }}\n{RUST}"), Language::Rust);
    for (word, syntax) in [("// note", Syntax::Comment), ("area", Syntax::Function), ("Shape", Syntax::Type)] {
        assert_eq!(screen.syntax_of(word), syntax, "{word}");
    }
}

/// The contrast that the accessibility guidelines ask for.
#[test]
fn everything_is_easy_to_read_in_every_theme_also_when_selected() {
    for choice in all_themes() {
        for (language, text) in SAMPLES {
            let plain = paint_after("", choice, text, Some(*language), 800.0);
            let selected = paint_after(SELECT_ALL, choice, text, Some(*language), 800.0);
            for painted in plain.iter().chain(&selected) {
                let contrast = contrast(painted.colour.unwrap(), painted.behind);
                assert!(contrast >= 4.5, "{contrast} for {painted:?} in {language:?}, {choice:?}");
            }
            // Not in the first line, because that has the caret and so another background.
            let behind_text = |all: &[Painted]| all.iter().rfind(|painted| painted.column == 4).unwrap().behind;
            assert!(
                contrast(behind_text(&plain), behind_text(&selected)) > 1.3,
                "a selection must be easy to see: {choice:?}"
            );
        }
    }
}
