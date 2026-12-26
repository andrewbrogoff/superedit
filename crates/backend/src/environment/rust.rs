//! Lets rustup decide which Rust belongs to the open folder, including overrides and pins above it.
//! A server can run Cargo in a different folder. Give it the same choice there too.

use super::{Check, Environment};
use crate::tools::find_tool;
use protocol::{Failure, ToolCommand};
use std::env::consts::EXE_SUFFIX;
use std::ffi::OsString;
use std::path::Path;

pub(super) fn rust(server: &ToolCommand, check: &Check<'_>) -> Result<(Environment, Option<String>), Failure> {
    let mut environment =
        Environment { variables: vec![("RUSTUP_AUTO_INSTALL", "0".into())], ..Environment::default() };
    let server = Path::new(&server.program);
    let name = server.file_stem().and_then(|name| name.to_str());
    // With `rustup run` the user has already named the toolchain, which can differ from the project's.
    if name == Some("rustup") {
        return Ok((environment, None));
    }
    let is_proxy =
        |program: &str| name == Some("rust-analyzer") && same_file::is_same_file(program, server).unwrap_or(false);
    let (rustup, proxy) = match find_tool("rustup", &[]) {
        Ok(command) => {
            let proxy = is_proxy(&command.program);
            (command, proxy)
        }
        Err(Failure::Unsupported(_)) => {
            // Finder may give us no PATH. Use the name beside the configured server only if it is the same executable.
            let path = server.with_file_name(format!("rustup{EXE_SUFFIX}"));
            let Some(program) = path.to_str().filter(|path| is_proxy(path)) else {
                return Ok((environment, ignored_pin(check.folder)));
            };
            (ToolCommand { program: program.into(), args: Vec::new() }, true)
        }
        Err(other) => return Err(other),
    };
    let answer = check.run(&rustup, &["show", "active-toolchain"]).map_err(advice)?;
    let selected = toolchain(&answer);
    // A failed proxy launch counts as a server crash. Check first so that installing the component fixes it at once.
    if proxy && let Err(failure) = check.run(&rustup, &["which", "rust-analyzer"]) {
        return Err(if Path::new(selected).is_absolute() { failure } else { advice(failure) });
    }
    environment.variables.push(("RUSTUP_TOOLCHAIN", selected.into()));
    Ok((environment, None))
}

/// What a shell gets, so that it starts with the same Rust as the servers. If rustup is missing or cannot say, it gets nothing: the user
/// can then ask rustup there. The default is left out, or it would count more than the pin of another project that the user goes to.
pub(super) fn for_terminal(check: &Check<'_>) -> Option<OsString> {
    let answer = check.run(&find_tool("rustup", &[]).ok()?, &["show", "active-toolchain"]).ok()?;
    (!answer.ends_with(" (default)")).then(|| toolchain(&answer).into())
}

fn ignored_pin(folder: &Path) -> Option<String> {
    // Rustup prefers the old name when both files are present.
    let pin = folder.ancestors().find_map(|folder| {
        ["rust-toolchain", "rust-toolchain.toml"].map(|file| folder.join(file)).into_iter().find(|file| file.is_file())
    })?;
    Some(format!("{} is not followed because superedit could not find rustup.", pin.display()))
}

fn advice(failure: Failure) -> Failure {
    let Failure::Failed(reason) = failure else { return failure };
    let command = if reason.contains("is not installed") {
        "rustup toolchain install"
    } else if reason.contains("no active toolchain") {
        "rustup default stable"
    } else if reason.contains("'rust-analyzer'") {
        return Failure::Failed(format!(
            "{reason}\nIf rustup installed this toolchain, run `rustup component add rust-analyzer` in the project folder."
        ));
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
