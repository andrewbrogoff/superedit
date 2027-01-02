//! What a server's answer becomes, and which answers are refused because a place in them does not exist.

use lsp::address::{HERE, from_path};
use lsp::answer::{Refusal, Source, read};
use proptest::prelude::*;
use protocol::{Base, Completion, Failure, FileMatches, LanguageAsk, Location, MOST_FOUND_BYTES, MOST_FOUND_LINES};
use protocol::{Place, Response, Stamp, TextEdit};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use text::{Match, Point};

const FILE: &str = if cfg!(windows) { r"C:\project\a.py" } else { "/project/a.py" };
const OPEN: Base = Base::Version(1);
const FORMAT: LanguageAsk = LanguageAsk::Format { tab: 4, spaces: true };

fn read_with(ask: &LanguageAsk, caret: Point, answer: Value, text: &str, base: Base) -> Result<Response, Refusal> {
    let at = Place { path: FILE.into(), version: 1, point: caret };
    let number = matches!(base, Base::Version(_)).then_some(7); // Not the interface's own number.
    read(ask, &at, answer, &|path| Ok(Source { path: path.into(), text: text.into(), base, number, has_mark: false }))
}

fn rename_with(answer: Value, text: &str, base: Base) -> Result<Response, Refusal> {
    read_with(&LanguageAsk::Rename { name: "new".into() }, point(0, 0), answer, text, base)
}

fn point(line: u32, utf16: u32) -> Point {
    Point { line, utf16 }
}

fn range(start: Point, end: Point) -> Value {
    json!({
        "start": { "line": start.line, "character": start.utf16 },
        "end": { "line": end.line, "character": end.utf16 },
    })
}

fn address() -> String {
    from_path(FILE, HERE).unwrap()
}

/// Every place in the text, found by walking through it. The slow and obvious way, to compare with.
fn all_places(text: &str) -> Vec<Point> {
    let mut place = point(0, 0);
    let mut places = vec![place];
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        let ends_line = character == '\n' || (character == '\r' && characters.peek() != Some(&'\n'));
        place = match (ends_line, character) {
            (true, _) => point(place.line + 1, 0),
            // The first half of a two-part line ending adds no column.
            (false, '\r') => continue,
            (false, _) => point(place.line, place.utf16 + character.len_utf16() as u32),
        };
        places.push(place);
    }
    places
}

fn exists(point: Point, places: &[Point]) -> bool {
    let end_of_line = places.iter().rfind(|place| place.line == point.line);
    places.contains(&point) || end_of_line.is_some_and(|end| point.utf16 > end.utf16)
}

proptest! {
    #[test]
    fn edits_are_accepted_exactly_if_every_place_exists_and_no_two_overlap(
        text in "[ab😀é\n\r]{0,12}",
        ends in prop::collection::vec(((0u32..5, 0u32..7), (0u32..5, 0u32..7)), 1..4),
    ) {
        let ends: Vec<_> = ends.into_iter().map(|((a, b), (c, d))| (point(a, b), point(c, d))).collect();
        let edits: Vec<Value> = ends.iter().map(|(start, end)| json!({ "range": range(*start, *end), "newText": "x" })).collect();
        let answer = rename_with(json!({ "changes": { address(): &edits } }), &text, OPEN);
        let formatted = read_with(&FORMAT, point(0, 0), json!(edits), &text, OPEN);
        prop_assert_eq!(formatted.is_ok(), answer.is_ok(), "{:?}", formatted);

        let places = all_places(&text);
        let all_exist = ends.iter().all(|(start, end)| start <= end && exists(*start, &places) && exists(*end, &places));
        let overlap = |(i, a): (usize, &(Point, Point))| ends.iter().skip(i + 1).any(|b| a.1 > b.0 && b.1 > a.0);
        prop_assert_eq!(answer.is_ok(), all_exist && !ends.iter().enumerate().any(overlap), "{:?}", answer);
    }
}

#[test]
fn no_edit_reaches_into_a_character() {
    let edit_to = |column| {
        let range = range(point(0, 0), point(0, column));
        rename_with(json!({ "changes": { address(): [{ "range": range, "newText": "x" }] } }), "a😀😀", OPEN).is_ok()
    };
    // Each emoji is two columns wide.
    assert_eq!([1, 2, 3, 4, 5].map(edit_to), [true, false, true, false, true]);
}

#[test]
fn a_place_outside_the_text_means_that_the_server_knew_another_text() {
    let nowhere = range(point(9, 0), point(9, 0));
    let edit = json!({ "range": nowhere, "newText": "x" });
    for base in [OPEN, Base::Disk(Stamp::of(b"a"))] {
        for (ask, answer) in [
            (LanguageAsk::Complete, json!([{ "label": "x", "textEdit": edit }])),
            (LanguageAsk::Definition, json!({ "uri": address(), "range": nowhere })),
            (LanguageAsk::Rename { name: "new".into() }, json!({ "changes": { address(): [edit] } })),
        ] {
            assert_eq!(read_with(&ask, point(0, 0), answer, "a", base), Err(Refusal::Failed(Failure::Stale)));
        }
    }
}

