//! Lets rustup decide which Rust belongs to the open folder, including overrides and pins above it.
//! A server can run Cargo in a different folder. Give it the same choice there too.

use super::{Environment, probe};
use crate::tools::find_tool;
use protocol::Failure;
use std::env;
use std::path::Path;

pub fn rust(folder: &Path, cancelled: &dyn Fn() -> bool) -> Result<Environment, Failure> {
    let mut variables = vec![("RUSTUP_AUTO_INSTALL", "0".into())];
    match find_tool("rustup", &[]) {
        Ok(command) => {
            let answer =
                probe(&command, &["show", "active-toolchain"], folder, cancelled).map_err(|failure| match failure {
                    Failure::Failed(reason) if reason.contains("is not installed") => {
                        Failure::Failed(format!("{reason}. Run `rustup toolchain install` in the project folder."))
                    }
                    other => other,
                })?;
            let name = toolchain(&answer);
            variables.push(("RUSTUP_TOOLCHAIN", name.into()));
        }
        Err(Failure::Unsupported(_)) => {
            let pin = folder
                .ancestors()
                .flat_map(|parent| ["rust-toolchain", "rust-toolchain.toml"].map(|name| parent.join(name)))
                .find(|path| path.is_file());
            let source = env::var_os("RUSTUP_TOOLCHAIN")
                .map(|_| "RUSTUP_TOOLCHAIN".into())
                .or_else(|| pin.map(|path| path.display().to_string()));
            if let Some(source) = source {
                return Err(Failure::Failed(format!(
                    "The Rust version is set by {source}. Put rustup on PATH so it can select that version."
                )));
            }
        }
        Err(other) => return Err(other),
    }
    Ok(Environment { variables, ..Environment::default() })
}

/// The active toolchain can be a path with spaces. The reason follows in parentheses.
pub fn toolchain(answer: &str) -> &str {
    answer
        .match_indices(" (")
        .find_map(|(index, _)| {
            let reason = &answer[index..];
            (reason == " (default)"
                || reason.starts_with(" (overridden by ")
                || reason.starts_with(" (directory override for "))
            .then_some(&answer[..index])
        })
        .unwrap_or(answer)
}
