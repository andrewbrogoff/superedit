//! Where problems are shown that a tool found in the saved text, after the user has typed on. rust-analyzer sends those of rustc.

use crate::fake::{Fake, range};
use crate::folder::Folder;
use proptest::prelude::*;
use protocol::{Diagnostic, Event, ToUi};
use serde_json::json;

/// What rust-analyzer finds is about the text on the screen. What `cargo check` finds is about the saved text.
struct Rust {
    folder: Folder,
    fake: Fake,
    version: u64,
    news: u32,
}

/// The third line is wrong.
const WRONG: &str = "one\ntwo\nwrong\n";

impl Rust {
    /// Opens `a.rs`, for which rust-analyzer has sent a problem in the third line.
    fn start(on_disk: &str, open: &str) -> Self {
        let folder = Folder::with(&[("a.rs", on_disk)]);
        let fake = Fake::start_with("rust-analyzer", &folder, json!({ "diagnosticProvider": {} }));
        let mut rust = Self { folder, fake, version: 0, news: 0 };
        rust.edit(open);
        assert!(rust.items().is_empty());
        rust.send_problems(&[(2, 0, 5)]);
        rust
    }

    /// Changes the text, and answers the question for problems with none.
    fn edit(&mut self, text: &str) {
        self.version += 1;
        self.fake.sync(&self.folder.path("a.rs"), self.version, text);
        self.fake.expect(if self.version == 1 { "textDocument/didOpen" } else { "textDocument/didChange" });
        let question = self.fake.expect("textDocument/diagnostic");
        self.fake.reply(&question, json!({ "kind": "full", "items": [] }));
    }

    fn save(&mut self, text: &str) {
        self.folder.write("a.rs", text);
        self.fake.client().saved(&self.folder.path("a.rs"));
        self.fake.expect("textDocument/didSave");
    }

    /// Each has a line, and the columns where it starts and ends.
    fn send_problems(&mut self, places: &[(u32, u32, u32)]) {
        self.send(&Vec::from_iter(places.iter().map(|&(line, start, end)| [line, start, line, end])));
    }

    /// Each has the line and column of its start and of its end. Its message is its number.
    fn send(&mut self, places: &[[u32; 4]]) {
        let problem = |(number, [line, start, end_line, end]): (usize, &[u32; 4])| {
            let place = |line, column| json!({ "line": line, "character": column });
            json!({ "range": { "start": place(line, start), "end": place(end_line, end) }, "message": number.to_string() })
        };
        let problems: Vec<_> = places.iter().enumerate().map(problem).collect();
        let sent = json!({ "uri": self.folder.address("a.rs"), "diagnostics": problems });
        self.fake.notify("textDocument/publishDiagnostics", sent);
    }

    /// The places that the interface is told next, each as line and column of the start and of the end.
    fn shown(&mut self) -> Vec<[u32; 4]> {
        self.items().iter().map(place).collect()
    }

    fn items(&mut self) -> Vec<Diagnostic> {
        let ToUi::Event(Event::Diagnostics { items, .. }) = self.fake.next_news() else { panic!("no problems") };
        items
    }

    /// Where these places of a saved text are shown in another one.
    fn follow(&mut self, saved: &str, places: &[[u32; 4]], open: &str) -> Vec<Option<[u32; 4]>> {
        // Something that is always shown and always news. No text has such a line.
        self.news += 1;
        let news = [u32::MAX, self.news, u32::MAX, self.news];
        self.folder.write("a.rs", saved);
        self.edit(open);
        self.send(&[places, &[news]].concat());
        let mut items = self.items();
        while items.last().map(place) != Some(news) {
            items = self.items();
        }
        let find = |number: usize| items.iter().find(|item| item.message == number.to_string()).map(place);
        (0..places.len()).map(find).collect()
    }
}

fn place(item: &Diagnostic) -> [u32; 4] {
    [item.start.line, item.start.utf16, item.end.line, item.end.utf16]
}