#[test]
fn edits_for_another_version_of_a_document_are_stale() {
    let edits = json!([{ "range": range(point(0, 0), point(0, 1)), "newText": "x" }]);
    let on_disk = Base::Disk(Stamp::of(b"abc"));
    for (version, base, fits) in [
        (json!(7), OPEN, true),
        (Value::Null, OPEN, true),
        (json!(1), OPEN, false),
        (json!(-1), OPEN, false),
        (json!(7), on_disk, false),
    ] {
        let document = json!({ "uri": address(), "version": version });
        let answer = json!({ "documentChanges": [{ "textDocument": document, "edits": edits }] });
        let answer = rename_with(answer, "abc", base);
        assert_eq!(answer.is_ok(), fits, "{version}");
        assert!(fits || answer == Err(Refusal::Failed(Failure::Stale)));
    }
}

#[test]
fn suggestions_come_best_first_with_the_edits_that_insert_them() {
    let text = "import os\n😀 x.pa\n";
    let caret = point(1, 7);
    let answer = json!({ "isIncomplete": true, "items": [
        { "label": "third", "insertText": "inserted", "sortText": "3" },
        { "label": "first", "detail": "int", "sortText": "1", "additionalTextEdits": [
            { "range": range(point(0, 0), point(0, 0)), "newText": "import first\n" },
        ] },
        { "label": "2nd", "textEdit": { "range": range(point(1, 6), caret), "newText": "second" } },
        // TypeScript would need another question to find out which import this takes.
        { "label": "imported", "sortText": "0", "data": { "autoImport": {} } },
    ] });
    let edit = |start, end, insert: &str| TextEdit { start, end, insert: insert.into() };
    let suggestion = |label: &str, detail: Option<&str>, edits| Completion {
        label: label.into(),
        detail: detail.map(Into::into),
        edits,
    };
    // Where the server names no place, the word "pa" is replaced. It does not reach over the point before it.
    let word = point(1, 5);
    let expected = vec![
        suggestion(
            "first",
            Some("int"),
            vec![edit(point(0, 0), point(0, 0), "import first\n"), edit(word, caret, "first")],
        ),
        suggestion("2nd", None, vec![edit(point(1, 6), caret, "second")]),
        suggestion("third", None, vec![edit(word, caret, "inserted")]),
    ];
    let completions = read_with(&LanguageAsk::Complete, caret, answer, text, OPEN);
    assert_eq!(completions, Ok(Response::Completions(expected)));
}

#[test]
fn an_import_comes_before_the_name_in_an_empty_file() {
    let start = point(0, 0);
    let import = json!({ "range": range(start, start), "newText": "from os import path\n" });
    let answer = json!([{ "label": "path", "additionalTextEdits": [import] }]);
    let completions = read_with(&LanguageAsk::Complete, start, answer, "", OPEN);
    let Ok(Response::Completions(found)) = completions else { panic!("{completions:?}") };
    let inserted: Vec<_> = found[0].edits.iter().map(|edit| &edit.insert[..]).collect();
    assert_eq!(inserted, ["from os import path\n", "path"]);
}

#[test]
fn the_replaced_word_can_be_empty_or_start_the_line() {
    for (text, column, start) in [
        ("", 0, 0),
        ("ab", 2, 0),
        ("é_1x", 3, 0),
        ("ab ", 3, 3),
        ("ab cd", 1, 0),
        // JavaScript has names like these, and its server does not say what to replace.
        ("a.$b", 4, 2),
        ("a.#b", 4, 2),
        // An accent and a sign of Hindi that are characters of their own, but not letters.
        ("a.cafe\u{301}", 7, 2),
        ("a.हिन्दी", 8, 2),
        // Other spaces and signs do not belong to a name, such as the space on French keyboards.
        ("return\u{a0}fo", 9, 7),
        ("\u{feff}fo", 3, 1),
        ("“fo", 3, 1),
    ] {
        let answer = json!([{ "label": "x" }]);
        let completions = read_with(&LanguageAsk::Complete, point(0, column), answer, text, OPEN);
        let Ok(Response::Completions(completions)) = completions else { panic!("{completions:?}") };
        assert_eq!(completions[0].edits[0].start, point(0, start), "{text:?}");
    }
}

