//! Checks Zig before starting ZLS. A different release can give wrong answers, but the server can still be useful.

use super::{Check, Environment, chosen_path, name_of, path_with, with_way_out};
use crate::files::read_start;
use crate::tools::{configured_tool, find_tool};
use protocol::{Failure, Offer, ToolCommand};
use semver::Version;
use std::env::consts::EXE_SUFFIX;
use std::path::{Path, PathBuf};

pub(super) fn zig(
    server: &ToolCommand,
    choice: Option<&str>,
    check: &Check<'_>,
) -> Result<(Environment, Option<String>), Failure> {
    let mut environment = Environment::default();
    let compiler = match choice.map_or_else(|| find_tool("zig", &[]), |choice| chosen(choice, check.folder)) {
        Ok(compiler) => compiler,
        Err(Failure::Unsupported(_)) => return Ok((environment, None)),
        Err(error) => return Err(error),
    };
    if !compiler.args.is_empty() {
        return Err(Failure::Failed(
            "ZLS needs the path to Zig alone. Remove the arguments for zig in tools.json.".into(),
        ));
    }
    let program = Path::new(&compiler.program);
    let path = program.parent().and_then(|directory| path_with(vec![directory.to_owned()]));
    let is_on_path =
        path.is_some() && program.file_name().is_some_and(|name| name == format!("zig{EXE_SUFFIX}").as_str());
    environment.variables.extend(path.map(|path| ("PATH", path)));
    // A name such as zig-0.16 or zig.sh would never be found by searching PATH for zig, and a folder with a `:` cannot be on it. ZLS
    // can also have a setting of its own, and what the user chose here comes before that.
    if choice.is_some() || !is_on_path {
        environment.options = Some(serde_json::json!({ "zig_exe_path": compiler.program }));
    }
    let warning = match versions(&compiler, server, check) {
        Ok(warning) => warning,
        // ZLS finds a Zig by itself then. One that it is told to use must answer.
        Err(Failure::Failed(reason)) if environment.options.is_none() => Some(reason),
        Err(other) => return Err(if choice.is_some() { with_way_out(other) } else { other }),
    };
    Ok((environment, warning))
}

/// The Zig that the user chose. If it is gone, nothing else takes its place.
fn chosen(choice: &str, folder: &Path) -> Result<ToolCommand, Failure> {
    let path = chosen_path(choice, folder);
    let program = path.to_string_lossy().into_owned();
    let wrong = |what| Err(with_way_out(Failure::Failed(format!("{program} {what}."))));
    match () {
        () if path.is_dir() => wrong("is a folder, and not the program zig"),
        () if !path.is_file() => wrong("is not there"),
        () => Ok(ToolCommand { program, args: Vec::new() }),
    }
}

pub(super) fn offers(check: &Check<'_>, choice: Option<&str>) -> (&'static str, Result<String, Failure>, Vec<Offer>) {
    let rule = "The zig that tools.json names, or else the one on PATH.";
    let version = |compiler: ToolCommand| check.version(&compiler, "version", "");
    let automatic = find_tool("zig", &[]);
    let of_automatic = automatic.clone().and_then(version);
    let offer = |compiler: &ToolCommand| Offer {
        choice: Some(compiler.program.clone()),
        name: name_of(Path::new(&compiler.program)),
        detail: of_automatic.clone().unwrap_or_default(),
        about: format!("{} · named in tools.json, or found on PATH", compiler.program),
    };
    let found = automatic.iter().map(offer).collect();
    // The one that is found anyway was asked already.
    let other = choice.filter(|choice| !automatic.is_ok_and(|compiler| compiler.program == *choice));
    let used =
        other.map_or(of_automatic, |choice| chosen(choice, check.folder).and_then(version).map_err(with_way_out));
    (rule, used, found)
}

/// A shell can change PATH at startup, even when the chosen Zig is already first in our own PATH.
pub(super) fn for_terminal(
    choice: Option<&str>,
    folder: &Path,
    python: &[PathBuf],
) -> Result<Option<PathBuf>, Failure> {
    let compiler = if let Some(choice) = choice {
        chosen(choice, folder)?
    } else if let Some(compiler) = configured_tool("zig")? {
        compiler
    } else {
        return Ok(None);
    };
    let program = Path::new(&compiler.program);
    let name = format!("zig{EXE_SUFFIX}");
    let wrong = |why: &str| Err(Failure::Failed(format!("{} {why}.", compiler.program)));
    if !compiler.args.is_empty() {
        return wrong("needs arguments in tools.json that PATH cannot supply");
    }
    if program.file_name().is_none_or(|file| file != name.as_str()) {
        return wrong(&format!("must be named {name} for the shell to find it"));
    }
    if !executable(program) {
        return wrong("is missing or cannot be executed");
    }
    let directory = program.parent().expect("the program has a file name");
    if std::env::join_paths([directory]).is_err() {
        return wrong("is in a folder that cannot go on PATH");
    }
    for first in python {
        if first == directory {
            return Ok(None);
        }
        if executable(&first.join(&name)) {
            return wrong("is hidden by the zig in the project's Python environment");
        }
    }
    Ok(Some(directory.to_owned()))
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    if rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_err() {
        return false;
    }
    path.is_file()
}

fn versions(compiler: &ToolCommand, server: &ToolCommand, check: &Check<'_>) -> Result<Option<String>, Failure> {
    let version = |tool: &ToolCommand, option| {
        let answer = check.version(tool, option, "")?;
        Version::parse(&answer).map_err(|_| Failure::Failed(format!("Cannot read the version of {}.", tool.program)))
    };
    let zig = version(compiler, "version")?;
    let release = |version: &Version| (version.major, version.minor, version.pre.is_empty());
    let mut warnings = Vec::new();
    match version(server, "--version") {
        Ok(zls) if release(&zig) != release(&zls) => warnings.push(format!(
            "ZLS {zls} may give wrong answers with Zig {zig}. Use a matching ZLS from https://zigtools.org/zls/install."
        )),
        Ok(_) => {}
        Err(Failure::Failed(reason)) => warnings.push(reason),
        Err(other) => return Err(other),
    }
    if let Ok(bytes) = read_start(&check.folder.join("build.zig.zon"))
        && let Some(minimum) = minimum_zig_version(&String::from_utf8_lossy(&bytes))
        && zig.cmp_precedence(&minimum).is_lt()
    {
        warnings.push(format!("build.zig.zon needs Zig {minimum} or newer. The selected version is {zig}."));
    }
    Ok((!warnings.is_empty()).then(|| warnings.join(" ")))
}

/// Reads just the top-level minimum. A dependency, a string or a commented example can name another version.
pub fn minimum_zig_version(text: &str) -> Option<Version> {
    let mut chars = text.chars();
    let mut depth = 0;
    while let Some(next) = chars.next() {
        match next {
            '{' => depth += 1,
            '}' => depth -= 1,
            '/' | '\\' => {
                chars.find(|&c| c == '\n');
            }
            '"' => loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => {
                        chars.next()?;
                    }
                    _ => {}
                }
            },
            '.' if depth == 1 => {
                if let Some(rest) = chars.as_str().strip_prefix("minimum_zig_version") {
                    let value = rest.trim_start().strip_prefix('=')?.trim_start().strip_prefix('"')?;
                    return Version::parse(value.split_once('"')?.0).ok();
                }
            }
            _ => {}
        }
    }
    None
}
