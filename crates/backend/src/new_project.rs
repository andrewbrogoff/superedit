//! Makes the folder of a new project with its first files, for the box "New project" of the window.
//!
//! It only makes what is not there yet, and replaces nothing. It goes by paths: if another program puts a link in place of a folder
//! meanwhile, the rest is made where that leads. Nothing that it makes is removed again: after a failure it can already be the user's.
//! Only a half-made environment is, see `new_environment.rs`.
//! The files are few, and no check of ours finds anything in them. Each project is one of its own, whatever project lies around it.

use crate::files::{exact, failed};
use crate::names::{Rights, create_whole};
use crate::new_environment;
use protocol::{Event, Failure, JSCONFIG, NewEnvironment, ProjectKind, Response};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

const PYTHON: [(&str, &str); 4] = [
    (
        "main.py",
        r#"def greeting(name: str) -> str:
    return f"Hello, {name}!"


if __name__ == "__main__":
    print(greeting("world"))
"#,
    ),
    (
        "test_main.py",
        r#"from main import greeting


def test_greeting() -> None:
    assert greeting("Ada") == "Hello, Ada!"
"#,
    ),
    (
        "pyproject.toml",
        r#"# With this section, pytest does not look for settings in the folders around this one.
[tool.pytest.ini_options]
pythonpath = ["."]
"#,
    ),
    (".gitignore", "__pycache__/\n.venv/\n"),
];

/// The function has a file of its own, so that the test does not start the program.
const JAVASCRIPT: [(&str, &str); 6] = [
    (
        "main.js",
        r#"import { greeting } from "./greeting.js";

console.log(greeting("world"));
"#,
    ),
    (
        "greeting.js",
        r"/** @param {string} name */
export function greeting(name) {
  return `Hello, ${name}!`;
}
",
    ),
    (
        "greeting.test.js",
        r#"// @ts-ignore TypeScript knows Node's own modules only with the package @types/node.
import assert from "node:assert/strict";
// @ts-ignore
import test from "node:test";
import { greeting } from "./greeting.js";

test("greets by name", () => {
  assert.equal(greeting("Ada"), "Hello, Ada!");
});
"#,
    ),
    (
        "package.json",
        r#"{
  "private": true,
  "type": "module",
  "scripts": {
    "start": "node main.js",
    "test": "node --test"
  }
}
"#,
    ),
    ("jsconfig.json", JSCONFIG),
    (".gitignore", "node_modules/\n"),
];

const RUST: [(&str, &str); 2] = [
    (
        "src/main.rs",
        r#"fn main() {
    println!("{}", greeting("world"));
}

fn greeting(name: &str) -> String {
    format!("Hello, {name}!")
}

#[cfg(test)]
mod tests {
    use super::greeting;

    #[test]
    fn greets_by_name() {
        assert_eq!(greeting("Ada"), "Hello, Ada!");
    }
}
"#,
    ),
    (".gitignore", "/target\n"),
];

/// Carries out [`protocol::Request::CreateProject`]. `stop` ends the program that runs and each one after it. `tell` hears which programs run.
pub fn create(
    path: &str,
    kind: ProjectKind,
    parent: bool,
    repository: bool,
    environment: NewEnvironment,
    stop: &AtomicBool,
    tell: &dyn Fn(Event),
) -> Result<Response, Failure> {
    let (folder, name) = place(path, parent)?;
    make_folder(folder)?;
    let manifest = cargo_manifest(name);
    let (files, more): (&[(&str, &str)], _) = match kind {
        ProjectKind::Empty => (&[], None),
        ProjectKind::Python => (&PYTHON, None),
        ProjectKind::JavaScript => (&JAVASCRIPT, None),
        ProjectKind::Rust => (&RUST, Some(("Cargo.toml", manifest.as_str()))),
    };
    for (name, text) in files.iter().copied().chain(more) {
        let file = folder.join(name);
        create_whole(folder, &file, text.as_bytes(), Rights::Usual)
            .map_err(|error| failed(&file.to_string_lossy(), error))?;
    }
    let made = if repository { ::git::init(folder, stop, tell) } else { Ok(()) };
    let (without_environment, without_pytest) = match environment {
        NewEnvironment::No => (None, None),
        wanted => match new_environment::make(folder, wanted == NewEnvironment::WithPytest, stop, tell) {
            Ok(without_pytest) => (None, without_pytest),
            Err(failure) => (Some(failure), None),
        },
    };
    Ok(Response::ProjectCreated { without_repository: made.err(), without_environment, without_pytest })
}

/// The path and the name of a new folder, whose name must be one that is allowed. With `parent`, the folder around it is made if it is missing.
pub fn place(path: &str, parent: bool) -> Result<(&Path, &str), Failure> {
    let folder = exact(path)?;
    let name = folder.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    protocol::project_name(name).map_err(|error| failed(path, error))?;
    if let Some(around) = folder.parent().filter(|_| parent) {
        make_folder(around).or_else(|error| if around.is_dir() { Ok(()) } else { Err(error) })?;
    }
    Ok((folder, name))
}

pub fn make_folder(folder: &Path) -> Result<(), Failure> {
    fs::create_dir(folder).map_err(|error| failed(&folder.to_string_lossy(), error))
}

fn cargo_manifest(project: &str) -> String {
    format!(
        r#"[package]
name = "{}"
version = "0.1.0"
edition = "2024"

# With this, Cargo does not look for a workspace in the folders around this one.
[workspace]
"#,
        package_name(project)
    )
}

/// The name of a project as Cargo allows it for a package. Folders can have names with spaces and with letters of every language.
pub fn package_name(project: &str) -> String {
    /// Cargo keeps folders with these names where the program would be.
    const TAKEN: [&str; 4] = ["build", "deps", "examples", "incremental"];
    // The name of the program gets longer while it is built, and the system allows 255 bytes.
    let letter = |letter: char| if letter.is_ascii_alphanumeric() || letter == '_' { letter } else { '-' };
    let name: String = project.chars().take(64).map(letter).collect();
    let is_taken = TAKEN.iter().any(|taken| name.eq_ignore_ascii_case(taken));
    if is_taken || !name.starts_with(|first: char| first.is_ascii_alphabetic()) {
        return format!("project-{name}");
    }
    name
}