#[test]
fn definitions_come_as_one_place_or_many() {
    let place = json!({ "uri": address(), "range": range(point(0, 1), point(0, 2)) });
    let found = Location { path: FILE.into(), start: point(0, 1), end: point(0, 2) };
    let made_up = json!({ "uri": "bundled:///lib.d.ts", "range": range(point(5, 0), point(5, 0)) });
    for (answer, expected) in
        [(Value::Null, vec![]), (place.clone(), vec![found.clone()]), (json!([place, made_up]), vec![found])]
    {
        let locations = read_with(&LanguageAsk::Definition, point(0, 0), answer, "abc", OPEN);
        assert_eq!(locations, Ok(Response::Locations(expected)));
    }
}

/// Reads uses in these files. One without a text fails for its own reason.
fn uses_in(files: &[(&str, Result<&str, Failure>)], places: &[(&str, Value)]) -> Result<Response, Refusal> {
    let path = |name: &str| FILE.replace("a.py", name);
    let places =
        places.iter().map(|(name, range)| json!({ "uri": from_path(&path(name), HERE).unwrap(), "range": range }));
    let at = Place { path: FILE.into(), version: 1, point: point(0, 0) };
    read(&LanguageAsk::Uses, &at, places.collect(), &|wanted| {
        let (_, text) = files.iter().find(|(name, _)| path(name) == wanted).unwrap();
        text.clone().map(|text| Source {
            path: wanted.into(),
            text: text.into(),
            base: OPEN,
            number: None,
            has_mark: false,
        })
    })
}

#[test]
fn uses_come_as_lines_each_once_and_in_order() {
    let on = |line, start, end| range(point(line, start), point(line, end));
    let places = [
        ("b.py", on(1, 9, 12)),
        ("b.py", on(1, 3, 6)),
        ("b.py", on(1, 3, 6)),
        ("b.py", on(0, 0, 3)),
        ("a.py", on(0, 4, 7)),
        ("a.py", range(point(1, 2), point(2, 1))), // Only one line of it can be shown.
        ("a.py", on(2, 5, 9)),                     // Behind the end of the line, which means the end.
    ];
    let files = [("a.py", Ok("def foo():\r\n  two\r\nend")), ("b.py", Ok("foo\n😀 foo + foo"))];
    let found = |line, start, end, text: &str| Match {
        start: point(line, start),
        end: point(line, end),
        text: text.into(),
        cut: 0,
    };
    let a = vec![found(0, 4, 7, "def foo():"), found(1, 2, 5, "  two"), found(2, 3, 3, "end")];
    let b = vec![found(0, 0, 3, "foo"), found(1, 3, 6, "😀 foo + foo")];
    let files_found =
        [("a.py", a), ("b.py", b)].map(|(name, lines)| FileMatches { path: FILE.replace("a.py", name), lines });
    let expected = Response::Uses { files: files_found.into(), left_out: vec![], more: false, warning: None };
    assert_eq!(uses_in(&files, &places), Ok(expected));

    let made_up = json!([{ "uri": "bundled:///lib.d.ts", "range": on(0, 0, 1) }]);
    for answer in [Value::Null, json!([]), made_up] {
        let none = Response::Uses { files: vec![], left_out: vec![], more: false, warning: None };
        assert_eq!(read_with(&LanguageAsk::Uses, point(0, 0), answer, "abc", OPEN), Ok(none));
    }
}

/// The others are still worth reading.
#[test]
fn a_file_whose_uses_cannot_be_shown_is_counted() {
    let places = ["a.py", "b.py", "c.py", "d.py", "e.py"].map(|name| (name, range(point(0, 0), point(0, 2))));
    let files = [
        ("a.py", Err(Failure::TooLarge)),
        ("b.py", Ok("foo")),
        ("c.py", Err(Failure::Stale)),
        ("d.py", Err(Failure::Failed("no permission".into()))),
        ("e.py", Ok("x😀")), // The server knew another text.
    ];
    let Ok(Response::Uses { files, left_out, .. }) = uses_in(&files, &places) else { panic!("refused") };
    assert_eq!(files.iter().map(|file| &file.path).collect::<Vec<_>>(), [&FILE.replace("a.py", "b.py")]);
    let reasons = [("changed in the meantime", 2), ("could not be read", 1), ("larger than 8 MiB", 1)];
    assert_eq!(left_out, reasons.map(|(reason, count)| (reason.to_string(), count)));
}

#[test]
fn a_list_of_uses_has_an_end() {
    // With lines of this length, only the path of the file makes the list too long for one more.
    let mut lengths = (1..=250).rev().map(|count| "😀".repeat(count));
    let long = lengths.find(|line| MOST_FOUND_BYTES % line.len() < FILE.len()).unwrap();
    let most_long = MOST_FOUND_BYTES / long.len() - 1;
    for (line, most) in [("x", MOST_FOUND_LINES), (&long, most_long)] {
        for count in [most, most + 1] {
            let text = format!("{line}\n").repeat(count);
            let places = (0..count as u32).map(|line| ("a.py", range(point(line, 0), point(line, 0))));
            let mut places: Vec<_> = places.collect();
            let files = [("a.py", Ok(&*text)), ("b.py", Ok(&*long))];
            let Ok(Response::Uses { files: found, more, .. }) = uses_in(&files, &places) else { panic!("refused") };
            assert_eq!((found[0].lines.len(), more), (most, count > most));
            // A file without any line that still fits is not named.
            places.push(("b.py", range(point(0, 0), point(0, 0))));
            let Ok(Response::Uses { files: found, more, .. }) = uses_in(&files, &places) else { panic!("refused") };
            assert!(found.len() == 1 && more);
        }
    }
}

