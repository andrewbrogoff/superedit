//! The option that keeps SSH from asking comes right behind the program, whatever the user's own command looks like, and nothing else changes.
#![no_main]

use git::ssh_that_never_asks;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|parts: (&str, &str, &str)| {
    let (value, folder, options) = parts;
    for command in [value, folder, options] {
        if let Some(quiet) = ssh_that_never_asks(command) {
            // The command can have such an option of its own.
            let adds = |option: &str| {
                quiet
                    .match_indices(option)
                    .any(|(at, _)| quiet[..at].to_owned() + &quiet[at + option.len()..] == command)
            };
            assert!(adds(" -o BatchMode=yes") || adds(" -batch"), "{quiet}");
        }
    }
    // Quoted in the two ways that a shell knows.
    let single = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let double = format!("\"{}\"", value.replace('\\', r"\\").replace('"', "\\\""));
    let start = format!(" ONE={} TWO={double} {}", single(value), single(&format!("{folder}/ssh")));
    let quiet = ssh_that_never_asks(&format!("{start} {options}"));
    assert_eq!(quiet, Some(format!("{start} -o BatchMode=yes {options}")));
});
