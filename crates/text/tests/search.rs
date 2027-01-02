//! Finding and replacing, compared with `git grep` and with the `regex` crate on each line alone.

use proptest::prelude::*;
use regex::{Regex, RegexBuilder};
use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::process::Command;
use text::{Buffer, Edit, Group, MAX_BYTES, Match, Pattern, Point, Query, Selection, Twins};

fn plain(text: &str) -> Query {
    Query { text: text.into(), case: true, ..Query::default() }
}

fn regex(text: &str) -> Query {
    Query { regex: true, ..plain(text) }
}

/// What the query finds.
fn found(query: &Query, text: &str) -> Vec<String> {
    let pattern = Pattern::new(query).unwrap_or_else(|reason| panic!("{reason}"));
    pattern.find(text, &|| true).map(|range| text[range].into()).collect()
}

/// The text after all matches were replaced, and how many there were.
fn replaced(query: &Query, text: &str, with: &str) -> (String, usize) {
    let (edits, count) = Pattern::new(query).unwrap().replacements(text, None, with, MAX_BYTES, &[]).unwrap();
    let mut buffer = Buffer::new(text).unwrap();
    buffer.edit(edits, Group::New).unwrap();
    (buffer.text(), count)
}

/// The numbers of the lines, as Git counts them: only LF ends one.
fn lines_of_git(folder: &Path, query: &Query) -> Vec<usize> {
    let mut git = Command::new("git");
    git.args(["grep", "--no-index", "--no-color", "-h", "-n", "-a", "-F"]).current_dir(folder);
    git.args(query.words.then_some("-w")).args((!query.case).then_some("-i"));
    let output = git.args(["-e", &query.text, "--", "text"]).output().unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    let lines = output.stdout.split(|byte| *byte == b'\n').filter(|line| !line.is_empty());
    let number = |line: &[u8]| String::from_utf8_lossy(line).split(':').next().unwrap().parse().unwrap();
    lines.map(number).collect()
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 100, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn plain_words_are_found_where_git_finds_them(
        text in "([aAb_1$#!. ]{0,6}(\n|\r\n|\r)?){1,12}",
        wanted in "[aAb_1$#!. ]{1,3}",
        case: bool,
        words: bool,
    ) {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("text-search");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("text"), &text).unwrap();
        let query = Query { text: wanted, case, words, regex: false };
        let pattern = Pattern::new(&query).unwrap();
        let found = pattern.find(&text, &|| true).map(|range| text[..range.start].matches('\n').count() + 1);
        let mut lines: Vec<_> = found.collect();
        lines.dedup();
        prop_assert_eq!(lines, lines_of_git(&folder, &query));
    }

    /// The buffer says where the lines are, and `regex` what is in each.
    #[test]
    fn each_line_is_searched_and_replaced_by_itself(
        text in "([ab é😀]{0,5}(\n|\r\n|\r)?){1,12}",
        wanted in prop::sample::select(&["a", "a$", "^a", r"b\s", r"\s+", r"(\ba)|(a)", "[^a]+", "(?s).+", r"(a+)(b*)", r"b\b"][..]),
        with in prop::sample::select(&["", "x", "[$1$2]", "é$0", "$2-$1", "$$1"][..]),
    ) {
        let query = regex(wanted);
        // The crate itself does not know that a group is missing.
        let groups = Regex::new(wanted).unwrap().captures_len();
        prop_assume!(!with.contains("$1") || groups == 3);
        let buffer = Buffer::new(&text).unwrap();
        let alone = RegexBuilder::new(wanted).build().unwrap();
        let (mut expected, mut after, mut end, mut in_lines) = (Vec::new(), String::new(), 0, Vec::new());
        for line in 0..buffer.line_count() {
            let start = buffer.offset(Point { line: line as u32, utf16: 0 }).unwrap();
            let words = buffer.line(line).unwrap();
            expected.extend(alone.find_iter(&words).map(|found| start + found.start()..start + found.end()));
            if let Some(first) = alone.find_iter(&words).find(|found| !found.is_empty()) {
                let point = |place| buffer.point(start + place).unwrap();
                in_lines.push(Match { start: point(first.start()), end: point(first.end()), text: words.clone(), cut: 0 });
            }
            after += &text[end..start];
            after += &alone.replace_all(&words, with);
            end = start + words.len();
        }
        after += &text[end..];
        let pattern = Pattern::new(&query).unwrap();
        prop_assert_eq!(pattern.find(&text, &|| true).collect::<Vec<_>>(), expected.clone());
        prop_assert_eq!(pattern.lines(&text, &|| true).collect::<Vec<_>>(), in_lines);
        prop_assert_eq!(replaced(&query, &text, with), (after, expected.len()));

        // Each match alone, in the text as it was.
        let (all, _) = pattern.replacements(&text, None, with, MAX_BYTES, &[]).unwrap();
        for (range, edit) in expected.iter().zip(all) {
            prop_assert_eq!(pattern.replacements(&text, Some(range), with, MAX_BYTES, &[]), Some((vec![edit], 1)));
        }
    }
    /// A line that was found in an older text.
    #[test]
    fn a_found_line_is_looked_up_in_another_text(
        text in "([ab]{0,2}(\n|\r|\r\n)){0,12}",
        wanted in "[ab]{1,2}",
        number in 0u32..14,
        (above, below) in (0usize..4, 0usize..4),
        (went_above, went_below, are_all) in any::<(bool, bool, bool)>(),
    ) {
        let buffer = Buffer::new(&text).unwrap();
        let place = Point { line: number, utf16: 1 };
        let same = (0..buffer.line_count() as u32).filter(|line| buffer.line(*line as usize).unwrap() == wanted);
        let same: Vec<_> = same.collect();
        // With more lines than the list had, it is not known which of them were in it. And one that has not moved is the right one.
        let can_count = are_all || same.len() <= above + below + 1 && !same.contains(&number);
        let from_below = same.len().saturating_sub(below + 1);
        let allowed: Vec<_> = (0..same.len())
            .filter(|index| match (went_above, went_below) {
                _ if !can_count => true,
                (true, false) => *index == from_below,
                (false, true) => *index == above,
                _ => (above..=from_below).contains(index) || (from_below..=above).contains(index),
            })
            .map(|index| same[index])
            .collect();
        let nearest = |lines: &[u32]| lines.iter().copied().min_by_key(|line| line.abs_diff(number));
        let wanted_line = nearest(&allowed).or(nearest(&same));
        let found = Match { start: place, end: place, text: wanted.clone(), cut: 0 };
        let now = found.place_in(&buffer, Twins { above, below, went_above, went_below, are_all });
        prop_assert_eq!(now, wanted_line.and_then(|line| buffer.offset(Point { line, utf16: 1 })));
    }
}

