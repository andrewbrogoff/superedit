//! Feeds random first lines of a file to the reader that says which program runs the script.
//! However a line names a program, the same name must come out.
#![no_main]

#[path = "../../crates/ui/src/first_line.rs"]
mod first_line;

use first_line::program;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|line: &str| {
    if let Some(name) = program(line) {
        assert!(line.starts_with("#!") && line.contains(name));
        assert!(!name.contains(|sign: char| sign == '/' || sign.is_whitespace()));
    }

    let name = line.split(|sign: char| sign == '/' || sign.is_whitespace()).next().unwrap();
    let name = name.trim_end_matches(|sign: char| sign.is_ascii_digit() || sign == '.');
    if !name.is_empty() && name != "env" && !name.starts_with('-') {
        let rest = line.replace('/', " ");
        for start in ["#!", "#! /bin/", "#!/usr/bin/env ", "#!/usr/bin/env -S -i "] {
            for version in ["", "3", "3.12"] {
                assert_eq!(program(&format!("{start}{name}{version} {rest}")), Some(name));
            }
        }
    }
});
