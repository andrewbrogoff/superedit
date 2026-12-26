//! Reads places such as `main.rs:12:5` from random text. Nothing may crash, what stands before the place stays as it is, and a place that
//! is written behind any text without a colon must come back.

#![no_main]

use libfuzzer_sys::fuzz_target;
use text::{place, split_place};

fuzz_target!(|input: (&str, usize, usize)| {
    let (text, line, column) = input;
    let (file, point) = protocol::file_place(text, |name| name.len() == line);
    assert!(text.starts_with(file));
    if point.is_some() {
        assert!(text[file.len()..].starts_with(':'));
        assert!(text.strip_suffix(':').unwrap_or(text).ends_with(|c: char| c.is_ascii_digit()));
    } else {
        assert_eq!(file, text);
    }
    let (before, found) = split_place(text);
    match found {
        Some(_) => {
            assert_eq!(place(text[before.len()..].strip_prefix(':').expect("a colon stands before a place")), found)
        }
        None => assert_eq!(before, text),
    }
    let path = text.replace(':', "");
    assert_eq!(split_place(&format!("{path}:{line}:{column} - error")), (&*path, Some((line, column))));
});
