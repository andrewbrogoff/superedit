//! A place in a file, as people and compilers write it: `src/main.rs:12:5`.

/// Splits text into what stands before a place, and the line and column of that place, counted from one: `main.rs:12:5` gives `main.rs`,
/// 12 and 5. Without a column it is 1. Some compilers write more right behind that, such as `12:5 - error`.
pub fn split_place(text: &str) -> (&str, Option<(usize, usize)>) {
    let colon = text.match_indices(':').find_map(|(colon, _)| Some((colon, place(&text[colon + 1..])?)));
    colon.map_or((text, None), |(colon, place)| (&text[..colon], Some(place)))
}

/// Reads a line, or a line and a column, such as `12:5`.
pub fn place(text: &str) -> Option<(usize, usize)> {
    let number = |part: &str| {
        let digits = part.trim();
        let is_number = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
        is_number.then(|| digits.parse().unwrap_or(usize::MAX)) // Any number that large is behind the end.
    };
    let (line, rest) = text.split_once(':').unwrap_or((text, ""));
    let column = rest.split(|letter: char| !letter.is_ascii_digit()).next().and_then(number);
    Some((number(line)?, column.unwrap_or(1)))
}
