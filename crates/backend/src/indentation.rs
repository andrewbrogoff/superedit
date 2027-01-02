//! Reads how a project wants a file to be indented, from its `.editorconfig` files. <https://spec.editorconfig.org> describes them.
//!
//! They come with a cloned repository, and they count in a folder that the user does not trust too, because nothing in them can run. But they
//! can be made to take forever or to fill the memory. So each section's glob becomes an expression of the `regex` crate, whose time and
//! memory have a limit whatever it says. The `ec4rs` crate, which reads such files too, tries all possibilities instead: 24 times
//! `{a,aa}` take it more than a second, and each further one twice as long.
//!
//! The search for these files goes on above the open folder, up to the first with `root = true`, as the specification has it. A project can be a
//! part of a larger one, and every other tool takes the same files. A `.gitignore` above the open folder can be meant for something else, but
//! someone who puts an `.editorconfig` into the home folder means all projects in it.

use crate::files::open_regular;
use crate::walk::MOST_RULES;
use protocol::{Indentation, TAB_COLUMNS};
use regex::Regex;
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Read;
use std::ops::RangeInclusive;
use std::path::{MAIN_SEPARATOR_STR, Path};

/// The longest glob that the specification asks for. A file matches none that is longer.
const LONGEST_GLOB: usize = 1024;

/// What else a file says, such as 99999999, is a mistake. Then it counts as if it said nothing.
const COLUMNS: RangeInclusive<u8> = 1..=16;

const KEYS: [&str; 3] = ["indent_style", "indent_size", "tab_width"];

/// What the files above this one say. It need not exist.
pub fn indentation_of(path: &str) -> Indentation {
    let mut files = Vec::new();
    let mut room = MOST_RULES;
    for folder in Path::new(path).ancestors().skip(1) {
        let Some(rules) = read(&folder.join(".editorconfig"), room) else { continue };
        let below = Path::new(path).strip_prefix(folder).expect("the file is below each of them").to_string_lossy();
        room = room.saturating_sub(rules.len() as u64);
        let is_root = is_root(&rules);
        files.push((rules, below.replace(MAIN_SEPARATOR_STR, "/")));
        if is_root {
            break;
        }
    }
    // The nearest file has the last word.
    indentation(files.iter().rev().map(|(rules, below)| (rules.as_str(), below.as_str())))
}

/// Reads a file with rules, unless there is none or it is larger than `room`. Half a file could say the opposite of the whole.
fn read(path: &Path, room: u64) -> Option<String> {
    let file = open_regular(path, OpenOptions::new().read(true)).ok()?;
    let mut bytes = Vec::new();
    file.take(room + 1).read_to_end(&mut bytes).ok()?;
    // A comment in another encoding must not take the rules away.
    let rules = String::from_utf8_lossy(&bytes);
    (bytes.len() as u64 <= room).then(|| rules.trim_start_matches('\u{feff}').to_owned())
}

/// What some files with rules say together. Each comes with the path of the edited file from its folder on, with `/` on every system. The
/// later ones have the last word.
pub fn indentation<'a>(files: impl Iterator<Item = (&'a str, &'a str)>) -> Indentation {
    let mut found = HashMap::new();
    for (rules, path) in files {
        // What stands above the first section is for no file. Whether a section is for this one takes time, so only those with one of our keys
        // are asked.
        let (mut glob, mut counts) = ("", Some(false));
        for line in rules.lines().map(str::trim) {
            if let Some(header) = line.strip_prefix('[') {
                // Whatever is behind the bracket, the lines below do not belong to the section before. No file matches an empty name.
                (glob, counts) = (header.rsplit_once(']').map_or("", |(glob, _)| glob), None);
            } else if let Some((key, value)) = pair(line)
                && KEYS.contains(&key.as_str())
                && *counts.get_or_insert_with(|| matches(glob, path))
            {
                found.insert(key, value);
            }
        }
    }
    let [style, size, tab] = KEYS.map(|key| found.get(key).map(String::as_str));
    let columns = |value: Option<&str>| value?.parse().ok().filter(|columns| COLUMNS.contains(columns));
    Indentation {
        tabs: match style {
            Some("tab") => Some(true),
            Some("space") => Some(false),
            _ => None,
        },
        level: if size == Some("tab") { columns(tab).or(Some(TAB_COLUMNS)) } else { columns(size) },
        tab: columns(tab).or(columns(size)),
    }
}

/// Whether the search ends with this file. Only what stands above the first section says so.
fn is_root(rules: &str) -> bool {
    let preamble = rules.lines().map(str::trim).take_while(|line| !line.starts_with('['));
    preamble.filter_map(pair).filter(|(key, _)| key == "root").last().is_some_and(|(_, value)| value == "true")
}

/// A key and its value, in small letters. A comment behind the value is none for the specification, but it was for older readers, and
/// none of our values has one of these signs in it.
fn pair(line: &str) -> Option<(String, String)> {
    let (key, value) = line.split_once('=').filter(|_| !line.starts_with([';', '#']))?;
    let value = value.split([';', '#']).next().unwrap_or_default();
    Some((key.trim().to_lowercase(), value.trim().to_lowercase()))
}