#[test]
fn a_backwards_or_unreadable_answer_breaks_the_protocol() {
    let backwards = json!({ "uri": address(), "range": range(point(0, 2), point(0, 1)) });
    for (ask, answer) in [
        (LanguageAsk::Definition, backwards.clone()),
        (LanguageAsk::Definition, json!("a.py")),
        (LanguageAsk::Uses, json!([backwards])),
        (LanguageAsk::Uses, backwards.clone()),
        (LanguageAsk::Complete, json!([{ "name": "label is missing" }])),
        (LanguageAsk::Rename { name: "new".into() }, json!({ "changes": [] })),
        (FORMAT, json!([{ "newText": "range is missing" }])),
        (LanguageAsk::Hover, json!({ "contents": 1 })),
    ] {
        let refused = read_with(&ask, point(0, 0), answer.clone(), "abc", OPEN);
        assert!(matches!(refused, Err(Refusal::Broken(_))), "{answer} gave {refused:?}");
    }
}

#[test]
fn a_rename_that_does_more_than_edit_files_is_refused() {
    let edit = json!([{ "range": range(point(0, 0), point(0, 1)), "newText": "x" }]);
    for (answer, reason) in [
        (json!({ "documentChanges": [{ "kind": "create", "uri": address() }] }), "create a file"),
        (json!({ "changes": { "untitled:1": edit } }), "untitled:1"),
        (json!({ "changes": { address(): [] } }), "nothing to rename"),
        (Value::Null, "nothing to rename"),
    ] {
        let refused = rename_with(answer, "abc", OPEN);
        let Err(Refusal::Failed(Failure::Failed(message))) = &refused else { panic!("{refused:?}") };
        assert!(message.contains(reason), "{message}");
    }
}

#[test]
fn a_file_may_be_listed_in_parts_but_not_under_two_addresses() {
    let edit = |column| json!({ "range": range(point(0, column), point(0, column + 1)), "newText": "x" });
    let part =
        |uri: String, column| json!({ "textDocument": { "uri": uri, "version": null }, "edits": [edit(column)] });
    let parts = json!({ "documentChanges": [part(address(), 2), part(address(), 0)] });
    let Ok(Response::Rename { files, .. }) = rename_with(parts, "abc", OPEN) else { panic!("refused") };
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].edits.iter().map(|edit| edit.start.utf16).collect::<Vec<_>>(), [0, 2]);

    let same_file = address().replace("a.py", "%61.py");
    let twice = json!({ "documentChanges": [part(address(), 0), part(same_file, 0)] });
    assert!(matches!(rename_with(twice, "abc", OPEN), Err(Refusal::Broken(_))));
}

fn documentation(answer: Value) -> String {
    let answer = read_with(&LanguageAsk::Hover, point(0, 0), answer, "abc", OPEN);
    let Ok(Response::Documentation(text)) = answer else { panic!("{answer:?}") };
    text
}

/// A user's own text, with everything that is taken out of Markdown.
const TWO_DOCUMENTS: &str =
    "Title\n-----\n```yaml\nname: a\\*b\n---\nname: &lt;\n```\n---------------------------------------\nc";

/// The protocol has had several ways to send it, and some servers still use the older ones.
#[test]
fn documentation_is_read_in_every_form() {
    let code = json!({ "language": "c", "value": "int a" });
    for (contents, expected) in [
        (json!({ "kind": "markdown", "value": "\n**a**\n\nb\n" }), "**a**\n\nb"),
        (json!({ "kind": "plaintext", "value": "a" }), "a"),
        (json!("a"), "a"),
        (code.clone(), "int a"),
        (json!([code, "b", { "value": "\\*c" }, { "language": "c", "value": "a\\*" }]), "int a\n\nb\n\n*c\n\na\\*"),
        (json!({ "kind": "plaintext", "value": TWO_DOCUMENTS }), TWO_DOCUMENTS),
        (json!([]), ""),
        (json!(" \n"), ""),
    ] {
        assert_eq!(documentation(json!({ "contents": contents })), expected);
    }
    assert_eq!(documentation(Value::Null), "");
}

#[test]
fn plain_documentation_keeps_lines_of_dashes() {
    for length in [40, 45, 80] {
        let plain = format!("Title\n{}\nBody", "-".repeat(length));
        assert_eq!(documentation(json!({ "contents": { "kind": "plaintext", "value": plain } })), plain);
    }
}

