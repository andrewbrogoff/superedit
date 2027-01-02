//! Reads random text as an `.editorconfig`. A last section that names the file letter for letter must count, whatever stands before it.
#![no_main]

use libfuzzer_sys::fuzz_target;
use protocol::Indentation;

fuzz_target!(|input: (&str, &str)| {
    let (rules, path) = input;
    backend::indentation([(rules, path)].into_iter());
    let count = path.chars().count();
    if path.contains(['\n', '\r']) || !(1..1024).contains(&count) {
        return;
    }
    let name: String = path.chars().flat_map(|character| ['\\', character]).collect();
    let rules = format!("{rules}\n[/{name}]\nindent_style = tab\nindent_size = 3\ntab_width = 5");
    let expected = Indentation { tabs: Some(true), level: Some(3), tab: Some(5) };
    assert_eq!(backend::indentation([(rules.as_str(), path)].into_iter()), expected);
});
