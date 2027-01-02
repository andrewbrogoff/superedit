//! Any name that is taken for a new project names something directly in the chosen folder, and gives a name that Cargo takes.

#![no_main]

use libfuzzer_sys::fuzz_target;
use std::path::Path;

fuzz_target!(|name: &str| {
    if protocol::project_name(name).is_err() {
        return;
    }
    let around = Path::new("/around");
    let folder = around.join(name);
    assert_eq!(folder.parent(), Some(around));
    assert_eq!(folder.file_name(), Some(name.as_ref()));
    assert!(!name.contains(['/', '\0']) && !matches!(name, "" | "." | ".."));
    let package = backend::package_name(name);
    assert!(package.starts_with(|first: char| first.is_ascii_alphabetic()) && package.len() <= 72);
    assert!(package.chars().all(|letter| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_')));
});
