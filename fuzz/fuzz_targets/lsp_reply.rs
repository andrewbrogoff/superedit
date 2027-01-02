//! Feeds random answers to the reader of what language servers say about code.
//! Every place in an answer it accepts must exist in the text, or an edit there would damage the user's file.
//! Problems may have any place, but each one that can be read must arrive, whatever the server uses as the name of the rule.

#![no_main]

use libfuzzer_sys::fuzz_target;
use lsp::address::{HERE, from_path};
use lsp::answer::{Source, problems, read};
use protocol::{Base, LanguageAsk, Place, Response};
use serde_json::{Value, json};
use text::Point;

const FILE: &str = "/a";

fuzz_target!(|input: (String, [u8; 2], Vec<[u8; 4]>, &[u8])| {
    let (text, [line, utf16], ranges, raw) = input;
    let _ = lsp::answer::check_javascript(&text);
    let caret = Point { line: line.into(), utf16: utf16.into() };
    let raw: Option<Value> = serde_json::from_slice(raw).ok();
    if let Some(answer) = raw.clone() {
        let _ = problems(answer.clone(), "tool");
        check(&text, caret, answer);
    }
    // Random bytes are rarely a good answer, so build some around random places.
    let uri = from_path(FILE, HERE).unwrap();
    let ranges = ranges.iter().map(|[line, start, end_line, end]| {
        json!({ "start": { "line": line, "character": start }, "end": { "line": end_line, "character": end } })
    });
    for code in [json!(text), raw.unwrap_or_default()] {
        let found = ranges.clone().map(|range| json!({ "range": range, "message": "", "code": code })).collect();
        let forwards = ranges.clone().filter(|range| {
            let of = |end: &str| (range[end]["line"].as_u64(), range[end]["character"].as_u64());
            of("start") <= of("end")
        });
        let read = problems(found, "tool").unwrap();
        assert_eq!(read.len(), forwards.count());
        assert!(read.iter().all(|problem| problem.code.as_deref() != Some("")));
    }
    for range in ranges.clone().take(1) {
        check(
            &text,
            caret,
            json!([{"kind":"cargo","location":{"targetUri":uri,"targetSelectionRange":range},
            "args":{"cargoArgs":["test","--package","one","--lib","--features",text],"executableArgs":[text,"--exact"]}}]),
        );
    }
    let edits: Vec<Value> = ranges.clone().map(|range| json!({ "range": range, "newText": text })).collect();
    let locations: Vec<Value> = ranges.map(|range| json!({ "uri": uri, "range": range })).collect();
    check(&text, caret, json!([{ "label": "a" }, { "label": "b", "additionalTextEdits": edits }]));
    check(&text, caret, json!(locations));
    check(&text, caret, json!(edits));
    check(&text, caret, json!({ "changes": { &uri: edits } }));
    let edit = json!({ "documentChanges": [{ "textDocument": { "uri": uri, "version": 1 }, "edits": edits }] });
    check(
        &text,
        caret,
        json!([{ "title": text, "kind": "quickfix", "edit": edit }, { "title": text, "edit": { "changes": { &uri: edits } } }]),
    );
    check(&text, caret, json!({ "contents": [text, { "language": text, "value": text }] }));
});

fn check(text: &str, caret: Point, answer: Value) {
    let at = Place { path: FILE.into(), version: 1, point: caret };
    let has_mark = text.starts_with('\u{feff}');
    let find = |path: &str| {
        let (path, text, base) = (path.into(), text.into(), Base::Version(1));
        Ok(Source { path, text, base, number: Some(1), has_mark })
    };
    // Any text will do, but not one without end.
    if let Ok(Response::Documentation(found)) = read(&LanguageAsk::Hover, &at, answer.clone(), &find) {
        assert!(found.len() < 70_000);
    }
    let (rename, format) = (LanguageAsk::Rename { name: "new".into() }, LanguageAsk::Format { tab: 4, spaces: true });
    let fixes = LanguageAsk::Fixes { server: "ty".into() };
    let asks = [
        LanguageAsk::Complete,
        LanguageAsk::Definition,
        LanguageAsk::Uses,
        LanguageAsk::RustTests,
        rename,
        format,
        fixes,
    ];
    for ask in asks {
        let edits = match read(&ask, &at, answer.clone(), &find) {
            Ok(Response::RustTests(tests)) => {
                assert!(tests.iter().all(|test| exists(text, test.at)));
                continue;
            }
            Ok(Response::Locations(found)) => {
                assert!(found.iter().all(|place| exists(text, place.start) && exists(text, place.end)));
                continue;
            }
            Ok(Response::Uses { files, .. }) => {
                for lines in files.iter().map(|file| &file.lines) {
                    assert!(lines.windows(2).all(|pair| pair[0].start.line < pair[1].start.line));
                    for line in lines {
                        assert!(exists(text, line.start) && exists(text, line.end) && line.start <= line.end);
                        // What the window marks must be in the text of the row.
                        let shown = line.cut..=line.cut + line.text.encode_utf16().count() as u32;
                        assert!(shown.contains(&line.start.utf16) && line.start.line == line.end.line);
                    }
                }
                continue;
            }
            Ok(Response::Completions(found)) => found.into_iter().map(|completion| completion.edits).collect(),
            Ok(Response::Rename { files, .. }) => files.into_iter().map(|file| file.edits).collect::<Vec<_>>(),
            Ok(Response::Edits(edits)) => vec![edits],
            Ok(Response::Fixes(fixes)) => {
                // The window shows each title in one line.
                let is_short = |title: &str| title.chars().count() <= 200 && !title.contains(char::is_control);
                assert!(fixes.len() <= 100 && fixes.iter().all(|fix| is_short(&fix.title)));
                fixes.into_iter().flat_map(|fix| fix.files).map(|file| file.edits).collect()
            }
            _ => continue,
        };
        for edits in edits {
            assert!(edits.iter().all(|edit| exists(text, edit.start) && exists(text, edit.end)));
            assert!(edits.windows(2).all(|pair| pair[0].end <= pair[1].start));
        }
    }
}

/// Whether the text has this line, and the column is not inside a character.
fn exists(text: &str, point: Point) -> bool {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let Some(line) = text.split('\n').nth(point.line as usize) else { return false };
    char::decode_utf16(line.encode_utf16().take(point.utf16 as usize)).all(|character| character.is_ok())
}
