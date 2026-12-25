//! Which language servers a file has. The tests of the backend show that each of them is really started.

use protocol::language_servers;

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
