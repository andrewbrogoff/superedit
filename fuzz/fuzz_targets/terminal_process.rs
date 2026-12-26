//! Exercise both process listings on every host, including names that contain delimiters.
#![no_main]

#[path = "../../crates/backend/src/terminal/process.rs"]
mod process;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|line: &str| {
    let _ = (process::stat(line), process::ps(line));
    let stat = format!("42 ({line}) Z 17 {} 1 0 123 456", "0 ".repeat(15));
    let program = process::stat(&stat).unwrap();
    assert_eq!((program.number, program.parent, program.zombie), (42, 17, true));
    assert_eq!(program.start, "123");
    assert_eq!(program.name, line);
    let threaded = format!("42 ({line}) Z 17 {} 2 0 123 456", "0 ".repeat(15));
    assert!(!process::stat(&threaded).unwrap().zombie);
    let ps = format!("   42  17  S+  Mon Dec  7 12:30:00 2026  {line} ");
    let program = process::ps(&ps).unwrap();
    assert_eq!(program.start, "Mon Dec 7 12:30:00 2026");
    assert_eq!(program.name, line.trim());
});