#[test]
fn problems_of_the_saved_text_are_shown_where_that_text_is_now() {
    for (text, expected) in [
        ("one\ntwo\nwrong\n!", Some([2, 0, 2, 5])),
        ("one\n\n\ntwo\nwrong\n", Some([4, 0, 4, 5])),
        ("wrong\n", Some([0, 0, 0, 5])),
        ("one\ntwo wrong\n", Some([1, 4, 1, 9])),
        ("one\ntwo\n😀 wrong\n", Some([2, 3, 2, 8])),
        ("one\ntwo\nwrong!\n", Some([2, 0, 2, 5])),
        ("one\ntwo\nwroXYng\n", Some([2, 0, 2, 7])),
        ("one\ntwo\nwr\nong\n", Some([2, 0, 3, 3])),
        ("one\ntwo\nwr\n", Some([2, 0, 2, 2])),
        ("one\ntwo\nwrought\n", Some([2, 0, 2, 3])),
        ("one\ntwo\nwro!", Some([2, 0, 2, 3])),
        ("one\ntong\n", Some([1, 1, 1, 4])),
        ("one\ntwo\nright\n", None),
        ("one\ntwo\n", None),
        ("", None),
    ] {
        let mut rust = Rust::start(WRONG, WRONG);
        assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
        rust.edit(text);
        assert_eq!(rust.shown(), Vec::from_iter(expected), "{text:?}");
        rust.edit(WRONG); // By Undo.
        assert_eq!(rust.shown(), [[2, 0, 2, 5]], "{text:?}");
    }
}

/// rust-analyzer sends the problems of all files again when any file is saved, and not always all at once.
#[test]
fn problems_of_the_saved_text_that_come_again_do_not_go_back() {
    let mut rust = Rust::start(WRONG, WRONG);
    assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
    for lines in 1..=2 {
        rust.edit(&format!("{}{WRONG}", "\n".repeat(lines)));
        assert_eq!(rust.shown(), [[lines as u32 + 2, 0, lines as u32 + 2, 5]]);
    }
    rust.send_problems(&[(0, 0, 3), (2, 0, 5)]);
    assert_eq!(rust.shown(), [[2, 0, 2, 3], [4, 0, 4, 5]]);
    rust.send_problems(&[]);
    assert_eq!(rust.shown(), [[0; 4]; 0]);
    rust.send_problems(&[(2, 0, 5)]);
    assert_eq!(rust.shown(), [[4, 0, 4, 5]]);
}

#[test]
fn a_save_does_not_move_the_problems_until_the_tool_has_looked_again() {
    let mut rust = Rust::start(WRONG, WRONG);
    assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
    let text = format!("\n{WRONG}");
    rust.edit(&text);
    assert_eq!(rust.shown(), [[3, 0, 3, 5]]);
    rust.save(&text);
    // Seeing the save on the disk as well changes nothing.
    rust.edit(&format!("\n{text}"));
    assert_eq!(rust.shown(), [[4, 0, 4, 5]]);
    rust.fake.client().changed_on_disk(&[rust.folder.path("a.rs")]);
    rust.send_problems(&[(3, 0, 5), (3, 0, 1)]);
    assert_eq!(rust.shown(), [[4, 0, 4, 5], [4, 0, 4, 1]]);
}

/// The user had not saved it when the last window closed, or was quick to type on while it was being saved.
#[test]
fn the_saved_text_is_the_one_on_the_disk() {
    let mut rust = Rust::start(WRONG, &format!("\n{WRONG}"));
    assert_eq!(rust.shown(), [[3, 0, 3, 5]]);
    rust.edit(&format!("\n\n\n{WRONG}"));
    assert_eq!(rust.shown(), [[5, 0, 5, 5]]);
    rust.save(&format!("\n{WRONG}"));
    rust.send_problems(&[(3, 0, 5), (3, 0, 1)]);
    assert_eq!(rust.shown(), [[5, 0, 5, 5], [5, 0, 5, 1]]);
}

