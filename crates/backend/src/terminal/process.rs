//! Read a program's name and identity from the system. Neither format needs its arguments.

#[derive(Clone)]
pub struct Program {
    pub number: i32,
    pub parent: i32,
    pub start: String,
    pub zombie: bool,
    pub name: String,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "also built for fuzzing"))]
pub fn stat(line: &str) -> Option<Program> {
    // The name can itself contain spaces, parentheses and even newlines.
    let (number, rest) = line.split_once(" (")?;
    let (name, rest) = rest.rsplit_once(") ")?;
    let mut fields = rest.split_ascii_whitespace();
    let zombie = fields.next()? == "Z";
    let parent = fields.next()?.parse().ok()?;
    // The main thread can have exited while the others are still working.
    let threads = fields.nth(15)?.parse::<u32>().ok()?;
    let zombie = zombie && threads <= 1;
    let start = fields.nth(1)?.parse::<u64>().ok()?; // Field 22, in clock ticks from boot.
    Some(Program { number: number.parse().ok()?, parent, start: start.to_string(), zombie, name: name.into() })
}

#[cfg_attr(target_os = "linux", allow(dead_code, reason = "also built for fuzzing"))]
pub fn ps(line: &str) -> Option<Program> {
    let mut rest = line;
    let mut field = || {
        let (value, tail) = rest.trim_start().split_once(char::is_whitespace)?;
        rest = tail;
        Some(value)
    };
    let number = field()?.parse().ok()?;
    let parent = field()?.parse().ok()?;
    let zombie = field()?.starts_with('Z');
    // In the C locale lstart always has five words, even on the first nine days of the month.
    let start = [field()?, field()?, field()?, field()?, field()?].join(" ");
    Some(Program { number, parent, start, zombie, name: rest.trim().into() })
}
