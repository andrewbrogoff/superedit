//! Replaces matches of a regular expression with random text. Whatever that says, it must neither crash nor get larger than allowed.
//! With a second `$` and `\` for each one, it must be put in as it is.

#![no_main]

use libfuzzer_sys::fuzz_target;
use std::sync::LazyLock;
use text::{Buffer, Group, Pattern, Query};

const MOST: usize = 1 << 16;

/// Made only once, because that takes much longer than using them.
static PATTERNS: LazyLock<[Pattern; 4]> = LazyLock::new(|| {
    ["a", "(a)(b)?", "(.)(.)(.)(.)(.)(.)(.)(.)(.)(.)(.)", r"(\w+)|(\s)"]
        .map(|text| Pattern::new(&Query { text: text.into(), regex: true, ..Query::default() }).expect("it is valid"))
});

fuzz_target!(|input: (u8, &str, &str)| {
    let (pattern, text, with) = input;
    let pattern = &PATTERNS[usize::from(pattern) % PATTERNS.len()];
    let replaced = |with: &str| {
        let (edits, count) = pattern.replacements(text, None, with, MOST, &[])?;
        let mut buffer = Buffer::new(text).ok()?;
        buffer.edit(edits, Group::New).expect("the edits are in the text");
        assert!(buffer.text().len() <= MOST);
        Some((buffer.text(), count))
    };
    replaced(with);
    let Some((after, count)) = replaced(&with.replace('$', "$$").replace('\\', r"\\")) else { return };

    let (mut expected, mut end) = (String::new(), 0);
    let found: Vec<_> = pattern.find(text, &|| true).collect();
    for found in &found {
        expected = expected + &text[end..found.start] + with;
        end = found.end;
    }
    assert_eq!((after, count), (expected + &text[end..], found.len()));
});
