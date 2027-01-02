//! Which language servers a file has, and which one reformats it. The tests of the backend show that each of them is really started.

use protocol::{Dialect, LanguageAsk, asked_server, formatter, is_node_test, language_servers};

#[test]
fn a_file_has_the_servers_of_its_language() {
    for (path, servers) in [
        ("/project/a.py", &["ty", "ruff"][..]),
        ("C:\\project\\types.pyi", &["ty", "ruff"]),
        ("a.b.jsx", &["tsc"]),
        ("a.d.mts", &["tsc"]),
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
        ("a.tsx", Some("tsc")),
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

#[test]
fn each_server_of_a_file_can_be_asked_for_fixes() {
    let asked = |path, server: &str| asked_server(path, &LanguageAsk::Fixes { server: server.into() });
    assert_eq!([asked("a.py", "ty"), asked("a.py", "ruff")], [Some("ty"), Some("ruff")]);
    assert_eq!([asked("a.rs", "ruff"), asked("a.txt", "ty")], [None, None]);
}

#[test]
fn each_form_of_javascript_has_its_endings() {
    use Dialect::*;
    for (endings, dialect, is_typed, runs_in_node) in [
        (&["js", "mjs", "cjs"][..], JavaScript, false, true),
        (&["jsx"], Jsx, false, false),
        (&["ts", "mts", "cts", "d.ts", "d.mts", "test.ts"], TypeScript, true, true),
        (&["tsx"], Tsx, true, false),
    ] {
        for ending in endings {
            assert_eq!(Dialect::of(&format!("/project/a.{ending}")), Some(dialect), "{ending}");
        }
        assert_eq!((dialect.is_typed(), dialect.runs_in_node()), (is_typed, runs_in_node), "{dialect:?}");
    }
    for path in ["ts", "a.ts/b", "a.json", ".ts", "a.ts.map", ""] {
        assert_eq!(Dialect::of(path), None, "{path}");
    }
}

/// As the documentation of `node --test` lists them.
#[test]
fn node_looks_for_tests_in_files_with_these_names() {
    for path in
        ["test.js", "test-a.mjs", "a.test.cjs", "a-test.ts", "a_test.mts", "b/a.test.cts", "test/a.js", "b/test/c/a.ts"]
    {
        assert!(is_node_test(path), "{path}");
    }
    for path in [
        "a.js",
        "tests.js",
        "testing.ts",
        "a.test.tsx",
        "a.test.jsx",
        "a.test.py",
        "tests/a.js",
        "test",
        "a.js/test",
        "",
    ] {
        assert!(!is_node_test(path), "{path}");
    }
}
