//! Feeds random bytes to the pipe reader and checks the file names shared by the two processes.
//! Every message it accepts must survive being written and read again.

#![no_main]

use libfuzzer_sys::fuzz_target;
use protocol::{ToUi, frame};

#[path = "../../crates/ui/src/test_run/html_report.rs"]
mod html_report;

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
        check_save_name(name);
        check_report_name(name);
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

fn check_report_name(name: &str) {
    use std::path::Path;
    let report = Path::new("src/htmlcov");
    let part = name.replace(['/', '\\', '_'], "!");
    let hex = part.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f' | 'A'..='F'));
    assert_eq!(html_report::contains(&report.join(format!("style_cb_{part}.css"))), hex && part.len() == 8);
    assert_eq!(html_report::contains(&report.join(format!("z_{part}_module_pyx.html"))), hex && part.len() == 16);
    assert!(!html_report::contains(&report.join(format!("{part}.rs"))));
}

fn check_save_name(name: &str) {
    use std::path::Path;
    let part = name.replace(['/', '\\'], "_");
    // A second marker would make the first one part of the target name.
    if !part.contains(".superedit-") {
        let candidate = format!(".file.superedit-{part}");
        assert_eq!(
            protocol::is_temporary_save(Path::new(&candidate)),
            part.parse::<u32>().is_ok_and(|number| number.to_string() == part)
        );
    }
    let temporary = protocol::temporary_save_name(&format!("a{part}"), name.len() as u32);
    let temporary = Path::new(&temporary);
    assert!(protocol::is_temporary_save(temporary));
    assert!(!protocol::is_temporary_save(&temporary.join("test.py")));
}