/// Whether a section with this name is for the file with this path.
fn matches(glob: &str, path: &str) -> bool {
    // Without a slash, it is for files in all folders below.
    let glob = match glob.strip_prefix('/') {
        Some(glob) => format!("/{glob}"),
        None if glob.contains('/') => format!("/{glob}"),
        None => format!("/**/{glob}"),
    };
    let mut ranges = Vec::new();
    let Some(expression) = expression(&glob, &mut ranges) else { return false };
    let path = format!("/{path}");
    Regex::new(&expression).ok().and_then(|regex| regex.captures(&path)).is_some_and(|found| {
        // A group that took no part is in an alternative that was not chosen.
        let mut numbers =
            found.iter().skip(1).zip(&ranges).filter_map(|(number, range)| Some((number?.as_str(), range)));
        numbers.all(|(number, range)| {
            let has_zeros = number.len() > 1 && number.trim_start_matches(['+', '-']).starts_with('0');
            !has_zeros && number.parse().is_ok_and(|number| range.contains(&number))
        })
    })
}

/// Writes a glob as a regular expression. It has a group for each `{1..3}`, whose numbers go to `ranges`. `None` if it is too long.
///
/// Where the specification leaves something open, such as a bracket without its other one, this does what the tests of the EditorConfig
/// project expect.
fn expression(glob: &str, ranges: &mut Vec<RangeInclusive<i64>>) -> Option<String> {
    // Each character, and whether it has a meaning of its own. A backslash takes that from the next one.
    let mut signs = Vec::new();
    let mut characters = glob.chars();
    while let Some(character) = characters.next() {
        signs.push(if character == '\\' { (characters.next().unwrap_or('\\'), false) } else { (character, true) });
    }
    if signs.len() > LONGEST_GLOB + "/**/".len() {
        return None;
    }
    let open_braces = signs.iter().map(|sign| match sign {
        ('{', true) => 1,
        ('}', true) => -1,
        _ => 0,
    });
    let braces_match = open_braces.sum::<i32>() == 0;
    let mut expression = String::from("(?s)^");
    // For each open brace, whether it holds alternatives.
    let mut braces = Vec::new();
    let mut rest = signs.as_slice();
    while let Some((&(sign, is_special), behind)) = rest.split_first() {
        rest = behind;
        let until = |end| behind.iter().position(|one| *one == (end, true)).map(|end| &behind[..end]);
        match sign {
            _ if !is_special => expression += &regex::escape(&sign.to_string()),
            '/' if behind.starts_with(&[('*', true), ('*', true), ('/', true)]) => {
                expression += "/(?:.*/)?";
                rest = &behind[3..];
            }
            '*' if behind.first() == Some(&('*', true)) => {
                expression += ".*?";
                rest = &behind[1..];
            }
            // As few as possible, so that a number behind it is taken as a whole.
            '*' => expression += "[^/]*?",
            '?' => expression += "[^/]",
            '[' => match until(']').and_then(|inside| Some((class(inside)?, inside.len()))) {
                Some((class, length)) => {
                    expression += &class;
                    rest = &behind[length + 1..];
                }
                None => expression += r"\[",
            },
            '{' => match until('}') {
                Some(inside) if !inside.contains(&(',', true)) => {
                    if let Some(range) = range(inside) {
                        ranges.push(range);
                        expression += "([+-]?[0-9]+)";
                        rest = &behind[inside.len() + 1..];
                    } else {
                        braces.push(false);
                        expression += r"\{";
                    }
                }
                _ if braces_match => {
                    braces.push(true);
                    expression += "(?:";
                }
                _ => expression += r"\{",
            },
            ',' if braces.last() == Some(&true) => expression.push('|'),
            '}' => expression += if braces.pop() == Some(true) { ")" } else { r"\}" },
            _ => expression += &regex::escape(&sign.to_string()),
        }
    }
    Some(expression + "$")
}

/// The expression for what is between `[` and `]`. `None` if the brackets mean themselves, as they do around nothing or a slash.
fn class(inside: &[(char, bool)]) -> Option<String> {
    let (names, start) = match inside.split_first() {
        Some((('!', true), names)) => (names, "[^/"),
        _ => (inside, "["),
    };
    if names.is_empty() || names.iter().any(|(sign, _)| *sign == '/') {
        return None;
    }
    let mut class = String::from(start);
    for (index, (sign, is_special)) in names.iter().enumerate() {
        // It means all from the sign before it to the one behind it. At the end, it means itself for the `regex` crate too.
        if *sign == '-' && *is_special && index > 0 {
            class.push('-');
        } else {
            class += &regex::escape(&sign.to_string());
        }
    }
    Some(class + "]")
}

/// The numbers of `1..3`.
fn range(inside: &[(char, bool)]) -> Option<RangeInclusive<i64>> {
    let text: String = inside.iter().map(|(sign, _)| sign).collect();
    let (first, last) = text.split_once("..")?;
    Some(first.parse().ok()?..=last.parse().ok()?)
}
