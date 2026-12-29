//! Read arbitrary mountinfo records, then check a mount under a second name for the same directory.
#![no_main]

#[path = "../../crates/backend/src/trash/mounts.rs"]
mod mounts;

use libfuzzer_sys::fuzz_target;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

fuzz_target!(|input: &[u8]| {
    let _ = mounts::has_mount(Path::new("/disk/project"), 7, input);

    // A single component, even when the input is empty, "." or "..".
    let mut name = vec![b'x'];
    name.extend(input.iter().copied().filter(|byte| !matches!(byte, 0 | b'/')));
    let path = Path::new("/disk/project").join(OsStr::from_bytes(&name));
    let mut list = b"7 1 8:1 / /disk rw - ext4 disk rw\n\
                     8 1 8:1 /project /alias rw - ext4 disk rw\n\
                     9 8 0:2 / /alias/"
        .to_vec();
    for byte in name {
        match byte {
            b' ' => list.extend_from_slice(br"\040"),
            b'\t' => list.extend_from_slice(br"\011"),
            b'\n' => list.extend_from_slice(br"\012"),
            b'\\' => list.extend_from_slice(br"\134"),
            _ => list.push(byte),
        }
    }
    list.extend_from_slice(b"/nested rw - tmpfs none rw\n");
    assert!(mounts::has_mount(&path, 7, &list).unwrap());
    assert!(mounts::has_mount(&path.join("nested"), 7, &list).unwrap());
    assert!(!mounts::has_mount(&path.join("nest"), 7, &list).unwrap());
});
