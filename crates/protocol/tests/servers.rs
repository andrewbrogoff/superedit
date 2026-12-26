//! Which language servers a file has, and which one reformats it. The tests of the backend show that each of them is really started.

use protocol::{formatter, language_servers};

#[test]
fn a_file_has_the_servers_of_its_language() {
    for (path, servers) in [
        ("/project/a.py", &["ty", "ruff"][..]),
        ("C:\\project\\types.pyi", &["ty", "ruff"]),
        ("a.b.jsx", &["tsc"]),
        ("a.rs", &["rust-analyzer"]),
        ("a.hpp", &["clangd"]),
        ("build.zig", &["zls"]),
        ("notes.txt", &[]),
        ("/project.py/Makefile", &[]),
        (".py", &[]),
        ("", &[]),
    ] {
        assert_eq!(language_servers(path), servers, "{path}");
    }
}

#[test]
fn ruff_reformats_python_and_every_other_server_its_own_language() {
    for (path, server) in [
        ("a.py", Some("ruff")),
        ("a.js", Some("tsc")),
        ("a.rs", Some("rust-analyzer")),
        ("a.c", Some("clangd")),
        ("a.zig", Some("zls")),
        ("notes.txt", None),
    ] {
        assert_eq!(formatter(path), server, "{path}");
    }
}
