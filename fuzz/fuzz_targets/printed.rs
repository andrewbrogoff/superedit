//! Prints random text in pieces, with everything that a terminal understands. It must become plain text of a limited size, and the edits
//! must lead to the same text.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../crates/text/tests/printing/mod.rs"]
mod printing;

fuzz_target!(|pieces: Vec<(u16, &str)>| {
    // Only repeated pieces get beyond the limit.
    printing::check(pieces.into_iter().take(50).map(|(times, piece)| (usize::from(times), piece)))
});
