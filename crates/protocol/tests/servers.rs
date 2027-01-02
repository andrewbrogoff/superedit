//! Which language servers a file has, and which one reformats it. The tests of the backend show that each of them is really started.

use protocol::{LanguageAsk, asked_server, formatter, language_servers};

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

#[test]
fn only_a_wish_to_reformat_goes_to_the_formatter() {
    let format = LanguageAsk::Format { tab: 4, spaces: true };
    for (path, for_code, for_format) in [
        ("a.py", Some("ty"), Some("ruff")),
        ("a.rs", Some("rust-analyzer"), Some("rust-analyzer")),
        ("a.txt", None, None),
    ] {
        assert_eq!(asked_server(path, &LanguageAsk::Hover), for_code, "{path}");
        assert_eq!(asked_server(path, &format), for_format, "{path}");
    }
}
