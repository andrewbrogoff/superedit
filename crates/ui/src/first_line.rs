//! Tells which program runs a script, by its first line. Many scripts have no ending in their name, and would stay without colours.
//! It uses only the standard library, so that a fuzz target can feed it any line.

/// The name of the program without its version, such as `python` of `#!/usr/bin/env -S python3.12 -u`.
pub(crate) fn program(line: &str) -> Option<&str> {
    let words = line.strip_prefix("#!")?.split_whitespace().filter(|word| !word.starts_with('-'));
    let mut names = words.map(|word| word.rsplit('/').next().unwrap_or_default());
    let name = names.next().filter(|name| *name != "env").or_else(|| names.next())?;
    Some(name.trim_end_matches(|sign: char| sign.is_ascii_digit() || sign == '.'))
}
