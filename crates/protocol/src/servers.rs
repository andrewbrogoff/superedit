//! Which language servers look at which files.
//!
//! The backend starts them, and the window says which of them have reported on a text. Both must mean the same ones, so the list is here.

use std::path::Path;

/// The endings of the names of files, and the servers for them.
const SERVERS: [(&[&str], &[&str]); 5] = [
    (&["py", "pyi"], &["ty", "ruff"]),
    (&["js", "mjs", "cjs", "jsx"], &["tsc"]),
    (&["rs"], &["rust-analyzer"]),
    (&["c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx"], &["clangd"]),
    (&["zig"], &["zls"]),
];

/// Returns the names of the language servers that look for problems in this file. Only the first one is asked questions about the code.
pub fn language_servers(path: &str) -> &'static [&'static str] {
    let ending = Path::new(path).extension().and_then(|ending| ending.to_str()).unwrap_or_default();
    SERVERS.iter().find(|(endings, _)| endings.contains(&ending)).map_or(&[], |(_, servers)| servers)
}
