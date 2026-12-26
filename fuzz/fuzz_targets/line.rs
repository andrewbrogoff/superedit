//! Cuts random bytes into lines, with a random limit. The standard library must cut them in the same places.

#![no_main]

use libfuzzer_sys::fuzz_target;
use protocol::line::{Line, read_line};

fuzz_target!(|input: (u8, &[u8])| {
    let (limit, mut bytes) = (usize::from(input.0) + 1, input.1);
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        let is_whole = line.len() < limit || line.len() == limit && line.ends_with(b"\n");
        let expected = if is_whole { Line::Whole(line.into()) } else { Line::TooLong };
        assert_eq!(read_line(&mut bytes, limit).unwrap(), Some(expected));
    }
    assert_eq!(read_line(&mut bytes, limit).unwrap(), None);
});
