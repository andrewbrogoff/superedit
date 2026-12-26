//! Feeds random bytes to the reader of the pipe between our two processes.
//! Every message it accepts must survive being written and read again.

#![no_main]

use libfuzzer_sys::fuzz_target;
use protocol::{ToUi, frame};

fuzz_target!(|bytes: &[u8]| {
    let mut input = bytes;
    if let Ok(name) = str::from_utf8(bytes) {
        if protocol::windows_name(name) {
            assert!(!name.contains([':', '/', '\\', '\0']));
        }
        if protocol::source_path(name.as_ref()) {
            assert!(!name.contains([':', '\0', '\\']));
            assert!(!name.split('/').any(|part| part == ".." || part.eq_ignore_ascii_case(".git")));
        }
        let root = std::path::Path::new("/project");
        let path = root.join(name);
        if let Ok(relative) = protocol::tree_path(root, &path) {
            assert_ne!(path, root);
            assert_eq!(root.join(relative), path);
            assert!(relative.components().all(|part| matches!(part, std::path::Component::Normal(_))));
        }
    }
    check(&mut input);
    // Random bytes rarely start with a correct length, so give them one to reach the message itself.
    let length = (bytes.len() as u32).to_le_bytes();
    check(&mut [&length, bytes].concat().as_slice());
});

fn check(input: &mut &[u8]) {
    while let Ok(Some(message)) = frame::read_frame::<ToUi>(input) {
        let mut pipe = Vec::new();
        frame::write_frame(&mut pipe, &message).unwrap();
        assert_eq!(frame::read_frame(&mut pipe.as_slice()).unwrap(), Some(message));
    }
}
