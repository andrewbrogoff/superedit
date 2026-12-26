//! Checks Zig before starting ZLS. A different release can give wrong answers, but the server can still be useful.

use super::{Environment, path_with, probe};
use crate::files::read_start;
use crate::tools::find_tool;
use protocol::ToolCommand;
use semver::Version;
use std::path::Path;

pub fn zig(folder: &Path, server: &ToolCommand, cancelled: &dyn Fn() -> bool) -> (Environment, Option<String>) {
    let mut environment = Environment::default();
    let Ok(compiler) = find_tool("zig", &[]) else { return (environment, None) };
    // ZLS looks for Zig itself. It must find the one we checked, even when tools.json names it.
    if let Some(directory) = Path::new(&compiler.program).parent()
        && let Some(path) = path_with(vec![directory.to_owned()])
    {
        environment.variables.push(("PATH", path));
    }
    let version = |tool, option| Version::parse(&probe(tool, &[option], folder, cancelled).ok()?).ok();
    let Some(zig) = version(&compiler, "version") else { return (environment, None) };
    let release = |version: &Version| (version.major, version.minor, version.pre.is_empty());
    let mut warnings = Vec::new();
    if let Some(zls) = version(server, "--version")
        && release(&zig) != release(&zls)
    {
        warnings.push(format!(
            "ZLS {zls} may give wrong answers with Zig {zig}. Use a matching ZLS from https://zigtools.org/zls/install."
        ));
    }
    if let Ok(bytes) = read_start(&folder.join("build.zig.zon"))
        && let Some(minimum) = minimum_zig_version(&String::from_utf8_lossy(&bytes))
        && zig.cmp_precedence(&minimum).is_lt()
    {
        warnings.push(format!("build.zig.zon needs Zig {minimum} or newer. Zig {zig} is on PATH."));
    }
    (environment, (!warnings.is_empty()).then(|| warnings.join(" ")))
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