/// Each of these comes from a real server, or is a case of its own of the same kind.
#[test]
fn documentation_has_no_markup_that_only_a_program_needs() {
    for (markdown, expected) in [
        ("```python\nfloat\n```", "float"),
        ("```\n```\u{a0}\n\\* &lt;\n```", "```\u{a0}\n\\* &lt;"),
        (
            "```python\n    def a(\n```\n---\nCounts &lt;b&gt; &amp;amp; a\\_b.  \n  \n&nbsp;&nbsp;c  ",
            "    def a(\n\nCounts <b> &amp; a_b.\n\n  c",
        ),
        (
            "### function `a`\n\n---\n→ `int`\n\nThe \\*sheep\\*.\n\n---\n```cpp\nint a()\n```",
            "### function `a`\n\n→ `int`\n\nThe *sheep*.\n\nint a()",
        ),
        ("```zig\na\n```\n```zig\nb\n```\nc", "a\n\nb\n\nc"),
        ("a\r\n\r\n\r\n--\n-----\n | --- |", "a\n\n--\n\n | --- |"),
        // Code stays as it is.
        ("```\n\\* &lt;\n\n\n---\n~~~\n``\n```text\n`````  \n\\*", "\\* &lt;\n\n\n---\n~~~\n``\n```text\n\n*"),
        ("~~~~ a`b\n~~~\n````\n~~~~", "~~~\n````"),
        ("```text\n    ```\n\\*\n```", "    ```\n\\*"),
        ("   ~~~\n    ~~~\n&lt;\n   ~~~~  \n&gt;", "    ~~~\n&lt;\n\n>"),
        ("~~~\n- item\n    ~~~\n     ~~~\n&lt;\n~~~\n&gt;", "- item\n    ~~~\n     ~~~\n&lt;\n\n>"),
        ("- ```\n      ```\n  \\*\n     ```\n&gt;", "      ```\n  \\*\n\n>"),
        ("- ~~~\n  \t  ~~~\n  &lt;\n  \t ~~~\n&gt;", "  \t  ~~~\n  &lt;\n\n>"),
        ("  +\t~~~\n    &lt;\n       ~~~\n&gt;", "    &lt;\n\n>"),
        ("*    ~~~\n     &lt;\n        ~~~\n&gt;", "     &lt;\n\n>"),
        ("+     ~~~\n      \\*\n     &lt;", "+     ~~~\n      \\*\n     <"),
        ("123456789. ~~~\n           &lt;\n           ~~~\n&gt;", "           &lt;\n\n>"),
        ("1234567890. ~~~\n&lt;", "1234567890. ~~~\n<"),
        (
            "- item\n  1. example\n     ~~~\n     &lt;\n     ~~~\n     &gt;",
            "- item\n  1. example\n\n     &lt;\n\n     >",
        ),
        ("- a\n  - b\n\n  ~~~\n  c\n     ~~~\nend\n\n    ~~~\n&gt;", "- a\n  - b\n\n  c\n\nend\n\n    ~~~\n>"),
        ("`\\* &lt;` \\* ``a ` \\*`` &gt;", "`\\* &lt;` * ``a ` \\*`` >"),
        ("```a``` \\*", "```a``` *"),
        ("an <code>Option\\<[String](file:///a%20b.rs#1,2)\\></code>", "an Option<String>"),
        ("[a](file:///a) [b](https://b) `[c](file:///c)` [d](file:", "a [b](https://b) `[c](file:///c)` [d](file:"),
        (
            "a\n\n    const re = /\\./g;\n\tconst escaped = \"&lt;\";\n    ---\n    ```\n   \\*",
            "a\n\n    const re = /\\./g;\n\tconst escaped = \"&lt;\";\n    ---\n    ```\n   *",
        ),
        ("[`b[0]`](file:///b) c](file:///c)", "`b[0]` c](file:///c)"),
        ("[a] text](file:x)", "[a] text](file:x)"),
        ("[a\\]b](file:x) [c](file:y)", "a]b c"),
        ("[a](https://x) ](file:x)", "[a](https://x) ](file:x)"),
        ("[string[]](file:///a.ts)", "string[]"),
        ("[a [b](file:y)](file:x)", "[a b](file:x)"),
        ("[a](file:[b](file:c)", "[a](file:b"),
        ("- ```rust\n  a\\*\n  ```\n- \\*\n1. ~~~\n   &lt;\n   ~~~", "  a\\*\n\n- *\n\n   &lt;"),
        ("1) ```js\n   /\\./g\n   ```", "   /\\./g"),
        // These stand for nothing.
        ("C:\\new \\é &a \\", "C:\\new \\é &a \\"),
        ("\\`a\\* \\\\*", "`a* \\*"),
        ("```\nnever ends \\*", "never ends \\*"),
    ] {
        let contents = json!({ "kind": "markdown", "value": markdown });
        assert_eq!(documentation(json!({ "contents": contents })), expected, "{markdown}");
    }
}

