//! Feeds random paths and addresses to the code that turns one into the other.
//! A path with an address must come back from it, and an address we accept must give a path that has one.

#![no_main]

use libfuzzer_sys::fuzz_target;
use lsp::address::{System, from_path, to_path};

fuzz_target!(|text: &str| {
    for system in [System::Unix, System::Windows] {
        check(text, system);
        if let Some(path) = to_path(text, system) {
            check(&path, system);
            assert!(from_path(&path, system).is_some(), "{path}");
        }
        // Random text rarely starts like an address, so give it that start.
        if let Some(path) = to_path(&format!("file://{text}"), system) {
            assert!(from_path(&path, system).is_some(), "{path}");
        }
    }
});

fn check(path: &str, system: System) {
    let Some(address) = from_path(path, system) else { return };
    let back = to_path(&address, system).unwrap();
    match system {
        System::Unix => assert_eq!(back, path),
        // The spelling of a Windows path can change, but not a second time.
        System::Windows => assert!(back.eq_ignore_ascii_case(&path.replace('/', "\\"))),
    }
    assert_eq!(from_path(&back, system), Some(address));
}
