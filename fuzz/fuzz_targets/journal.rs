//! Turns random bytes into an editing session that ends in a crash, then cuts or overwrites part of its journal.
//! A cut journal must give the text of its last complete line, and damage must be reported and kept.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../crates/journal/tests/damage/mod.rs"]
mod damage;
#[path = "../../crates/journal/tests/session/mod.rs"]
mod session;

fuzz_target!(|input: (u16, [u8; 4], &[u8])| {
    let (place, garbage, actions) = input;
    let state = std::env::temp_dir().join(format!("superedit-fuzz-journal-{}", std::process::id()));
    let mut crashed = damage::Crashed::new(&state, &actions[..actions.len().min(400)]);
    let place = usize::from(place) % crashed.bytes.len();
    crashed.check_overwritten(place, &garbage);
    crashed.check_cut(place);
    std::fs::remove_dir_all(&state).unwrap();
});
