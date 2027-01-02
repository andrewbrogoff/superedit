//! No name and no password in an address reaches the screen, whatever a server, a hook or a helper prints around it.
#![no_main]

use git::without_passwords;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    let clean = without_passwords(text);
    for address in clean.split("://").skip(1) {
        let end = address.find(|sign: char| sign.is_whitespace() || "/?#".contains(sign));
        assert!(!address[..end.unwrap_or(address.len())].contains('@'), "{clean}");
    }
    if !text.contains('@') {
        assert_eq!(clean, text, "nothing else is taken away");
    }
});