/// No text has such a place, but a server can say anything.
#[test]
fn a_problem_beyond_all_places_does_no_harm() {
    let mut rust = Rust::start(WRONG, WRONG);
    assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
    rust.edit(&format!("\n{WRONG}"));
    assert_eq!(rust.shown(), [[3, 0, 3, 5]]);
    rust.edit("\none\ntwo\nxwrong\n");
    assert_eq!(rust.shown(), [[3, 1, 3, 6]]);
    const MAX: u32 = u32::MAX;
    rust.send_problems(&[(MAX, 0, MAX), (2, 0, MAX)]);
    assert_eq!(rust.shown(), [[MAX, 0, MAX, MAX], [3, 1, 3, 6]]);
    // A CR alone also ends a line. Behind it there was a place in the saved text, but there is none any more.
    assert_eq!(rust.follow("wrong\r", &[[1, 0, 1, 0], [0, 0, 0, 5]], "wrong"), [None, Some([0, 0, 0, 5])]);
}

/// Reads a text in which the wrong part is between `[` and `]`, and returns it without these signs and where that part is.
fn marked(text: &str) -> (String, Option<[u32; 4]>) {
    let place = |text: &str| {
        let line = text.rsplit('\n').next().unwrap();
        [text.matches('\n').count() as u32, line.encode_utf16().count() as u32]
    };
    let (Some((before, _)), Some((up_to_end, _))) = (text.split_once('['), text.split_once(']')) else {
        return (text.into(), None);
    };
    let ([line, start], [end_line, end]) = (place(before), place(&up_to_end.replace('[', "")));
    (text.replace(['[', ']'], ""), Some([line, start, end_line, end]))
}

#[test]
fn problems_follow_their_text_through_changes_in_many_places() {
    let mut rust = Rust::start("", "");
    for (saved, open) in [
        // A function is renamed above and below, and in the same line.
        ("fn add\n[wrong]\nadd()\n", "fn sum\n[wrong]\nsum()\n"),
        ("fn add\nadd([wrong], add(1))\n", "fn sum\nsum([wrong], sum(1))\n"),
        ("add([wrong(add)])\n", "sum([wrong(sum)])\n"),
        // An import comes in above, and there is another edit in the same line or right beside it.
        ("a\nuse([wrong])\nb\n", "import\na\nuse([wrong], 1)\nmore\nb\n"),
        ("first\n[wrong] = 1\nlast\n", "new\n[wrong] = 2\n"),
        // The lines are moved, also where the last one does not end.
        ("a\nb\n[wrong]\nc\n", "[wrong]\na\nb\nc\n"),
        ("a\n  x [wrong]", "  x [wrong]\na"),
        ("a\n[b\nwrong]\nc\nd\n", "c\nd\na\n[b\nwrong]\n"),
        // The problem is a whole line with its end.
        ("a\nb\n[bad\n]", "[bad\n]a\nb\n"),
        ("a\r\n[bad\r\n]b\r\n", "b\r\na\r\n[bad\r\n]"),
        ("[bad\n]a\n", "a\n[bad]"),
        // The last line has no end, so moving another one there takes its end away.
        ("[bad]\r\na\r\nb", "a\r\nb\r\n[bad]"),
        ("[bad\r\n]a\r\nb", "a\r\nb\r\n[bad]"),
        ("a\r\nb\r\n[bad]", "[bad]\r\na\r\nb"),
        // All line endings are converted.
        ("a\r\n[bad\r\n]b\r\n", "a\n[bad\n]b\n"),
        ("a\r\nx [bad] y\r\n", "a\n1 [bad] 2\n"),
        // It has no text, such as a missing sign.
        ("a[]b\nc\nd\n", "c\nd\na[]b\n"),
        // It is only the end of a line.
        ("a[\n]b\n", "1\na[\n]b\n"),
        // Its first and its last line change places, so only one of them can be followed.
        ("a\n[b\nc\nd]\ne\n", "a\nd\nc\n[b\n]e\n"),
        ("[a\nb\n]", "b\n[a\n]"),
        // Of several lines that are the same, it is the one with the same lines around it.
        ("x\n1\n[x]\n2\nx\n", "0\nx\n1\n[x]\n2\nx\n3\n"),
        ("é\r\n😀 [wrong😀]\r\nb\r\n", "é\r\n\r\n1 😀 [wrong😀]\r\nc\r\n"),
        // Both names around a sign are replaced.
        ("a [+] a\n", "sum [+] sum\n"),
        ("a [+] a + a\n", "b + b + b\n"),
        ("a [+] a\n", "b + b + b\n"),
        // The new word contains the old one.
        ("let [x] = 1\n", "let _next = 1\n"),
        // One of two lines that are the same is deleted.
        ("x\n1\n[x]\n2\n", "x\n1\n2\n"),
        // The text is replaced.
        ("add([wrong], add(1))\n", "sum(right, sum(1))\n"),
        ("a\n[c + d]\nb\n", "1\na\ne + f\n2\n"),
    ] {
        let ((saved, wrong), (open, expected)) = (marked(saved), marked(open));
        assert_eq!(rust.follow(&saved, &[wrong.unwrap()], &open), [expected], "{saved:?} became {open:?}");
    }
}

