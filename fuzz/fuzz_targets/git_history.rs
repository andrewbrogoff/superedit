//! Compare the history reader with the changes we put in a Git log, keeping file names as arbitrary bytes.
#![no_main]

#[allow(dead_code, reason = "the branches have a target of their own")]
#[path = "../../crates/git/src/records.rs"]
mod records;

use libfuzzer_sys::fuzz_target;
use records::changes;

fuzz_target!(|input: &[u8]| {
    for change in changes(input) {
        assert!(!change.name.is_empty());
        if change.is_version(Some(change.at)) {
            assert!(change.is_version(None));
        }
    }

    // A name can look like a header, contain newlines, or use the disk's own encoding. Only NUL separates fields.
    let name = input.split(|byte| *byte == 0).next().unwrap();
    let name = if name.is_empty() { b"file" } else { name };
    let mut log = b"/abc 17\0\n:100644 100644 a a R100\0old\0".to_vec();
    assert!(changes(&log).next().is_none(), "missing rename destination");
    log.extend(name);
    log.extend(b"\0:100644 000000 b 0 D\0");
    log.extend(name);
    log.extend(b"\0:120000 000000 c 0 D\0link\0/def 23\0\n:100644 100755 d d M\0mode\0");
    log.extend(b":120000 100644 e e T\0regular\0:100644 120000 f g T\0link\0");
    log.extend(b":100644 100644 b c M\0changed\0");

    let mut entries = changes(&log);
    let moved = entries.next().unwrap();
    assert_eq!(moved.name, b"old");
    assert!(!moved.is_deleted_file());
    let gone = entries.next().unwrap();
    assert_eq!((gone.at, gone.time, gone.name), ("abc", 17, name));
    assert!(gone.is_deleted_file());
    assert!(!entries.next().unwrap().is_deleted_file());
    let mode = entries.next().unwrap();
    assert_eq!((mode.at, mode.time), ("def", 23));
    assert!(!mode.is_version(None));
    let regular = entries.next().unwrap();
    assert!(regular.is_version(Some("d")));
    assert!(!regular.is_version(Some("e")));
    let link = entries.next().unwrap();
    assert!(link.is_version(None));
    assert!(!link.is_version(Some("e")));
    let changed = entries.next().unwrap();
    assert!(changed.is_version(Some("b")));
    assert!(!changed.is_version(Some("c")));
    assert!(entries.next().is_none());
});
