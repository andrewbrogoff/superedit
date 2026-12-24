//! One message to or from a language server or debug adapter.
//!
//! Both kinds of tool use the same format: text headers, an empty line, then the message as JSON.
//!
//! ```text
//! Content-Length: 17\r\n
//! \r\n
//! {"jsonrpc":"2.0"}
//! ```
//!
//! These tools are other people's programs, so nothing they send is trusted: every size has a limit.

use crate::{MAX_MESSAGE_BYTES, frame::read_body, invalid};
use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, BufRead, Read, Write};

/// The most header text accepted before one message. Real tools send less than a hundred bytes.
const MAX_HEADER_BYTES: u64 = 8 << 10;

/// Sends one message and flushes, so the tool sees it at once.
///
/// A message that is too large is refused before anything is sent, so the pipe stays usable.
pub fn write_frame(out: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    if body.len() > MAX_MESSAGE_BYTES {
        return Err(invalid(format!("a message of {} bytes is too large to send", body.len())));
    }
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(&body)?;
    out.flush()
}

/// Waits for the next message. Returns `None` if the tool closed its output between two messages.
///
/// Output that ends inside a message is an error, and so is a message that is damaged or too large.
/// Nothing after such an error can be read reliably, so the caller should give up on the tool.
pub fn read_frame<T: DeserializeOwned>(input: &mut impl BufRead) -> io::Result<Option<T>> {
    match read_headers(input)? {
        Some(length) => read_body(input, length).map(Some),
        None => Ok(None),
    }
}

/// Reads up to and including the empty line, and returns the length the headers gave.
fn read_headers(input: &mut impl BufRead) -> io::Result<Option<usize>> {
    let mut input = input.by_ref().take(MAX_HEADER_BYTES);
    let mut length = None;
    let mut line = Vec::new();
    let mut at_start = true;
    loop {
        line.clear();
        input.read_until(b'\n', &mut line)?;
        if line.is_empty() && at_start {
            return Ok(None);
        }
        at_start = false;
        // A line without an end was cut off, either by our own limit or because the tool stopped.
        if !line.ends_with(b"\n") {
            return Err(match input.limit() {
                0 => invalid("the message headers are too long"),
                _ => io::ErrorKind::UnexpectedEof.into(),
            });
        }
        let header = str::from_utf8(&line).map_err(invalid)?.trim_end();
        if header.is_empty() {
            return length.map(Some).ok_or_else(|| invalid("a message has no Content-Length"));
        }
        // Tools may send other headers, such as Content-Type. They do not change how we read the message.
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            length = Some(value.trim().parse().map_err(invalid)?);
        }
    }
}
