//! No address that is taken for a clone is an option, a command, a folder of this computer or one with a password, and its name is one name.
//! Whatever a server prints, a step of the clone is a few plain words.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    if let Some((step, percent)) = git::progress(text) {
        assert!(percent <= 100 && step.len() <= 40 && text.contains(step));
        assert!(step.chars().all(|sign| sign.is_ascii_alphabetic() || sign == ' '));
    }
    let Ok((address, name)) = protocol::clone_address(text) else { return };
    assert!(address == text.trim() && !address.starts_with('-') && !address.contains(char::is_control));
    assert!(name.is_empty() || protocol::project_name(name).is_ok());
    let of_url = address.strip_prefix("https://").or_else(|| address.strip_prefix("ssh://"));
    let before = match of_url {
        Some(rest) => rest.rsplit_once('@').map_or("", |(before, _)| before),
        // Without a user and a server, Git would look for a folder. Before a `::` stands the name of a program.
        None => address.split_once('@').expect("there is a user").0,
    };
    assert!(!before.contains(':') && (of_url.is_some() || !before.contains('/')));
});
