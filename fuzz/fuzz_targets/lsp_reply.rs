//! Feeds random answers to the reader of what language servers say about code.
//! Every place in an answer it accepts must exist in the text, or an edit there would damage the user's file.

#![no_main]

use libfuzzer_sys::fuzz_target;
use lsp::address::{HERE, from_path};
use lsp::answer::{Source, read};
use protocol::{Base, LanguageAsk, Place, Response};
use serde_json::{Value, json};
use text::Point;

const FILE: &str = "/a";

fuzz_target!(|input: (String, [u8; 2], Vec<[u8; 4]>, &[u8])| {
    let (text, [line, utf16], ranges, raw) = input;
    let caret = Point { line: line.into(), utf16: utf16.into() };
    if let Ok(answer) = serde_json::from_slice(raw) {
        check(&text, caret, answer);
    }
    // Random bytes are rarely a good answer, so build some around random places.
    let uri = from_path(FILE, HERE).unwrap();
    let ranges = ranges.iter().map(|[line, start, end_line, end]| {
        json!({ "start": { "line": line, "character": start }, "end": { "line": end_line, "character": end } })
    });
    let edits: Vec<Value> = ranges.clone().map(|range| json!({ "range": range, "newText": text })).collect();
    let locations: Vec<Value> = ranges.map(|range| json!({ "uri": uri, "range": range })).collect();
    check(&text, caret, json!([{ "label": "a" }, { "label": "b", "additionalTextEdits": edits }]));
    check(&text, caret, json!(locations));
    check(&text, caret, json!({ "changes": { &uri: edits } }));
});

fn check(text: &str, caret: Point, answer: Value) {
    let at = Place { path: FILE.into(), version: 1, point: caret };
    let find = |path: &str| Ok(Source { path: path.into(), text: text.into(), base: Base::Version(1) });
    for ask in [LanguageAsk::Complete, LanguageAsk::Definition, LanguageAsk::Rename { name: "new".into() }] {
        let edits = match read(&ask, &at, answer.clone(), &find) {
            Ok(Response::Locations(found)) => {
                assert!(found.iter().all(|place| exists(text, place.start) && exists(text, place.end)));
                continue;
            }
            Ok(Response::Completions(found)) => found.into_iter().map(|completion| completion.edits).collect(),
            Ok(Response::Rename { files, .. }) => files.into_iter().map(|file| file.edits).collect::<Vec<_>>(),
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
