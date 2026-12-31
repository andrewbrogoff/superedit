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
const JAVASCRIPT: &str = "// note\nconst area = (r) => `${r} é`;\nclass Shape { size() { return 42; } }\n";
const HTML: &str = "<!-- note -->\n<p class=\"é\">text</p>\n";
const CSS: &str = "/* note */\n.box > a { color: \"é\"; margin: 4px }\n@media print { b { top: 0 } }\n";
const RUST: &str = "// note\nfn area(r: f64) -> Shape { let s = \"é\\n\"; if r > 1.0 { size(s) } }\n";
const C: &str = "// note\n#define LIMIT 4\nint area(char *s) { return s[LIMIT] + 42; }\nstruct p { int x; };\n";
const CPP: &str = "// note\nclass Shape { public: int area() { return 42; } };\nauto s = \"é\";\n";
const ZIG: &str = "// note\nconst Shape = struct { size: u8 };\nfn area(limit: u8) u8 { return limit + 42; }\n";

/// After so long without a change, a document is read afresh.
const REST: Duration = Duration::from_secs(5);

const SAMPLES: &[(Language, &str)] = &[
    (Language::Python, PYTHON),
    (Language::JavaScript, JAVASCRIPT),
    (Language::Html, HTML),
    (Language::Css, CSS),
    (Language::Rust, RUST),
    (Language::C, C),
    (Language::Cpp, CPP),
    (Language::Zig, ZIG),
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
    ];
    for ((language, text), (_, words)) in SAMPLES.iter().zip(expected) {
        let screen = open(text, *language);
        for (word, syntax) in *words {
            assert_eq!(screen.syntax_of(word), *syntax, "{word} in {language:?}");
        }
    }
}

/// The names in Zig's rules for capitals must not match every name.
#[test]
fn a_small_name_in_zig_is_not_a_type() {
    let screen = open("const a = b;", Language::Zig);
    assert_eq!(screen.syntax_of("b"), Syntax::Plain);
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
    prop_oneof![8 => prop::sample::select(keys), 2 => Just("wait"), 1 => Just("rest")]
}

impl Screen {
    fn act(&mut self, action: &'static str) {
        match action {
            "wait" => _ = self.cx.executor().tick(),
            "rest" => _ = self.wait(REST),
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
        let mut screen = open(text, language);
        let fresh = screen.syntax();
        actions.iter().for_each(|action| screen.act(action));
        screen.cx.run_until_parked();
        actions.iter().for_each(|_| screen.act("ctrl-z"));
        screen.cx.run_until_parked();
        prop_assert_eq!(screen.text(), text);
        prop_assert_eq!(screen.syntax(), fresh, "after {:?}", actions);
        actions.iter().for_each(|_| screen.act("ctrl-shift-z"));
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
