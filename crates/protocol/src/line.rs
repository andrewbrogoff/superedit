//! Messages that are one line each, as the programs of AI agents send them.

use std::io::{self, BufRead, Read};

/// What [`read_line`] has found.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// With its end, unless the input stopped before that.
    Whole(Vec<u8>),
    /// It was passed over, and the next one can be read.
    TooLong,
}

/// Waits for the next line. Returns `None` at the end of the input. A line can have `limit` bytes together with its end, and no more than
/// that is kept in memory.
pub fn read_line(input: &mut impl BufRead, limit: usize) -> io::Result<Option<Line>> {
    let mut line = Vec::new();
    input.by_ref().take(limit as u64).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.len() == limit && !line.ends_with(b"\n") {
        input.skip_until(b'\n')?;
        return Ok(Some(Line::TooLong));
    }
    Ok(Some(Line::Whole(line)))
}
