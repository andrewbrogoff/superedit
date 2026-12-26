//! Hides the line that names the Python of an environment behind random others. It must be found all the same.

#![no_main]

use backend::home_of;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (&str, &str)| {
    let (others, home) = input;
    let _ = home_of(home);
    if home_of(others).is_none() {
        let text = format!("{others}\nhome = {home}\n");
        assert_eq!(home_of(&text), text[others.len() + 1..].lines().next().map(|line| line["home =".len()..].trim()));
    }
});
