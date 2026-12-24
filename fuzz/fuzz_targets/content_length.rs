//! Feeds random bytes to the reader of language server and debugger messages.
//! Every message it accepts must survive being written and read again.

#![no_main]

use libfuzzer_sys::fuzz_target;
use protocol::{ToUi, content_length};

fuzz_target!(|bytes: &[u8]| {
    let mut input = bytes;
    check(&mut input);
    // Random bytes rarely contain a correct header, so give them one to reach the message itself.
    let header = format!("Content-Length: {}\r\n\r\n", bytes.len());
    check(&mut [header.as_bytes(), bytes].concat().as_slice());
});

fn check(input: &mut &[u8]) {
    while let Ok(Some(message)) = content_length::read_frame::<ToUi>(input) {
        let mut pipe = Vec::new();
        content_length::write_frame(&mut pipe, &message).unwrap();
        assert_eq!(content_length::read_frame(&mut pipe.as_slice()).unwrap(), Some(message));
    }
}
