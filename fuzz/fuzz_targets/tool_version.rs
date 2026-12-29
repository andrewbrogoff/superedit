//! Check tool replies without launching a process. A bad first word must not let a later number through.
#![no_main]

use backend::tool_version;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (&str, &str)| {
    let (answer, prefix) = input;
    for name in [prefix, "", "Python ", "v"] {
        let expected = answer.strip_prefix(name).and_then(|rest| {
            let rest = rest.trim_start();
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            rest.as_bytes().first()?.is_ascii_digit().then_some(&rest[..end])
        });
        assert_eq!(tool_version(answer, name), expected);
    }
    let valid = format!("{prefix}\t3.12.1 {answer}");
    assert_eq!(tool_version(&valid, prefix), Some("3.12.1"));
    let invalid = format!("{prefix}unknown 3.12.1 {answer}");
    assert_eq!(tool_version(&invalid, prefix), None);
});
