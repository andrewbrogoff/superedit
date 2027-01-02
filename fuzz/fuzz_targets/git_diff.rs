//! Feeds random bytes to the reader of Git's diffs.
//! Cutting its hunks must lose no line and leave nothing to cut. What is written for Git with some of the lines must be a diff again, and
//! must still begin with the same old lines.

#![no_main]

use git::patch::{Patch, RawHunk, select_lines};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    check(bytes);
    // Random bytes rarely contain a correct hunk, so give them one to reach the lines and hunks after it.
    check(&[b"diff --git a/a b/a\n@@ -1 +1,2 @@\n", bytes].concat());
});

fn check(diff: &[u8]) {
    // Git ends every line that it prints.
    if let Some(patch) = Patch::parse(diff).filter(|_| diff.ends_with(b"\n")) {
        for hunk in &patch.hunks {
            let pieces = hunk.cut();
            assert_eq!(pieces.iter().flat_map(|piece| piece.lines.clone()).collect::<Vec<_>>(), hunk.lines);
            assert!(pieces.iter().all(|piece| piece.cut() == [piece.clone()]));
            let (none, some) = ([].into(), (0..u32::from(diff[0])).step_by(2).collect());
            let hunk = std::slice::from_ref(hunk);
            assert!(select_lines(hunk, &none, &none, false).is_empty());
            for added_first in [false, true] {
                let selected = select_lines(hunk, &some, &some, added_first);
                for selected in &Patch::parse(&selected).expect("a diff").hunks {
                    assert_eq!(old_lines(selected), old_lines(&hunk[0]));
                }
            }
        }
    }
}

fn old_lines<'a>(hunk: &RawHunk<'a>) -> Vec<&'a [u8]> {
    hunk.lines.iter().filter(|line| matches!(line[0], b' ' | b'-')).map(|line| &line[1..]).collect()
}
