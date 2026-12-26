//! How much memory a replacement needs that would make the text far too large. This is a program of its own, because the system only
//! knows the memory of a whole program.

#![cfg(target_os = "linux")]

use std::fs;
use text::{MAX_BYTES, Pattern, Query};

#[test]
fn a_text_that_would_get_far_too_large_is_never_made() {
    let text = "a".repeat(1 << 20);
    // A gigabyte each: many matches with a long text, and one match that is there a thousand times.
    for (wanted, with) in [("a", "x".repeat(1 << 10)), (".+", "$0".repeat(1 << 10))] {
        let pattern = Pattern::new(&Query { text: wanted.into(), regex: true, ..Query::default() }).unwrap();
        assert_eq!(pattern.replacements(&text, None, &with, MAX_BYTES, &[]), None);
    }
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let most = status.lines().find_map(|line| line.strip_prefix("VmHWM:")).unwrap().trim();
    let kilobytes: usize = most.strip_suffix(" kB").unwrap().parse().unwrap();
    assert!(kilobytes < 100_000, "{most}");
}
