//! The names and version numbers in rustup's output and Zig manifests can be surrounded by arbitrary text.
#![no_main]

use backend::{minimum_zig_version, toolchain};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    let _ = minimum_zig_version(text);
    assert!(text.starts_with(toolchain(text)));
    let manifest = format!(".{{ .minimum_zig_version = \"0.17.1\", {text}");
    assert_eq!(minimum_zig_version(&manifest).unwrap().to_string(), "0.17.1");
});
