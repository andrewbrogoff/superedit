//! Reads random text as "Only in", over a folder whose names look like patterns themselves.
//! A folder that holds a searched file must count as searched, and a path that is there must be meant letter for letter.
#![no_main]

use backend::{Only, only_in};
use libfuzzer_sys::fuzz_target;
use std::path::Path;
use std::sync::LazyLock;

const FILES: [&str; 6] = ["src/main.rs", "src/a/b.ts", "[id]/{x}", "!top/*", "a, b/c", "s"];

static FOLDER: LazyLock<String> = LazyLock::new(|| {
    let folder = std::env::temp_dir().join("superedit-fuzz-only-in");
    for file in FILES.map(|file| folder.join(file)) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "").unwrap();
    }
    folder.into_os_string().into_string().unwrap()
});

fuzz_target!(|input: (u8, &str)| {
    let (index, text) = input;
    if let Ok(only) = only_in(&FOLDER, text) {
        check(&only);
    }
    let file = FILES[usize::from(index) % FILES.len()];
    if let Ok(only) = only_in(&FOLDER, &format!("/{file}, !{}", text.replace(',', ""))) {
        check(&only);
        assert!(FILES.into_iter().all(|other| other == file || !only.takes(other)), "only {file} was named");
    }
});

fn check(only: &Only) {
    for file in FILES.into_iter().filter(|file| only.takes(file)) {
        for folder in Path::new(file).ancestors().skip(1) {
            assert!(only.may_take_below(folder), "{file} is searched, and {folder:?} is not");
        }
    }
}
