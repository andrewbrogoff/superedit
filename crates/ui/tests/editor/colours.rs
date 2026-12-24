//! Syntax colours, and that they stay right while the text is edited.

use crate::painted::paint;
use crate::screen::{LINE, Screen};
use gpui::{Hsla, Keystroke, OperatingSystem, Rgba, px, rgb, size};
use proptest::prelude::*;
use text::Buffer;
use ui::Language;

const KEYWORD: u32 = 0xd29bd0;
const STRING: u32 = 0xe0a080;
const COMMENT: u32 = 0x8fb879;
const NUMBER: u32 = 0xb5cea8;
const CONSTANT: u32 = 0x79b8ff;
const FUNCTION: u32 = 0xdcdcaa;
const TYPE: u32 = 0x4ec9b0;
const PROPERTY: u32 = 0x9cdcfe;
const ESCAPE: u32 = 0xe3c078;
const PLAIN: u32 = 0xd4d4d4;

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
    fn colours(&self) -> Vec<Hsla> {
        self.cx.read(|cx| {
            let editor = self.editor.read(cx);
            editor.colours(0..editor.buffer().len())
        })
    }

    /// The colour of a word, which must have only one.
    #[track_caller]
    fn colour_of(&self, word: &str) -> Hsla {
        let start = self.text().find(word).unwrap();
        let colours = &self.colours()[start..start + word.len()];
        assert!(colours.iter().all(|colour| *colour == colours[0]), "{word} has several colours");
        colours[0]
    }
}

#[test]
fn every_language_has_its_colours() {
    let expected: &[(Language, &[(&str, u32)])] = &[
        (
            Language::Python,
            &[
                ("# note", COMMENT),
                ("def", KEYWORD),
                ("area", FUNCTION),
                ("3.14", NUMBER),
                ("\\n", ESCAPE),
                ("'é'", STRING),
            ],
        ),
        (
            Language::JavaScript,
            &[
                ("// note", COMMENT),
                ("const", KEYWORD),
                ("area", FUNCTION),
                ("{r}", PLAIN),
                (" é`", STRING),
                ("42", NUMBER),
            ],
        ),
        (
            Language::Html,
            &[("<!-- note -->", COMMENT), ("p", CONSTANT), ("class", PROPERTY), ("é", STRING), ("text", PLAIN)],
        ),
        (Language::Css, &[("/* note */", COMMENT), ("color", PROPERTY), ("\"é\"", STRING), ("@media", KEYWORD)]),
        (
            Language::Rust,
            &[
                ("// note", COMMENT),
                ("fn", KEYWORD),
                ("area", FUNCTION),
                ("Shape", TYPE),
                ("\"é", STRING),
                ("\\n", ESCAPE),
            ],
        ),
        (
            Language::C,
            &[
                ("// note", COMMENT),
                ("return", KEYWORD),
                ("area", FUNCTION),
                ("int", TYPE),
                ("LIMIT", CONSTANT),
                ("42", NUMBER),
            ],
        ),
        (
            Language::Cpp,
            &[
                ("// note", COMMENT),
                ("class", KEYWORD),
                ("int", TYPE),
                ("return", KEYWORD),
                ("42", NUMBER),
                ("\"é\"", STRING),
            ],
        ),
        (
            Language::Zig,
            &[("// note", COMMENT), ("return", KEYWORD), ("Shape", TYPE), ("size", PROPERTY), ("42", NUMBER)],
        ),
    ];
    for ((language, text), (_, words)) in SAMPLES.iter().zip(expected) {
        let screen = open(text, *language);
        for (word, colour) in *words {
            assert_eq!(screen.colour_of(word), rgb(*colour).into(), "{word} in {language:?}");
        }
    }
}

/// The names in Zig's rules for capitals must not match every name.
#[test]
fn a_small_name_in_zig_is_not_a_type() {
    let screen = open("const a = b;", Language::Zig);
    assert_eq!(screen.colour_of("b"), rgb(PLAIN).into());
}

#[test]
fn text_without_a_language_is_plain() {
    assert_eq!(Screen::open("fn").colours(), [rgb(PLAIN).into(); 2]);
}

/// Presses a key without giving the other thread any time.
fn press_only(screen: &mut Screen, key: &'static str) {
    let key = Keystroke::parse(key).unwrap();
    screen.cx.update(|window, cx| window.dispatch_keystroke(key, cx));
}

#[test]
fn colours_stay_on_their_words_while_the_document_is_read_again() {
    let mut screen = open(" \"é\" 1", Language::Rust);
    let (string, number) = (screen.colour_of("\"é\""), screen.colour_of("1"));
    press_only(&mut screen, "x");
    press_only(&mut screen, "enter");
    assert_eq!((screen.colour_of("\"é\""), screen.colour_of("1")), (string, number));
    press_only(&mut screen, "backspace");
    assert_eq!((screen.colour_of("\"é\""), screen.colour_of("1")), (string, number));
}

#[test]
fn colours_stay_on_their_words_also_with_several_carets() {
    let mut screen = Screen::with("|\"é\" |2", Some(Language::Rust), size(px(800.0), px(LINE)));
    press_only(&mut screen, "tab");
    screen.shows("    |\"é\"     |2");
    let mut expected = vec![rgb(PLAIN); 14];
    expected[4..8].fill(rgb(STRING));
    expected[13] = rgb(CONSTANT);
    assert_eq!(screen.colours(), expected.into_iter().map(Hsla::from).collect::<Vec<_>>());
}

/// What a user may do between two drawings: press a key, or give the other thread some time.
fn action() -> impl Strategy<Value = &'static str> {
    let keys = "left right up down ctrl-left ctrl-right shift-ctrl-right shift-down home end ctrl-home backspace delete \
        ctrl-backspace ctrl-z ctrl-y ctrl-c ctrl-v enter tab space ctrl-alt-down escape a é 1 _ \" ' ` / * < > { } ( ) ; = # \\";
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
        prop_assert_eq!(screen.colours(), open(&screen.text(), language).colours(), "{}", screen.text());
    }
}

/// The contrast that the accessibility guidelines ask for (WCAG 2, level AA).
#[test]
fn every_colour_is_easy_to_read_also_when_selected() {
    let mut screen = open("a", Language::Rust);
    screen.press("ctrl-a");
    let quads = screen.cx.update(|window, _| window.painted_quads());
    let solid = |quad: &gpui::Quad| quad.background.as_solid().unwrap();
    let background = solid(quads.first().unwrap());
    let selection = solid(quads.iter().find(|quad| solid(quad).a < 1.0).unwrap());
    let selected = background.blend(selection);
    assert!(contrast(background, selected) > 1.3, "a selection must be easy to see");

    for number_or_letter in paint("a\nb", None, 800.0) {
        assert!(contrast(number_or_letter.colour.unwrap(), background) >= 4.5, "{number_or_letter:?}");
    }
    for (language, text) in SAMPLES {
        for colour in open(text, *language).colours() {
            for behind in [background, selected] {
                let contrast = contrast(colour, behind);
                assert!(contrast >= 4.5, "{contrast} for {:?} in {language:?}", Rgba::from(colour));
            }
        }
    }
}

fn contrast(one: Hsla, other: Hsla) -> f32 {
    let brightness = |colour: Hsla| {
        let Rgba { r, g, b, .. } = colour.into();
        let linear = |part: f32| if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    };
    let (one, other) = (brightness(one), brightness(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}
