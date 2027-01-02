//! Makes the folder of a new project with its first files, for the box "New project" of the window.
//!
//! It only makes what is not there yet, and never takes the place of anything. Nothing that it makes is removed again: what is there after
//! a failure can already be the user's. The files are few, and no check of ours finds anything in them. Each project is one of its own,
//! whatever project lies around it.

use crate::files::{exact, failed};
use protocol::{Event, Failure, JSCONFIG, ProjectKind, Response};
use std::fs::{self, File};
use std::io::Write;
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

/// Carries out [`protocol::Request::CreateProject`]. `stop` ends Git, and `tell` hears which programs run.
pub fn create(
    path: &str,
    kind: ProjectKind,
    parent: bool,
    repository: bool,
    stop: &AtomicBool,
    tell: &dyn Fn(Event),
) -> Result<Response, Failure> {
    let folder = exact(path)?;
    let name = folder.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    protocol::project_name(name).map_err(|error| failed(path, error))?;
    if let Some(around) = folder.parent().filter(|_| parent) {
        make_folder(around).or_else(|error| if around.is_dir() { Ok(()) } else { Err(error) })?;
    }
    make_folder(folder)?;
    let manifest;
    let (files, more): (&[(&str, &str)], _) = match kind {
        ProjectKind::Empty => (&[], None),
        ProjectKind::Python => (&PYTHON, None),
        ProjectKind::JavaScript => (&JAVASCRIPT, None),
        ProjectKind::Rust => {
            make_folder(&folder.join("src"))?;
            manifest = cargo_manifest(name);
            (&RUST, Some(("Cargo.toml", manifest.as_str())))
        }
    };
    for (name, text) in files.iter().copied().chain(more) {
        let file = folder.join(name);
        let write = || File::create_new(&file)?.write_all(text.as_bytes());
        write().map_err(|error| failed(&file.to_string_lossy(), error))?;
    }
    let made = if repository { ::git::init(folder, stop, tell) } else { Ok(()) };
    Ok(Response::ProjectCreated { without_repository: made.err() })
}

fn make_folder(folder: &Path) -> Result<(), Failure> {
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
