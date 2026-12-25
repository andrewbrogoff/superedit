//! What a program prints becomes plain text.

mod printing;

use proptest::prelude::*;
use text::Printed;

const LEFT_OUT: &str = "… Earlier output was left out.\n";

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
    assert!(lines.ends_with(rest) && rest.starts_with("line "));
    assert!((700_000..800_000).contains(&rest.len()), "there must be room before it is too much again: {}", rest.len());

    let text = plain(&format!("{}\nend", "é".repeat(1 << 20)));
    assert!(text.ends_with("éé\nend") && text.len() > 700_000);

    // A long line at the start is cut, because without it less than half would be left.
    let end = "b".repeat((3 << 17) - 1);
    let text = plain(&format!("{}\n{end}", "a".repeat(1 << 20)));
    assert!(text.ends_with(&format!("aa\n{end}")) && text.len() > 700_000);
}

/// Whoever shows the text would have to take in all of it again after each piece otherwise.
#[test]
fn the_edits_are_only_about_what_has_changed() {
    let line = "0123456789abcde\n";
    let full = line.repeat(1 << 16);
    assert_eq!(plain(&full), full, "a mebibyte is not too much");

    let mut printed = Printed::default();
    let lines = &full[line.len()..];
    printed.add(lines);
    printed.add("old");
    printed.take_edits();
    printed.add("er than most lines"); // Now it is too much.
    printed.add("\rnew");
    let edits = printed.take_edits();
    let [left_out, new] = &edits[..] else { panic!("there are {} edits", edits.len()) };
    assert_eq!(left_out.insert, LEFT_OUT);
    assert!(left_out.range.end.is_multiple_of(line.len()), "whole lines go");
    assert_eq!((new.range.clone(), new.insert.as_str()), (lines.len()..lines.len() + 3, "new"));

    // Twice too much, and nobody has looked in between.
    let (length, more) = (printed.text().len(), format!("\n{}", line.repeat(1 << 14)));
    printed.add(&more);
    printed.add(&more);
    let edits = printed.take_edits();
    let [left_out, new] = &edits[..] else { panic!("there are {} edits", edits.len()) };
    assert!((left_out.range.end - LEFT_OUT.len()).is_multiple_of(line.len()));
    assert!(new.range == (length..length) && new.insert == more.repeat(2));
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
