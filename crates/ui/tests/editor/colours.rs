//! Syntax colours, and that they stay right while the text is edited.

use crate::painted::{Painted, paint_after};
use crate::picture::contrast;
use crate::screen::{LINE, Screen, press_key};
use gpui::{OperatingSystem, WindowAppearance, px, size};
use proptest::prelude::*;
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
    for appearance in [WindowAppearance::Dark, WindowAppearance::Light] {
        let behind = |keys| {
            let painted = paint_after(keys, appearance, "word", None, 800.0);
            painted.iter().find(|painted| painted.character == 'w').unwrap().behind
        };
        let contrast = contrast(behind(SELECT_ALL), behind(""));
        assert!(contrast > 1.2, "{contrast} in {appearance:?}");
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

/// What a user may do between two drawings: press a key, or give the other thread some time.
fn action() -> impl Strategy<Value = &'static str> {
    let keys = "left right up down ctrl-left ctrl-right shift-ctrl-right shift-down home end ctrl-home backspace delete \
        ctrl-backspace ctrl-z ctrl-shift-z ctrl-c ctrl-v enter tab space ctrl+ctrl-down escape a é 1 _ \" ' ` / * < > { } ( ) ; = # \\";
    let keys: Vec<_> = keys.split_whitespace().collect();
    prop_oneof![4 => prop::sample::select(keys), 1 => Just("wait")]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(50))]

    /// Reading only what changed must find the same colours as reading everything.
    #[test]
    fn after_random_edits_the_colours_are_those_of_a_fresh_editor(
        sample in 0..SAMPLES.len(),
        actions in prop::collection::vec(action(), 1..40),
    ) {
        let (language, text) = SAMPLES[sample];
        let mut screen = open(text, language);
        for action in actions {
            if action == "wait" {
                screen.cx.executor().tick();
            } else {
                press_only(&mut screen, action);
            }
        }
        screen.cx.run_until_parked();
        prop_assert_eq!(screen.syntax(), open(&screen.text(), language).syntax(), "{}", screen.text());
    }
}

/// The contrast that the accessibility guidelines ask for.
#[test]
fn everything_is_easy_to_read_in_both_themes_also_when_selected() {
    for appearance in [WindowAppearance::Dark, WindowAppearance::Light] {
        for (language, text) in SAMPLES {
            let plain = paint_after("", appearance, text, Some(*language), 800.0);
            let selected = paint_after(SELECT_ALL, appearance, text, Some(*language), 800.0);
            for painted in plain.iter().chain(&selected) {
                let contrast = contrast(painted.colour.unwrap(), painted.behind);
                assert!(contrast >= 4.5, "{contrast} for {painted:?} in {language:?}, {appearance:?}");
            }
            // Not in the first line, because that has the caret and so another background.
            let behind_text = |all: &[Painted]| all.iter().rfind(|painted| painted.column == 4).unwrap().behind;
            assert!(
                contrast(behind_text(&plain), behind_text(&selected)) > 1.3,
                "a selection must be easy to see: {appearance:?}"
            );
        }
    }
}
