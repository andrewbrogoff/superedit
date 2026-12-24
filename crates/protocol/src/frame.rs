//! One message on the pipe between the interface and the backend.
//!
//! A frame is the message's length as a four-byte little-endian number, then the message as JSON.

use crate::{MAX_MESSAGE_BYTES, invalid};
use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};

/// The size of the length that starts each frame.
const HEADER_BYTES: usize = 4;

/// Sends one message and flushes, so the other side sees it at once.
///
/// A message that is too large is refused before anything is sent, so the pipe stays usable.
pub fn write_frame(out: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    // Leave room for the length, which is only known once the JSON is written.
    let mut frame = vec![0; HEADER_BYTES];
    serde_json::to_writer(&mut frame, message)?;
    let length = frame.len() - HEADER_BYTES;
    if length > MAX_MESSAGE_BYTES {
        return Err(invalid(format!("a message of {length} bytes is too large to send")));
    }
    frame[..HEADER_BYTES].copy_from_slice(&(length as u32).to_le_bytes());
    out.write_all(&frame)?;
    out.flush()
}

/// Waits for the next message. Returns `None` if the other side closed the pipe between two messages.
///
/// A pipe that closes inside a message is an error, and so is a message that is damaged or too large.
/// Nothing after such an error can be read reliably, so the caller should give up on the pipe.
pub fn read_frame<T: DeserializeOwned>(input: &mut impl Read) -> io::Result<Option<T>> {
    let mut header = Vec::with_capacity(HEADER_BYTES);
    input.by_ref().take(HEADER_BYTES as u64).read_to_end(&mut header)?;
    if header.is_empty() {
        return Ok(None);
    }
    let header: [u8; HEADER_BYTES] = header.try_into().map_err(|_| io::ErrorKind::UnexpectedEof)?;
    read_body(input, u32::from_le_bytes(header) as usize).map(Some)
}

/// Reads `length` bytes of JSON. Shared by both message formats.
pub(crate) fn read_body<T: DeserializeOwned>(input: &mut impl Read, length: usize) -> io::Result<T> {
    if length > MAX_MESSAGE_BYTES {
        return Err(invalid(format!("a message of {length} bytes is too large to read")));
    }
    // The buffer grows as bytes arrive, so a damaged length cannot make us reserve memory for nothing.
    let mut body = Vec::new();
    input.by_ref().take(length as u64).read_to_end(&mut body)?;
    if body.len() < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_slice(&body).map_err(invalid)
}
