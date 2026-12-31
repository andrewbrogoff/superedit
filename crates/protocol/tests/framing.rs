//! Both message formats: what is written is read back, and input that is cut off, malformed or too large gives an error.

use proptest::prelude::*;
use protocol::{
    MAX_MESSAGE_BYTES, Request, Snapshot, ToBackend, content_length, frame,
    line::{Line, read_line},
};
use std::io::{self, BufReader, BufWriter, ErrorKind, Read};

/// A message of 23 bytes, as JSON.
const CLOSE: &str = r#"{"Close":{"path":"/a"}}"#;

/// Reads messages until the input ends or breaks. Returns them, and what stopped the reading if it broke.
fn read_all(mut next: impl FnMut() -> io::Result<Option<ToBackend>>) -> (Vec<ToBackend>, Option<ErrorKind>) {
    let mut messages = Vec::new();
    loop {
        match next() {
            Ok(Some(message)) => messages.push(message),
            Ok(None) => return (messages, None),
            Err(error) => return (messages, Some(error.kind())),
        }
    }
}

fn read_frames(mut bytes: &[u8]) -> (Vec<ToBackend>, Option<ErrorKind>) {
    read_all(|| frame::read_frame(&mut bytes))
}

fn read_content_length(bytes: &[u8]) -> (Vec<ToBackend>, Option<ErrorKind>) {
    // A tiny buffer makes headers and bodies arrive in pieces, as they do on a real pipe.
    let mut input = BufReader::with_capacity(3, bytes);
    read_all(|| content_length::read_frame(&mut input))
}

fn any_message() -> impl Strategy<Value = ToBackend> {
    let path = || any::<String>();
    prop_oneof![
        (path(), any::<u64>(), any::<String>()).prop_map(|(path, version, text)| ToBackend::Sync(Snapshot {
            path,
            version,
            text
        })),
        path().prop_map(|path| ToBackend::Close { path }),
        (any::<u64>(), path()).prop_map(|(id, path)| ToBackend::Request { id, body: Request::ReadFile { path } }),
    ]
}

proptest! {
    /// Cutting the pipe at any byte gives every message sent before the cut, and an error only if the cut is inside one.
    #[test]
    fn a_pipe_cut_anywhere_gives_the_whole_messages_before_the_cut(
        messages in prop::collection::vec(any_message(), 0..5),
        cut in any::<prop::sample::Index>(),
    ) {
        type Pipe = BufWriter<Vec<u8>>;
        type Format = (fn(&mut Pipe, &ToBackend) -> io::Result<()>, fn(&[u8]) -> (Vec<ToBackend>, Option<ErrorKind>));
        let formats: [Format; 2] =
            [(frame::write_frame, read_frames), (content_length::write_frame, read_content_length)];
        for (write, read) in formats {
            // Like the standard output, this holds small messages back until they are flushed.
            let mut pipe = BufWriter::new(Vec::new());
            let mut ends = vec![0];
            for message in &messages {
                write(&mut pipe, message).unwrap();
                ends.push(pipe.get_ref().len());
            }
            let pipe = pipe.get_ref();
            prop_assert_eq!(read(pipe), (messages.clone(), None));

            let cut = cut.index(pipe.len() + 1);
            let whole = ends.iter().filter(|end| **end <= cut).count() - 1;
            let error = (!ends.contains(&cut)).then_some(ErrorKind::UnexpectedEof);
            prop_assert_eq!(read(&pipe[..cut]), (messages[..whole].to_vec(), error));
        }
    }
}

/// Counts how much is taken from an endless input, to show that a refused message is not read.
struct Endless {
    taken: usize,
}

impl Read for Endless {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        buffer.fill(b' ');
        self.taken += buffer.len();
        Ok(buffer.len())
    }
}

#[test]
fn a_message_over_the_limit_is_refused_before_its_body_is_read() {
    let too_long = MAX_MESSAGE_BYTES + 1;

    let mut body = Endless { taken: 0 };
    let header = u32::try_from(too_long).unwrap().to_le_bytes();
    let error = frame::read_frame::<ToBackend>(&mut header.chain(&mut body)).unwrap_err();
    assert_eq!((error.kind(), body.taken), (ErrorKind::InvalidData, 0));

    let header = format!("Content-Length: {too_long}\r\n\r\n");
    let mut input = BufReader::with_capacity(header.len(), header.as_bytes().chain(Endless { taken: 0 }));
    let error = content_length::read_frame::<ToBackend>(&mut input).unwrap_err();
    assert_eq!((error.kind(), input.into_inner().into_inner().1.taken), (ErrorKind::InvalidData, 0));
}

