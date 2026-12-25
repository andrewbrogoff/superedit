//! What a program prints becomes plain text.

mod printing;

use proptest::prelude::*;
use text::Printed;

fn plain(printed: &str) -> String {
    let mut text = Printed::default();
    text.add(printed);
    text.text().into()
}

#[test]
fn codes_for_a_terminal_are_left_out() {
    for (printed, expected) in [
        ("plain\ttext\n", "plain\ttext\n"),
        ("\u{1b}[31mred\u{1b}[0m \u{1b}[38;5;12mblue\u{1b}[m", "red blue"),
        ("\u{1b}]0;title\u{7}a\u{1b}]8;;http://x\u{1b}\\link\u{1b}]8;;\u{1b}\\b", "alinkb"),
        ("\u{1b}(Ba\u{1b}7b\u{1b}=c", "abc"),
        ("\u{1b}]no end\nnext", "\nnext"),
        ("bell\u{7} null\0 form\u{c}", "bell null form"),
        ("line\r\nline\r\r\n", "line\nline\n"),
        ("10%\r20%\r100%\n", "100%\n"),
        ("old\r\u{1b}[Knew", "new"),
        ("done\r", "done"),
        ("a\n|\u{8}/\u{8}\u{8}\u{8}-", "a\n-"),
        ("kept\r\u{8}", "kept"),
    ] {
        assert_eq!(plain(printed), expected, "{printed:?}");
    }
}

#[test]
fn of_too_much_the_end_is_kept_and_a_line_says_so() {
    let lines: String = (0..300_000).map(|number| format!("line {number}\n")).collect();
    let text = plain(&lines);
    let (first, rest) = text.split_once('\n').unwrap();
    assert_eq!(first, "… Earlier output was left out.");
    assert!(lines.ends_with(rest) && rest.starts_with("line ") && rest.len() > 700_000, "{}", rest.len());

    let text = plain(&format!("{}\nend", "é".repeat(1 << 20)));
    assert!(text.ends_with("éé\nend") && text.len() > 700_000);
}

fn piece() -> impl Strategy<Value = (usize, String)> {
    let signs = ["a", "é", "\n", "\r", "\r\n", "\t", "\u{8}", "\u{1b}", "[", "]", "3", "m", "\u{7}", "\\"];
    let short = prop::collection::vec(prop::sample::select(signs.to_vec()), 0..12).prop_map(|signs| signs.concat());
    let times = prop_oneof![20 => Just(1), 1 => 1..100_000usize];
    (times, short)
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn the_edits_lead_to_the_text_however_it_comes(pieces in prop::collection::vec(piece(), 0..30)) {
        printing::check(pieces.iter().map(|(times, piece)| (*times, piece.as_str())));
    }
}