/// Undo leads to a text that was never saved.
#[test]
fn undo_brings_a_problem_of_the_saved_text_back() {
    let mut rust = Rust::start(WRONG, WRONG);
    assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
    let above = format!("\n{WRONG}");
    rust.edit(&above);
    assert_eq!(rust.shown(), [[3, 0, 3, 5]]);
    rust.edit("\none\ntwo\nright\n");
    assert_eq!(rust.shown(), [[0; 4]; 0]);
    rust.edit(&above);
    assert_eq!(rust.shown(), [[3, 0, 3, 5]]);
}

/// Such as `git pull`. The window follows it, and then rustc looks again.
#[test]
fn another_program_can_change_the_saved_text() {
    let mut rust = Rust::start(WRONG, WRONG);
    assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
    let text = format!("\n{WRONG}");
    rust.folder.write("a.rs", &text);
    rust.fake.client().changed_on_disk(&[rust.folder.path("a.rs")]);
    rust.fake.expect("workspace/didChangeWatchedFiles");
    let question = rust.fake.expect("textDocument/diagnostic");
    rust.fake.reply(&question, json!({ "kind": "full", "items": [] }));
    assert!(rust.fake.read_until_silence().is_empty());
    rust.edit(&text);
    assert_eq!(rust.shown(), [[3, 0, 3, 5]]);
    rust.send_problems(&[(3, 0, 5), (3, 0, 1)]);
    assert_eq!(rust.shown(), [[3, 0, 3, 5], [3, 0, 3, 1]]);
}

/// clangd is not asked. What it sends is about the text on the screen, although that is not saved.
#[test]
fn problems_of_the_newest_text_are_not_moved() {
    let folder = Folder::with(&[("a.c", WRONG)]);
    let mut fake = Fake::start("clangd", &folder);
    let opened = fake.open(&folder.path("a.c"), 1, &format!("\n{WRONG}"));
    let problem = json!({ "range": range(3, 0, 5), "message": "" });
    let number = &opened["params"]["textDocument"]["version"];
    let sent = json!({ "uri": folder.address("a.c"), "version": number, "diagnostics": [problem] });
    fake.notify("textDocument/publishDiagnostics", sent);
    let ToUi::Event(Event::Diagnostics { items, .. }) = fake.next_news() else { panic!("no problems") };
    assert_eq!(items.iter().map(place).collect::<Vec<_>>(), [[3, 0, 3, 5]]);
}

#[test]
fn closing_a_tab_shows_the_problems_where_they_are_on_the_disk() {
    for saves in [false, true] {
        let mut rust = Rust::start(WRONG, WRONG);
        assert_eq!(rust.shown(), [[2, 0, 2, 5]]);
        rust.edit(&format!("\n{WRONG}"));
        assert_eq!(rust.shown(), [[3, 0, 3, 5]]);
        if saves {
            rust.save(&format!("\n\n{WRONG}")); // The user typed on, and saved that too.
        }
        rust.fake.client().close(&rust.folder.path("a.rs"));
        rust.fake.expect("textDocument/didClose");
        let line = if saves { 4 } else { 2 };
        assert_eq!(rust.shown(), [[line, 0, line, 5]]);
    }
}

