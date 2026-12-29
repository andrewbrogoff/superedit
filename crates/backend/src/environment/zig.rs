//! Checks Zig before starting ZLS. A different release can give wrong answers, but the server can still be useful.

use super::{Check, Environment, path_with};
use crate::files::read_start;
use crate::tools::{find_on_path, find_tool};
use protocol::{Failure, ToolCommand};
use semver::Version;
use std::env::consts::EXE_SUFFIX;
use std::path::{Path, PathBuf};

pub(super) fn zig(server: &ToolCommand, check: &Check<'_>) -> Result<(Environment, Option<String>), Failure> {
    let mut environment = Environment::default();
    let compiler = match find_tool("zig", &[]) {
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
    if let Some(directory) = program.parent()
        && let Some(path) = path_with(vec![directory.to_owned()])
    {
        environment.variables.push(("PATH", path));
    }
    // A name such as zig-0.16 or zig.sh would never be found by searching PATH for zig.
    if program.file_name().is_none_or(|name| name != format!("zig{EXE_SUFFIX}").as_str()) {
        environment.options = Some(serde_json::json!({ "zig_exe_path": compiler.program }));
    }
    let warning = match versions(&compiler, server, check) {
        Ok(warning) => warning,
        Err(Failure::Failed(reason)) => Some(reason),
        Err(other) => return Err(other),
    };
    Ok((environment, warning))
}

/// The folder of the user's own Zig, if a shell would find another one or none. If its file has another name, a folder does not help.
pub(super) fn for_terminal() -> Option<PathBuf> {
    let zig = find_tool("zig", &[]).ok()?.program;
    if find_on_path("zig").as_ref() == Some(&zig) {
        return None;
    }
    let zig = PathBuf::from(zig);
    zig.file_name().filter(|name| *name == format!("zig{EXE_SUFFIX}").as_str())?;
    zig.parent().map(Path::to_owned)
}

fn versions(compiler: &ToolCommand, server: &ToolCommand, check: &Check<'_>) -> Result<Option<String>, Failure> {
    let version = |tool: &ToolCommand, option| {
        let answer = check.run(tool, &[option])?;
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