#[test]
fn a_quote_can_contain_code_and_ordinary_text() {
    for (markdown, expected) in [
        (">     \\* &lt;", ">     \\* &lt;"),
        (">    \\* &lt;", ">    * <"),
        ("   > &lt;\n\n    > &lt;", "   > <\n\n    > &lt;"),
        (">     > &lt;", ">     > &lt;"),
        ("A\n  >     \\*", "A\n  >     \\*"),
        ("> >     &lt;\n> &lt;", "> >     &lt;\n> <"),
        (">\t  \\*\n>\t \\*", ">\t  \\*\n>\t *"),
        ("> words\n>     \\*", "> words\n>     *"),
        ("> Use `a\n\\* &lt;` and &gt;", "> Use `a\n\\* &lt;` and >"),
        ("> Use `a\n&lt;\n> \\*` &gt;", "> Use `a\n&lt;\n> \\*` >"),
        ("> words\n    \\*", "> words\n    *"),
        ("> > a\n>     \\*", "> > a\n>     *"),
        ("- item\n  > quote\n\n    &lt;", "- item\n  > quote\n\n    <"),
        ("1. item\n\n   > note\n\n     \\*", "1. item\n\n   > note\n\n     *"),
        ("> - item\n\n    &lt;", "> - item\n\n    &lt;"),
        ("  > - item\n>\n>       &lt;", "  > - item\n\n>       &lt;"),
        ("> - item\n>\n  >      &lt;", "> - item\n\n  >      <"),
        ("> -\n>       &lt;\n>      &lt;", "> -\n>       &lt;\n>      <"),
        ("> -\n>\n>     \\*", "> -\n\n>     \\*"),
        ("> a\n2. x\n\n    &lt;", "> a\n2. x\n\n    <"),
        ("- >     \\*", "- >     \\*"),
        ("- > ~~~\noutside\n\n    &lt;", "outside\n\n    &lt;"),
        ("- > a\n>     \\*", "- > a\n>     \\*"),
        ("- > a\n> b\n\n    &lt;", "- > a\n> b\n\n    &lt;"),
        ("- > ~~~\n> &lt;", "> <"),
        ("12. a\n\n    >     &lt;", "12. a\n\n    >     &lt;"),
        ("> -     &amp;", "> -     &amp;"),
        ("> -     &lt;\n>     &lt;", "> -     &lt;\n>     <"),
        ("> ~~~\n>     ~~~\n> &lt;\n> ~~~\n&gt;", ">     ~~~\n> &lt;\n\n>"),
        ("> text\n>\n>     &amp;", "> text\n\n>     &amp;"),
        ("> ~~~\n> \\* &lt;\n> ~~~\n\\*", "> \\* &lt;\n\n*"),
        ("> ~~~\n> > &gt;\n&lt;", "> > &gt;\n<"),
        ("~~~\n>     \\*\n> ~~~\n&lt;\n~~~", ">     \\*\n> ~~~\n&lt;"),
    ] {
        assert_eq!(documentation(json!({ "contents": markdown })), expected, "{markdown:?}");
    }
}

#[test]
fn indented_code_in_documentation_can_follow_headings_rules_and_empty_list_items() {
    for (before, spaces) in [
        ("Title\n===", 4),
        ("Title\n-", 4),
        ("Title\n--", 4),
        ("Text\n***", 4),
        ("___", 4),
        (" * * * ", 4),
        ("- - -", 4),
        ("Text\n- - -", 4),
        ("_\t_\t_", 4),
        ("- ***", 6),
        ("+ 1. - - -", 9),
        ("- item\n# Heading", 4),
        ("-", 6),
        ("+", 6),
        ("1.", 7),
        ("1. here\n2.", 7),
        ("-\n", 4),
    ] {
        let code = format!("{}\\* &lt;", " ".repeat(spaces));
        let contents = format!("{before}\n{code}");
        let shown = documentation(json!({ "contents": contents }));
        assert_eq!(shown, format!("{}\n{code}", before.trim_end_matches(' ')), "{before:?}");
    }
    // Three extra spaces beyond the item's content column still start ordinary text.
    let contents = "12)\n       &lt;";
    assert_eq!(documentation(json!({ "contents": contents })), "12)\n       <");
    let contents = "===\n    &lt;";
    assert_eq!(documentation(json!({ "contents": contents })), "===\n    <");
    for (source, expected) in [
        ("- a\n-\n    &lt;", "- a\n-\n    <"),
        ("- a\n--\n    &lt;", "- a\n--\n    <"),
        ("- a\ncontinued\n\n    &lt;", "- a\ncontinued\n\n    <"),
        ("- a\n  - b\ncontinued\n\n      &lt;", "- a\n  - b\ncontinued\n\n      <"),
        ("- item\n~~~\n    ~~~\n&lt;\n~~~\n&gt;", "- item\n\n    ~~~\n&lt;\n\n>"),
        ("- +\n\n    &lt;", "- +\n\n    <"),
    ] {
        assert_eq!(documentation(json!({ "contents": source })), expected, "{source}");
    }
}

