//! Random pieces of terminal output and random receipts. The limits hold, a receipt that cannot be right is refused, and
//! once everything is confirmed there is room again.
#![no_main]

#[path = "../../crates/backend/src/terminal/flow.rs"]
mod flow;
use flow::{Flow, MOST_IN_PIECE};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|steps: Vec<(bool, u64)>| {
    let (mut flow, mut sent, mut confirmed) = (Flow::default(), 0, 0);
    let mut ends = Vec::new();
    for (is_receipt, number) in steps {
        if is_receipt {
            // Half of them are near the truth, or hardly any would be right.
            let through = if number % 2 == 0 { number } else { confirmed + number / 2 % (sent - confirmed + 2) };
            let is_right = confirmed <= through && through <= sent;
            assert_eq!(flow.confirm(through), is_right);
            if is_right {
                confirmed = through;
                ends.retain(|end| *end > confirmed);
            }
        } else if flow.room() > 0 {
            let bytes = number as usize % flow.room() + 1;
            flow.sent(bytes);
            sent += bytes as u64;
            ends.push(sent);
        }
        assert!(sent - confirmed <= 256 * 1024 && ends.len() <= 16);
        assert_eq!(flow.room() == 0, sent - confirmed == 256 * 1024 || ends.len() == 16);
        assert!(flow.room() <= MOST_IN_PIECE);
    }
    assert!(flow.confirm(sent));
    assert_eq!(flow.room(), MOST_IN_PIECE);
});
