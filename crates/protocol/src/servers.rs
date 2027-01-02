//! Which language servers look at which files, and what each is asked.
//!
//! The backend starts them, and the window says which of them have reported on a text. Both must mean the same ones, so the list is here.

use crate::LanguageAsk;
use std::path::Path;

/// The endings of the names of files, and the servers for them. The order counts, see below.
const SERVERS: [(&[&str], &[&str]); 5] = [
    (&["py", "pyi"], &["ty", "ruff"]),
    (&["js", "mjs", "cjs", "jsx"], &["tsc"]),
    (&["rs"], &["rust-analyzer"]),
    (&["c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx"], &["clangd"]),
    (&["zig"], &["zls"]),
];

/// Returns the names of the language servers that look for problems in this file.
pub fn language_servers(path: &str) -> &'static [&'static str] {
    let ending = Path::new(path).extension().and_then(|ending| ending.to_str()).unwrap_or_default();
    SERVERS.iter().find(|(endings, _)| endings.contains(&ending)).map_or(&[], |(_, servers)| servers)
}

/// Returns the name of the language server that reformats this file: the last of them, because ty cannot do it and Ruff can.
pub fn formatter(path: &str) -> Option<&'static str> {
    language_servers(path).last().copied()
}

/// Returns the name of the language server that answers this question about a file: the first of them, except for reformatting.
pub fn asked_server(path: &str, ask: &LanguageAsk) -> Option<&'static str> {
    match ask {
        LanguageAsk::Format { .. } => formatter(path),
        _ => language_servers(path).first().copied(),
    }
}