#[test]
fn the_limit_is_the_same_for_writing_and_reading() {
    // In JSON a string of n letters takes n + 2 bytes.
    let largest = "x".repeat(MAX_MESSAGE_BYTES - 2);
    let too_large = "x".repeat(MAX_MESSAGE_BYTES - 1);

    let mut pipe = Vec::new();
    frame::write_frame(&mut pipe, &largest).unwrap();
    assert!(frame::read_frame::<String>(&mut pipe.as_slice()).unwrap().unwrap() == largest);

    let mut pipe = Vec::new();
    content_length::write_frame(&mut pipe, &largest).unwrap();
    assert!(content_length::read_frame::<String>(&mut pipe.as_slice()).unwrap().unwrap() == largest);

    // Nothing reaches the pipe, so the messages after a refused one can still be read.
    let mut pipe = Vec::new();
    assert_eq!(frame::write_frame(&mut pipe, &too_large).unwrap_err().kind(), ErrorKind::InvalidData);
    assert_eq!(content_length::write_frame(&mut pipe, &too_large).unwrap_err().kind(), ErrorKind::InvalidData);
    assert!(pipe.is_empty());
}

#[test]
fn search_results_stop_at_ten_thousand_lines_or_four_mib() {
    assert_eq!((protocol::MOST_FOUND_LINES, protocol::MOST_FOUND_BYTES), (10_000, 4 * 1024 * 1024));
}

#[test]
fn a_document_of_the_largest_size_fits_even_when_every_character_is_escaped() {
    let text = "\u{1}".repeat(text::MAX_BYTES);
    let message = ToBackend::Sync(Snapshot { path: "/a".into(), version: 1, text });
    let mut pipe = Vec::new();
    frame::write_frame(&mut pipe, &message).unwrap();
    assert!(pipe.len() > 48 << 20, "each of the 8 MiB characters should take six bytes");
    assert!(frame::read_frame(&mut pipe.as_slice()).unwrap() == Some(message));
}

#[test]
fn damaged_messages_are_errors() {
    assert_eq!(read_frames(b"\x02\0\0\0{]"), (vec![], Some(ErrorKind::InvalidData)));
    assert_eq!(read_content_length(b"Content-Length: 2\r\n\r\n{]"), (vec![], Some(ErrorKind::InvalidData)));

    // The message itself is fine, so only the headers can be the reason for the error.
    let long_header = format!("X: {}\r\nContent-Length: 23\r\n\r\n", "x".repeat(10_000));
    for headers in [
        "Content-Length: two\r\n\r\n",
        "Content-Length: -2\r\n\r\n",
        "Content-Type: json\r\n\r\n",
        "\r\n",
        &long_header,
    ] {
        let message = format!("{headers}{CLOSE}");
        assert_eq!(read_content_length(message.as_bytes()), (vec![], Some(ErrorKind::InvalidData)), "{headers:.40}");
    }
}

#[test]
fn headers_are_read_as_loosely_as_real_tools_write_them() {
    let expected = ToBackend::Close { path: "/a".into() };
    for headers in [
        "content-length:23\r\n\r\n",
        "Content-Length:  23  \r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n",
        "Content-Length: 23\n\n",
    ] {
        let message = format!("{headers}{CLOSE}");
        assert_eq!(read_content_length(message.as_bytes()), (vec![expected.clone()], None), "{headers:?}");
    }
}

/// The fuzz target `line` checks the same with random input.
#[test]
fn a_line_that_is_too_long_is_passed_over() {
    let whole = |line: &str| Some(Line::Whole(line.into()));
    let mut input = BufReader::with_capacity(2, "abc\nabcd\n\nabcdefghijk\nabc".as_bytes());
    let mut next = || read_line(&mut input, 4).unwrap();
    assert_eq!((next(), next(), next()), (whole("abc\n"), Some(Line::TooLong), whole("\n")));
    assert_eq!((next(), next(), next()), (Some(Line::TooLong), whole("abc"), None));
    assert_eq!(read_line(&mut "abcd".as_bytes(), 4).unwrap(), Some(Line::TooLong));
}
