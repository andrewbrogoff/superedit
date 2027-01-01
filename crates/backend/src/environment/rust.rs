//! Lets rustup decide which Rust belongs to the open folder, including overrides and pins above it.
//! A server can run Cargo in a different folder. Give it the same choice there too.

use super::{Check, Environment, WAY_OUT, with_way_out};
use crate::tools::find_tool;
use protocol::{Failure, Offer, ToolCommand};
use std::env::consts::EXE_SUFFIX;
use std::path::Path;

pub(super) fn rust(server: &ToolCommand, check: &Check<'_>) -> Result<(Environment, Option<String>), Failure> {
    let mut environment =
        Environment { variables: vec![("RUSTUP_AUTO_INSTALL", "0".into())], ..Environment::default() };
    let server = Path::new(&server.program);
    let name = server.file_stem().and_then(|name| name.to_str());
    // With `rustup run` the user has already named the toolchain, which can differ from the project's.
    if name == Some("rustup") {
        let ignored = check.toolchain.map(|chosen| {
            format!("tools.json starts rust-analyzer with `rustup run`, so {chosen}, which you chose for this folder, is not used.")
        });
        return Ok((environment, ignored));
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
                return match check.toolchain {
                    Some(chosen) => Err(needs_rustup(chosen)),
                    None => Ok((environment, ignored_pin(check.folder))),
                };
            };
            (ToolCommand { program: program.into(), args: Vec::new() }, true)
        }
        Err(other) => return Err(other),
    };
    let selected = &active(&rustup, check)?;
    // A failed proxy launch counts as a server crash. Check first so that installing the component fixes it at once.
    if proxy && let Err(failure) = check.run(&rustup, &["which", "rust-analyzer"]) {
        return Err(if Path::new(selected).is_absolute() { failure } else { advice(failure, check) });
    }
    environment.variables.push(("RUSTUP_TOOLCHAIN", selected.into()));
    Ok((environment, None))
}

/// Asks rustup which toolchain counts: the one that the user chose, or else the one of the open folder.
fn active(rustup: &ToolCommand, check: &Check<'_>) -> Result<String, Failure> {
    let answer = check.run(rustup, &["show", "active-toolchain"]).map_err(|failure| advice(failure, check))?;
    Ok(toolchain(&answer).into())
}

fn needs_rustup(chosen: &str) -> Failure {
    with_way_out(Failure::Failed(format!("rustup was not found, and only rustup can start the toolchain {chosen}.")))
}

/// The toolchains that rustup has, each with the version of its compiler.
pub(super) fn offers(check: &Check<'_>) -> (&'static str, Result<String, Failure>, Vec<Offer>) {
    let rule = "What rustup uses in the open folder: an override, a rust-toolchain file or its default. \
                Without rustup, the rustc on PATH.";
    let version = |rustc: ToolCommand| {
        let answer = check.run(&rustc, &["--version"])?;
        // `rustc 1.95.0 (59807616e 2026-04-14)`
        Ok(answer.split(' ').nth(1).unwrap_or(&answer).to_owned())
    };
    let rustup = match find_tool("rustup", &[]) {
        Ok(rustup) => rustup,
        Err(Failure::Unsupported(_)) => {
            let used = match check.toolchain {
                Some(chosen) => Err(needs_rustup(chosen)),
                None => find_tool("rustc", &[]).and_then(version),
            };
            return (rule, used, Vec::new());
        }
        Err(other) => return (rule, Err(other), Vec::new()),
    };
    let offer = |(name, notes, folder): (&str, &str, &str)| {
        let rustc = Path::new(folder).join("bin").join(format!("rustc{EXE_SUFFIX}"));
        let rustc = ToolCommand { program: rustc.to_string_lossy().into(), args: Vec::new() };
        let about = if notes.is_empty() { folder.into() } else { format!("{folder} · {notes}") };
        Offer { choice: Some(name.into()), name: name.into(), detail: version(rustc).unwrap_or_default(), about }
    };
    let listed = check.run(&rustup, &["toolchain", "list", "-v"]).unwrap_or_default();
    let found: Vec<_> = listed.lines().filter_map(listed_toolchain).map(offer).collect();
    let used = active(&rustup, check).map(|name| {
        let version = found.iter().find(|offer| offer.name == name).map(|offer| offer.detail.clone());
        version.filter(|version| !version.is_empty()).unwrap_or(name)
    });
    (rule, used, found)
}

/// Reads a line of `rustup toolchain list -v`: the name, what rustup notes about it, and its folder, which can have spaces. Such as
/// `stable-x86_64-unknown-linux-gnu (active, default) /home/ann/.rustup/toolchains/stable-x86_64-unknown-linux-gnu`.
pub fn listed_toolchain(line: &str) -> Option<(&str, &str, &str)> {
    let (name, rest) = line.split_once(' ')?;
    let noted = rest.strip_prefix('(').and_then(|rest| rest.split_once(") "));
    let (notes, folder) = noted.unwrap_or(("", rest));
    // Without toolchains, rustup prints a sentence.
    Path::new(folder).is_absolute().then_some((name, notes, folder))
}

fn ignored_pin(folder: &Path) -> Option<String> {
    // Rustup prefers the old name when both files are present.
    let pin = folder.ancestors().find_map(|folder| {
        ["rust-toolchain", "rust-toolchain.toml"].map(|file| folder.join(file)).into_iter().find(|file| file.is_file())
    })?;
    Some(format!("{} is not followed because superedit could not find rustup.", pin.display()))
}

/// What rustup said, with what to do about it: in the project folder, or for the toolchain that the user chose.
fn advice(failure: Failure, check: &Check<'_>) -> Failure {
    let Failure::Failed(reason) = failure else { return failure };
    let add = "If rustup installed this toolchain, run `rustup component add rust-analyzer";
    let lacks_server = reason.contains("'rust-analyzer'");
    Failure::Failed(match check.toolchain {
        Some(chosen) if lacks_server => format!("{reason}\n{add} --toolchain {chosen}`.{WAY_OUT}"),
        Some(_) => reason + WAY_OUT,
        None if lacks_server => format!("{reason}\n{add}` in the project folder."),
        None if reason.contains("is not installed") => {
            format!("{reason}\nRun `rustup toolchain install` in the project folder.")
        }
        None if reason.contains("no active toolchain") => {
            format!("{reason}\nRun `rustup default stable` in the project folder.")
        }
        None => reason,
    })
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
