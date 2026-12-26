//! Lets rustup decide which Rust belongs to the open folder, including overrides and pins above it.
//! A server can run Cargo in a different folder. Give it the same choice there too.

use super::{Check, Environment};
use crate::tools::find_tool;
use protocol::{Failure, ToolCommand};
use std::env::consts::EXE_SUFFIX;
use std::path::Path;

pub(super) fn rust(server: &ToolCommand, check: &Check<'_>) -> Result<Environment, Failure> {
    let mut environment =
        Environment { variables: vec![("RUSTUP_AUTO_INSTALL", "0".into())], ..Environment::default() };
    let is_proxy = |program: &str| same_file::is_same_file(program, &server.program).unwrap_or(false);
    let (rustup, proxy) = match find_tool("rustup", &[]) {
        Ok(command) => {
            let proxy = is_proxy(&command.program);
            (command, proxy)
        }
        Err(Failure::Unsupported(_)) => {
            // Finder may give us no PATH. Use the name beside the configured server only if it is the same executable.
            let path = Path::new(&server.program).with_file_name(format!("rustup{EXE_SUFFIX}"));
            let Some(program) = path.to_str().filter(|path| is_proxy(path)) else { return Ok(environment) };
            (ToolCommand { program: program.into(), args: Vec::new() }, true)
        }
        Err(other) => return Err(other),
    };
    let answer = check.run(&rustup, &["show", "active-toolchain"]).map_err(advice)?;
    // A failed proxy launch counts as a server crash. Check first so that installing the component fixes it at once.
    if proxy {
        check.run(&rustup, &["which", "rust-analyzer"]).map_err(advice)?;
    }
    environment.variables.push(("RUSTUP_TOOLCHAIN", toolchain(&answer).into()));
    Ok(environment)
}

fn advice(failure: Failure) -> Failure {
    let Failure::Failed(reason) = failure else { return failure };
    let command = if reason.contains("is not installed") {
        "rustup toolchain install"
    } else if reason.contains("no active toolchain") {
        "rustup default stable"
    } else if reason.contains("'rust-analyzer'") {
        "rustup component add rust-analyzer"
    } else {
        return Failure::Failed(reason);
    };
    Failure::Failed(format!("{reason}\nRun `{command}` in the project folder."))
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