/// Words and signs that have no character in common. So nothing of one is left when another takes its place.
const WORDS: [&str; 7] = ["a", "b", "cc", "d", "é", "+", "😀"];

/// The lines of a text and how each of them ends.
type Lines = (Vec<String>, &'static str);

fn length(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

#[test]
fn a_problem_stays_with_its_line_and_goes_with_its_text() {
    let mut rust = Rust::start("", "");
    let line = || prop::collection::vec(prop::sample::select(&WORDS[..]), 1..4).prop_map(|words| words.join(" "));
    let line_end = || prop::sample::select(&["\n", "\r\n"][..]);
    let old = (prop::collection::vec(line(), 1..7), line_end());
    let new = (prop::collection::vec(line(), 0..7), line_end());
    let check = |((old, old_end), (new, new_end)): (Lines, Lines)| {
        let whole_lines: Vec<_> = (0..).zip(&old).map(|(line, text)| [line, 0, line, length(text)]).collect();
        let shown = rust.follow(&old.join(old_end), &whole_lines, &new.join(new_end));
        for (line, shown) in old.iter().zip(shown) {
            let places: Vec<_> = (0..).zip(&new).filter(|(_, text)| *text == line).map(|(place, _)| place).collect();
            if let [place] = places[..]
                && old.iter().filter(|text| *text == line).count() == 1
            {
                prop_assert_eq!(shown, Some([place, 0, place, length(line)]), "{}", line);
            }
            if !new.concat().contains(|character| character != ' ' && line.contains(character)) {
                prop_assert_eq!(shown, None, "{}", line);
            }
            if let Some([start_line, start, end_line, end]) = shown {
                prop_assert!((start_line, start) <= (end_line, end));
                prop_assert!(start <= length(&new[start_line as usize]) && end <= length(&new[end_line as usize]));
            }
        }
        Ok(())
    };
    run((old, new), check);
}

/// Everything around the edited line has other words, and nothing changes its order. Otherwise there is more than one way to compare.
#[test]
fn a_problem_in_an_edited_line_does_not_depend_on_changes_in_other_lines() {
    let mut rust = Rust::start("", "");
    let some = |lines: [&'static str; 4]| prop::collection::vec(prop::sample::select(lines.to_vec()), 0..4);
    let (above, below) = (|| some(["1", "2", "3 4", "5"]), || some(["6", "7", "8 9", "0"]));
    let line = || prop::sample::subsequence(&WORDS[..5], 1..5).prop_map(|words| words.join(" "));
    let check = |(old, new, [above, new_above, below, new_below]): (String, String, [Vec<&str>; 4])| {
        let words = old.split(' ').scan(0, |next, word| {
            let start = *next;
            *next += length(word) + 1;
            Some([start, start + length(word)])
        });
        let whole = [0, length(&old)];
        let places =
            |line: usize| words.clone().chain([whole]).map(move |[start, end]| [line as u32, start, line as u32, end]);
        let alone = rust.follow(&old, &places(0).collect::<Vec<_>>(), &new);
        let text = |above: &[&str], line: &str, below: &[&str]| [above, &[line], below].concat().join("\n");
        let places = places(above.len()).collect::<Vec<_>>();
        let shown = rust.follow(&text(&above, &old, &below), &places, &text(&new_above, &new, &new_below));
        let line = new_above.len() as u32;
        let expected: Vec<_> =
            alone.iter().map(|place| place.map(|[_, start, _, end]| [line, start, line, end])).collect();
        prop_assert_eq!(shown, expected);
        Ok(())
    };
    run((line(), line(), [above(), above(), below(), below()]), check);
}

/// Every case goes to the same server, because starting one for each takes too long.
fn run<S: Strategy>(input: S, check: impl FnMut(S::Value) -> Result<(), TestCaseError>) {
    let check = std::cell::RefCell::new(check);
    let config = ProptestConfig { cases: 1000, failure_persistence: None, ..ProptestConfig::default() };
    let result = prop::test_runner::TestRunner::new(config).run(&input, |value| check.borrow_mut()(value));
    result.unwrap_or_else(|failure| panic!("{failure}"));
}