#[test]
fn inline_code_in_documentation_can_continue_in_the_same_paragraph() {
    for (markdown, expected) in [
        ("- ~~~\n> ~~~\n> &lt;\n> ~~~", "> &lt;"),
        ("[a](file:bad [b](file:c))", "[a](file:bad b)"),
        (r"Use `a \* &lt;", "Use `a * <"),
        ("x `a\n\\* &lt;\n\ny`", "x `a\n* <\n\ny`"),
        (r"Use `a ``\*`` &lt;", r"Use `a ``\*`` <"),
        ("- ~~~\n  x\n~~~\n\\* &lt;\n~~~", "  x\n\n\\* &lt;"),
        ("[f](file:///tmp/a(b).ts)", "f"),
        (r"[f](file:///tmp/a\)b.ts)", "f"),
        ("[f](file:a(b)", "[f](file:a(b)"),
        ("Use `a\n\\* &lt;` and &gt;", "Use `a\n\\* &lt;` and >"),
        ("Use `a\n    \\* &lt;` and &gt;", "Use `a\n    \\* &lt;` and >"),
        ("`a\n    \n&lt;", "`a\n\n<"),
        ("``a  \n` &lt;\nb ``` \\*`` &gt;  \n.", "``a  \n` &lt;\nb ``` \\*`` >\n."),
        ("`a\n. &lt;\nend. &gt;`", "`a\n. &lt;\nend. &gt;`"),
        ("Use `a\n2. &lt;` and &gt;", "Use `a\n2. &lt;` and >"),
        ("Use `a\n002) &lt;` and &gt;", "Use `a\n002) &lt;` and >"),
        ("Version\n2. release\n\n    \\* &lt;", "Version\n2. release\n\n    \\* &lt;"),
        ("Use\n    `a\n&lt;` and &gt;", "Use\n    `a\n&lt;` and >"),
        ("`a\n01. &gt;\n1. `b\n2. &lt;", "`a\n01. >\n1. `b\n2. <"),
        ("`a\n## Heading &lt;\n&gt;", "`a\n## Heading <\n>"),
        ("### Heading `a\n&lt;", "### Heading `a\n<"),
        ("Title `a\n===\n&lt;", "Title `a\n===\n<"),
        ("- `a\n===\n&lt;`", "- `a\n===\n&lt;`"),
        ("`a\n*\n2.\n&lt;` &gt;", "`a\n*\n2.\n&lt;` >"),
        ("`a\n__\n_*_\n&lt;` &gt;", "`a\n__\n_*_\n&lt;` >"),
        ("`a\n######\n&lt;\n`b\n#\t&gt;", "`a\n######\n<\n`b\n#\t>"),
        ("`a\n####### &lt;\n#number &gt;`", "`a\n####### &lt;\n#number &gt;`"),
        ("`a\n    # &lt;` &gt;", "`a\n    # &lt;` >"),
        ("`a\n\n\\*\n`b\n---\n&lt;\n`c\n```\n&amp;\n```\n&gt;", "`a\n\n*\n`b\n\n<\n`c\n\n&amp;\n\n>"),
        ("- `a\n  &lt;`\n- `b\n- &gt;", "- `a\n  &lt;`\n- `b\n- >"),
    ] {
        assert_eq!(documentation(json!({ "contents": markdown })), expected, "{markdown}");
    }
}

/// With time that grows with the square of the length, each of these would need minutes.
#[test]
fn a_huge_documentation_is_read_in_time() {
    let start = Instant::now();
    // Removing a marker must not make us scan the same long line again for a rule.
    documentation(json!({ "contents": format!("{}end", "- ".repeat(250_000)) }));
    // A stack of opening brackets must not make each unfinished link search to the end of the line.
    documentation(json!({ "contents": "[".repeat(500_000) + &"](file:".repeat(500_000) }));
    for part in ["](file:", "[](file:", "[a](file:b)", "`", "`a", "&", "\\", "[", "- ", "~~~\n", "- ```\n"] {
        documentation(json!({ "contents": part.repeat(4 * 1024 * 1024 / part.len()) }));
    }
    assert!(start.elapsed() < Duration::from_secs(60), "{:?}", start.elapsed());
}

