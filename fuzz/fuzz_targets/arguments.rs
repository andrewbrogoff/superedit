//! Splits random text into arguments. Nothing may crash, and arguments that are written out come back.
#![no_main]

use libfuzzer_sys::fuzz_target;
use text::split_arguments;

fuzz_target!(|input: (&str, Vec<String>, bool)| {
    let (text, arguments, has_escapes) = input;
    let written = |argument: &String| format!("'{}'", argument.replace('\'', r#"'"'"'"#));
    let write = |arguments: &[String]| arguments.iter().map(written).collect::<Vec<_>>().join(" ");
    assert_eq!(split_arguments(&write(&arguments), has_escapes).as_ref(), Ok(&arguments));
    match split_arguments(text, has_escapes) {
        Ok(read) => {
            assert!(read.iter().map(String::len).sum::<usize>() <= text.len());
            assert_eq!(split_arguments(&write(&read), has_escapes), Ok(read));
        }
        Err(quote) => assert!(text.contains(quote)),
    }
});
