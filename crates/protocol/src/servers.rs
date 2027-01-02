//! Which language servers look at which files, what each is asked, and which files are JavaScript or TypeScript.
//!
//! The backend starts them, and the window says which of them have reported on a text. Both must mean the same ones, so the list is here.

use crate::LanguageAsk;
use std::path::Path;

/// The forms of JavaScript. TypeScript's server reads all of them, and they can import each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    /// Also with tags, because nobody is forced to call such a file `.jsx`.
    JavaScript,
    /// JavaScript that says in its name that it has tags, such as `<p>`.
    Jsx,
    /// JavaScript with types.
    TypeScript,
    /// JavaScript with both. What `<a>b` means differs from TypeScript without tags.
    Tsx,
}

impl Dialect {
    /// Tells it by the ending of a file's name. Nothing else in superedit lists these endings.
    pub fn of(path: &str) -> Option<Self> {
        Some(match Path::new(path).extension()?.to_str()? {
            "js" | "mjs" | "cjs" => Self::JavaScript,
            "jsx" => Self::Jsx,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" => Self::Tsx,
            _ => return None,
        })
    }

    /// Whether it has types.
    pub fn is_typed(self) -> bool {
        matches!(self, Self::TypeScript | Self::Tsx)
    }

    /// Whether Node runs such files. It leaves out types, but it knows no tags.
    pub fn runs_in_node(self) -> bool {
        matches!(self, Self::JavaScript | Self::TypeScript)
    }
}

/// Whether Node's own test runner looks for tests in a file with this path in the open folder. Only newer ones look in TypeScript.
pub fn is_node_test(path: &str) -> bool {
    let file = Path::new(path);
    let stem = file.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
    let is_test = stem == "test"
        || stem.starts_with("test-")
        || [".test", "-test", "_test"].iter().any(|end| stem.ends_with(end))
        || file.parent().is_some_and(|folders| folders.iter().any(|folder| folder == "test"));
    is_test && Dialect::of(path).is_some_and(Dialect::runs_in_node)
}

/// The endings of the names of other files, and the servers for them. The order counts, see below.
const SERVERS: [(&[&str], &[&str]); 4] = [
    (&["py", "pyi"], &["ty", "ruff"]),
    (&["rs"], &["rust-analyzer"]),
    (&["c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx"], &["clangd"]),
    (&["zig"], &["zls"]),
];

/// Returns the names of the language servers that look for problems in this file.
pub fn language_servers(path: &str) -> &'static [&'static str] {
    if Dialect::of(path).is_some() {
        return &["tsc"];
    }
    let ending = Path::new(path).extension().and_then(|ending| ending.to_str()).unwrap_or_default();
    SERVERS.iter().find(|(endings, _)| endings.contains(&ending)).map_or(&[], |(_, servers)| servers)
}

/// Returns the name of the language server that reformats this file: the last of them, because ty cannot do it and Ruff can.
pub fn formatter(path: &str) -> Option<&'static str> {
    language_servers(path).last().copied()
}

/// Returns the name of the language server that answers this question about a file: the first of them, except for reformatting and for fixes.
pub fn asked_server(path: &str, ask: &LanguageAsk) -> Option<&'static str> {
    match ask {
        LanguageAsk::Format { .. } => formatter(path),
        LanguageAsk::Fixes { server } => language_servers(path).iter().find(|name| *name == server).copied(),
        _ => language_servers(path).first().copied(),
    }
}
