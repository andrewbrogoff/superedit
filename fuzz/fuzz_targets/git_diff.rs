//! Feeds random bytes to the reader of Git's diffs.
//! Every diff it accepts must be written back as the same bytes, because Git gets those to stage the user's choice.
//! Cutting its hunks must lose no line and leave nothing to cut.

#![no_main]

use git::patch::Patch;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    check(bytes);
    // Random bytes rarely contain a correct hunk, so give them one to reach the lines and hunks after it.
    check(&[b"diff --git a/a b/a\n@@ -1 +1,2 @@\n", bytes].concat());
});

fn check(diff: &[u8]) {
    if let Some(patch) = Patch::parse(diff) {
        assert_eq!(patch.to_bytes(), diff);
        for hunk in &patch.hunks {
            let pieces = hunk.cut();
            assert_eq!(pieces.iter().flat_map(|piece| piece.lines.clone()).collect::<Vec<_>>(), hunk.lines);
            assert!(pieces.iter().all(|piece| piece.cut() == [piece.clone()]));
        }
    }
}