#[test]
fn letters_and_words_of_every_language_count() {
    assert_eq!(found(&Query { case: false, ..plain("É") }, "é É e"), ["é", "É"]);
    assert_eq!(found(&plain("É"), "é É e"), ["É"]);
    assert_eq!(found(&Query { words: true, ..plain("t") }, "été t"), ["t"]);
    // These begin or end with a sign, where a plain `\b` would ask for a letter beside it.
    for word in ["$x", "println!", "#include"] {
        assert_eq!(found(&Query { words: true, ..plain(word) }, &format!("({word}) {word}")), [word, word]);
    }
}

/// Some programs on Windows write a mark at the start of a file in UTF-8. It stays in the text, but it is no letter of the first line.
#[test]
fn the_first_line_begins_behind_the_mark_of_utf_8() {
    let text = "\u{feff}needle\n\u{feff}needle\nneedle";
    let query = regex("^needle");
    let pattern = Pattern::new(&query).unwrap();
    assert_eq!(pattern.find(text, &|| true).collect::<Vec<_>>(), [3..9, 20..26]);
    let lines: Vec<_> = pattern.lines(text, &|| true).collect();
    let first = Match { start: point(1), end: point(7), text: "\u{feff}needle".into(), cut: 0 };
    assert_eq!(lines[0], first);
    assert_eq!(lines[1].start, Point { line: 2, utf16: 0 });
    assert_eq!(replaced(&query, text, "x"), ("\u{feff}x\n\u{feff}needle\nx".into(), 2));
}

#[test]
fn an_empty_match_is_none() {
    assert_eq!(found(&regex("a*"), "baab"), ["aa"]);
    assert_eq!(replaced(&regex("a*"), "baab", "x"), ("bxb".into(), 1));
    assert_eq!(found(&regex("$|^"), "a\nb"), [""; 0]);
    assert_eq!(found(&plain(""), "a\nb"), [""; 0]);
}