#[test]
fn documentation_has_an_end() {
    const MOST: usize = 65_536;
    let whole = "é".repeat(MOST / 2);
    assert_eq!(documentation(json!({ "contents": whole })), whole);
    // The limit is in the middle of the last letter that fits.
    let cut = documentation(json!({ "contents": format!("a{whole}") }));
    assert_eq!(cut, format!("a{}\n… cut off", "é".repeat(MOST / 2 - 1)));
}

#[test]
fn a_formatter_can_have_nothing_to_change() {
    for answer in [Value::Null, json!([])] {
        assert_eq!(read_with(&FORMAT, point(0, 0), answer, "abc", OPEN), Ok(Response::Edits(vec![])));
    }
}

/// clangd counts the CR as a part of the line, and sorts includes with an edit that ends behind it.
#[test]
fn a_line_ending_that_stays_is_not_put_in_again() {
    let insert_after = |text: &str, end: Point, new: &str| {
        let answer = json!([{ "range": range(point(0, 0), end), "newText": new }]);
        let Ok(Response::Edits(edits)) = read_with(&FORMAT, point(0, 0), answer, text, OPEN) else {
            panic!("{text:?}")
        };
        edits[0].insert.clone()
    };
    assert_eq!(insert_after("é😀\r\na\r\n", point(1, 2), "a\r\né😀\r"), "a\r\né😀");
    assert_eq!(insert_after("é😀\r\na\r\n", point(0, 4), "b\r"), "b");
    assert_eq!(insert_after("a\r\n", point(0, 2), "b"), "b");
    // Here the old one is replaced, or a new one is wanted.
    assert_eq!(insert_after("a\rb", point(1, 0), "c\r"), "c\r");
    assert_eq!(insert_after("é😀\rb", point(0, 3), "c\r"), "c\r");
    // Two edits in one line, and one in the next, which is shorter.
    let edit = |line, start, end, new| json!({ "range": range(point(line, start), point(line, end)), "newText": new });
    let answer = json!([edit(0, 0, 1, "x"), edit(0, 1, 4, "y\r"), edit(1, 0, 2, "z\r")]);
    let Ok(Response::Edits(edits)) = read_with(&FORMAT, point(0, 0), answer, "abc\r\na\r\n", OPEN) else {
        panic!("refused")
    };
    assert_eq!(edits.iter().map(|edit| edit.insert.as_str()).collect::<Vec<_>>(), ["x", "y", "z"]);
}

/// Going through the text from its start for each edit takes minutes, and all other questions wait meanwhile.
#[test]
fn many_edits_with_line_endings_take_no_longer_than_few() {
    let edit = |line| json!({ "range": range(point(line, 0), point(line, 2)), "newText": "b\r" });
    let answer = (0..100_000).map(edit).collect();
    let start = Instant::now();
    let answer = read_with(&FORMAT, point(0, 0), Value::Array(answer), &"a\r\n".repeat(100_000), OPEN);
    assert!(start.elapsed() < Duration::from_secs(20));
    let Ok(Response::Edits(edits)) = answer else { panic!("refused") };
    assert!(edits.iter().all(|edit| edit.insert == "b"));
}

#[test]
fn only_exact_tests_in_this_document_give_places_and_names() {
    let item = json!({"kind":"cargo",
        "location":{"targetUri":address(),"targetSelectionRange":range(point(0,3),point(0,6))},
        "args":{"cargoArgs":["test","--package","shop","--test","basket","--features","optional","--features=two,three","--release","--","--features","ignored"],
                "executableArgs":["a::one","--exact","--nocapture"], "overrideCargo":"not cargo"}});
    let tests = |item: Value| read_with(&LanguageAsk::RustTests, point(0, 0), json!([item]), "fn one() {}", OPEN);
    let mut library = item.clone();
    library["args"]["cargoArgs"] = json!(["test", "--package", "path+file:///project#shop@0.1.0", "--lib"]);
    for (answer, group) in [(item.clone(), "shop · test basket"), (library, "shop · lib")] {
        let features = if group == "shop · lib" { vec![] } else { vec!["optional".into(), "two,three".into()] };
        let test = protocol::RustTest { features, group: group.into(), name: "a::one".into(), at: point(0, 3) };
        assert_eq!(tests(answer), Ok(Response::RustTests(vec![test])));
    }
    for (pointer, value) in [
        ("/kind", "shell"),
        ("/args/cargoArgs/0", "check"),
        ("/args/cargoArgs/1", "--doc"),
        ("/args/cargoArgs/3", "--bench"),
        ("/args/executableArgs/1", "--nocapture"),
        ("/location/targetUri", "file:///other.rs"),
    ] {
        let mut other = item.clone();
        *other.pointer_mut(pointer).unwrap() = value.into();
        assert_eq!(tests(other), Ok(Response::RustTests(vec![])));
    }
    let mut outside = item;
    outside["location"]["targetSelectionRange"] = range(point(1, 0), point(1, 1));
    assert_eq!(tests(outside), Err(Refusal::Failed(Failure::Stale)));
}
