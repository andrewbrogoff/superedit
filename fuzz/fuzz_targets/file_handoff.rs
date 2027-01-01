//! Check file-handoff path classification using varied spellings of a disposable project tree.
#![no_main]

#[path = "../../crates/ui/src/running/check.rs"]
mod receiver;

use libfuzzer_sys::fuzz_target;
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fuzz_target!(|bytes: &[u8]| {
    let base = std::env::temp_dir().join(format!(
        "superedit-fuzz-handoff-{}-{:016x}",
        std::process::id(),
        RandomState::new().hash_one(())
    ));
    fs::create_dir(&base).unwrap();
    // Links need absolute targets. A canonical Windows path would let join strip the endings we test.
    let fixture = Fixture(std::path::absolute(base).unwrap());
    let project = fixture.0.join("project");
    let source = project.join("src");
    let deep = source.join("deep");
    let outside = fixture.0.join("outside");
    fs::create_dir_all(&deep).unwrap();
    fs::create_dir(&outside).unwrap();
    for directory in [&source, &deep, &outside] {
        fs::write(directory.join("item"), "").unwrap();
        fs::create_dir(directory.join("folder")).unwrap();
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(deep.join("item"), project.join("local-link")).unwrap();
        symlink(&deep, project.join("local-dir")).unwrap();
        symlink(outside.join("item"), project.join("outside-link")).unwrap();
        symlink(&outside, project.join("outside-dir")).unwrap();
        symlink(project.join("absent"), project.join("broken-link")).unwrap();
    }

    let choice = |index| bytes.get(index).copied().unwrap_or(0);
    let (leaf, ordinary) = match choice(1) % 3 {
        0 => ("item", Some(false)),
        1 => ("new", Some(true)),
        _ => ("folder", None),
    };
    let (parts, expected): (&[&str], _) = match choice(0) % if cfg!(unix) { 11 } else { 6 } {
        0 => (&["src", leaf], ordinary),
        1 => (&["src", "deep", leaf], ordinary),
        2 => (&["absent", leaf], None),
        3 => (&["src", "..", "src", leaf], None),
        4 => (&["..", "outside", leaf], None),
        5 => (&["src", "item", leaf], None),
        6 => (&["local-dir", leaf], ordinary),
        7 => (&["outside-dir", leaf], None),
        8 => (&["local-link"], Some(false)),
        9 => (&["outside-link"], None),
        _ => (&["broken-link"], None),
    };
    let mut spelling = String::new();
    for (index, part) in parts.iter().enumerate() {
        let byte = choice(index + 2);
        if index > 0 {
            spelling.push_str(&"/".repeat(1 + usize::from(byte & 3)));
        }
        for _ in 0..((byte >> 2) & 3) {
            spelling.push_str("./");
        }
        spelling.push_str(part);
    }
    let (ending, expected) = match choice(2 + parts.len()) % 3 {
        0 => ("", expected),
        1 => ("/", None),
        _ => ("/.", None),
    };
    spelling.push_str(ending);
    assert_eq!(receiver::check(&project, &project.join(&spelling)).ok(), expected, "{spelling}");
});