/// With a query for whole words too, the groups keep their numbers.
#[test]
fn a_dollar_and_a_number_stand_for_a_group_if_there_is_one() {
    let query = Query { words: true, ..regex(r"(\w)(\w)?") };
    for (with, after) in [
        ("$2$1", "ba c"),
        ("$1x", "ax cx"),
        ("$12", "a2 c2"),
        ("$02", "b "),
        ("$$1", "$1 $1"),
        ("$$$1", "$a $c"),
        (r"$2\t\\n\\$1\x\", "b\t\\n\\a\\x\\ \t\\n\\c\\x\\"),
        ("$3 $x ${1} $", "$3 $x ${1} $ $3 $x ${1} $"),
        ("$99999999999999999999999", "$99999999999999999999999 $99999999999999999999999"),
    ] {
        assert_eq!(replaced(&query, "ab c", with), (after.into(), 2), "{with}");
    }
    assert_eq!(replaced(&plain("a"), "aba", "$1$0"), ("$1$0b$1$0".into(), 2));
    assert_eq!(replaced(&regex(r"(\ba)|(a)"), "ba", "[$1$2]").0, "b[a]");
}

/// It is the one of the first line, as when Enter is pressed.
#[test]
fn a_new_line_is_put_in_with_the_line_ending_of_the_text() {
    for ending in ["\n", "\r\n", "\r"] {
        let text = format!("a,b{ending}c");
        assert_eq!(replaced(&regex(","), &text, r"\n"), (format!("a{ending}b{ending}c"), 1));
    }
    assert_eq!(replaced(&regex(","), "a,b", r"\n"), ("a\nb".into(), 1));
    assert_eq!(replaced(&plain(","), "a,b", r"\n"), (r"a\nb".into(), 1));
}

/// A text without any match, one with matches that are left out, and one long line.
#[test]
fn a_search_ends_as_soon_as_nobody_wants_it() {
    for (wanted, text) in
        [("b", "a\n".repeat(100)), ("x*", "a\n".repeat(100)), ("a", "a".repeat(100)), ("x*", "a".repeat(100))]
    {
        let asked = Cell::new(0);
        let is_wanted = || asked.replace(asked.get() + 1) < 10;
        let pattern = Pattern::new(&regex(wanted)).unwrap();
        let count = pattern.find(&text, &is_wanted).count();
        assert!(count < 10 && asked.get() <= 12, "{wanted}: {count} found, asked {} times", asked.get());
        asked.set(0);
        let count = pattern.lines(&text, &is_wanted).count();
        assert!(count < 10 && asked.get() <= 12, "{wanted}: {count} lines, asked {} times", asked.get());
    }
}

/// A list has no room for more, and a file can be a single line of megabytes.
#[test]
fn of_a_long_line_only_the_part_around_the_match_is_given() {
    let pattern = Pattern::new(&plain("xy")).unwrap();
    let line = |text: &str| {
        let found = pattern.lines(text, &|| true).next().unwrap();
        // It is enough to know the line again, below one that only ends in the same way.
        let now = Buffer::new(&format!("é{text}\n{text}")).unwrap();
        let twins = Twins { above: 0, below: 0, went_above: false, went_below: false, are_all: true };
        assert_eq!(found.place_in(&now, twins), Some("é\n".len() + text.len() + text.find("xy").unwrap()));
        found
    };
    let whole = format!("{}xy", "é".repeat(248));
    assert_eq!(line(&whole), Match { start: point(248), end: point(250), text: whole.clone(), cut: 0 });
    // One character more makes it long. The 50 before the match stay, and each of these faces is two units of UTF-16.
    let long = format!("{}xy{}", "😀".repeat(60), "é".repeat(189));
    let shown = format!("{}xy{}", "😀".repeat(50), "é".repeat(189));
    assert_eq!(line(&long), Match { start: point(120), end: point(122), text: shown, cut: 20 });
    let long = format!("{}xy{}", "é".repeat(50), "é".repeat(300));
    assert_eq!(line(&long), Match { start: point(50), end: point(52), text: long.chars().take(250).collect(), cut: 0 });
    let long = format!("{}xy{}", "é".repeat(51), "é".repeat(300));
    assert_eq!(
        line(&long),
        Match { start: point(51), end: point(53), text: long.chars().skip(1).take(250).collect(), cut: 1 }
    );
}

fn point(utf16: u32) -> Point {
    Point { line: 0, utf16 }
}

#[test]
fn a_mistake_in_an_expression_is_explained() {
    let reason = |query: &Query| Pattern::new(query).err();
    let mistake = |what: &str| Some(format!("This is not a valid regular expression: {what}"));
    assert_eq!(reason(&regex("(a")), mistake("unclosed group"));
    // These would be right with a group around them.
    assert_eq!(reason(&Query { words: true, ..regex("a)|(b") }), mistake("unopened group"));
    assert_eq!(reason(&regex(r"\w{1000}")), Some("This is too large to search for".into()));
    assert_eq!(reason(&plain("(a")), None);
}

#[test]
fn a_text_that_is_looked_for_exactly_is_found_in_every_mode() {
    let mut query = plain("old");
    for is_regex in [false, true] {
        query.regex = is_regex;
        query.look_for("f(a.b)*");
        assert_eq!(found(&query, "f(a.b)* f(axb)"), ["f(a.b)*"]);
    }
}

/// So many edits would be too slow, so those near each other become one. The text is the same.
#[test]
fn very_many_matches_are_replaced_in_few_edits() {
    let pattern = Pattern::new(&plain("a")).unwrap();
    for (count, most) in [(10_000, 10_000), (10_001, 10_001), (300_000, 10_001)] {
        let text = "a b\r\n".repeat(count);
        let (edits, replaced_count) = pattern.replacements(&text, None, "xyz", MAX_BYTES, &[]).unwrap();
        assert_eq!(replaced_count, count);
        assert!(edits.len() <= most && edits.len() > count.min(9000), "{} edits for {count} matches", edits.len());
        assert_eq!(edits[0].insert.starts_with("xyz b"), count > 10_001);
        assert_eq!(replaced(&plain("a"), &text, "xyz").0, "xyz b\r\n".repeat(count));
    }
    // A long text alone is no reason to join two of them.
    let text = format!("a a{}", " ".repeat(100_000));
    assert_eq!(pattern.replacements(&text, None, "xyz", MAX_BYTES, &[]).unwrap().0.len(), 2);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 20, failure_persistence: None, ..ProptestConfig::default() })]

    /// Carets go where they would go if each match were replaced alone.
    #[test]
    fn a_kept_place_moves_as_if_no_edits_were_joined(
        mut kept in prop::collection::vec(0..300_000_usize, 1..30),
        with in prop::sample::select(&["", "x", "one\ntwo"][..]),
    ) {
        kept.sort();
        kept.dedup();
        let text = "foo, foo b\r\n".repeat(25_000);
        let carets: Vec<_> = kept.iter().map(|place| Selection { anchor: *place, head: *place }).collect();
        let after = |edits: Vec<Edit>| {
            let mut buffer = Buffer::new(&text).unwrap();
            buffer.set_selections(carets.clone()).unwrap();
            buffer.edit(edits, Group::New).unwrap();
            (buffer.selections().to_vec(), buffer.text())
        };
        let pattern = Pattern::new(&plain("foo")).unwrap();
        let alone = pattern.find(&text, &|| true).map(|range| Edit { range, insert: with.into() }).collect();
        let (joined, _) = pattern.replacements(&text, None, with, MAX_BYTES, &kept).unwrap();
        prop_assert!(joined.len() <= 10_001 + 3 * kept.len(), "{} edits", joined.len());
        prop_assert!(after(joined) == after(alone));
    }
}

#[test]
fn a_text_that_would_get_too_large_is_refused() {
    let pattern = Pattern::new(&regex("(a+)")).unwrap();
    let text = "aa b aa";
    let size = |with, most| pattern.replacements(text, None, with, most, &[]).map(|(_, count)| count);
    assert_eq!((size("$1$1", 11), size("$1$1", 10)), (Some(2), None));
    // What is inserted alone fits, but the rest of the text comes on top.
    assert_eq!((size("ccc", 9), size("ccc", 8)), (Some(2), None));
    assert_eq!(size("", 3), Some(2));
    // Nothing of the old text is left.
    assert_eq!(pattern.replacements("a", None, "ccc", 3, &[]).map(|(_, count)| count), Some(1));
}
