//! Turns random bytes into an editing session with many carets, undo, redo and saves.
//! The editor must agree with a plain `String` after every action, and undoing everything must bring back the original text.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../crates/text/tests/model/mod.rs"]
mod model;

fuzz_target!(|bytes: &[u8]| model::run(bytes));
