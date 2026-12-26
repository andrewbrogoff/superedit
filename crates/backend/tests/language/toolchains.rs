//! What reaches the language servers, and what the user hears when a toolchain is missing or too old.

use crate::fake::{Editor, Fake};
use crate::{failure_text, project, report};
use protocol::{Event, LanguageAsk, ToolState};
use serde_json::json;
use std::{env, fs};

#[test]
fn rust_uses_the_toolchain_of_the_open_folder_without_installing_it() {
    let mut editor = Editor::start("rust environment", &["rustup", "rust-analyzer"]);
    editor.write("rust-toolchain.toml", "first");
    editor.write("nested/rust-toolchain", "other");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("nested/main.rs", 1, "one");
    let mut server = editor.server("rust-analyzer");
    for channel in ["first", "second", "third"] {
        if channel != "first" {
            let pin = if channel == "second" { "rust-toolchain.toml" } else { "rust-toolchain" };
            editor.write(pin, channel);
            server.expect_stop();
            server = editor.server("rust-analyzer");
        }
        let [automatic, _, toolchain] = &server.variables;
        assert_eq!(automatic.as_deref(), Some("0"));
        assert_eq!(toolchain.as_deref(), Some(channel));
        assert_eq!(server.expect_text("textDocument/didOpen").1, "one");
    }
    editor.write("rust-toolchain", "gone");
    server.expect_stop();
    let reason = failure_text(editor.ask("nested/main.rs", LanguageAsk::Complete));
    assert!(reason.contains("gone") && reason.contains("rustup toolchain install"), "{reason}");
    assert_eq!(editor.end(), ["rust-analyzer", "rust-analyzer", "rust-analyzer"]);
}

#[test]
fn rust_explains_a_missing_component() {
    let mut editor = Editor::trusted("rust component", &["rustup", "rust-analyzer"]);
    editor.write("missing-component", "");
    editor.sync("main.rs", 1, "one");
    let event =
        editor.interface.wait_for(|event| matches!(event, Event::Tool { state: ToolState::Stopped { .. }, .. }));
    let Event::Tool { state: ToolState::Stopped { last_error }, .. } = event else { unreachable!() };
    assert!(last_error.contains("rustup component add rust-analyzer"), "{last_error}");
}

#[test]
fn a_parent_pin_is_not_ignored_without_rustup() {
    let mut editor = Editor::start("rust parent", &["rust-analyzer"]);
    fs::write(editor.place.join("rust-toolchain.toml"), "[toolchain]\nchannel='nightly'").unwrap();
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("main.rs", 1, "text");
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name == "rust-analyzer"));
    let Event::Tool { state: ToolState::Stopped { last_error }, .. } = event else { panic!("{event:?}") };
    assert!(last_error.contains("rust-toolchain.toml") && last_error.contains("rustup"), "{last_error}");
    assert!(editor.end().is_empty());
}

#[test]
fn zig_warns_once_about_incompatible_versions_and_keeps_answering() {
    let mut editor = Editor::start("zig versions", &["zig", "zls"]);
    editor.write("version", "0.16.2");
    editor.write("build.zig.zon", ".{ .minimum_zig_version = \"0.18.0\", }");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.zig", 1, "text");
    let mut zls = editor.server("zls");
    for expected in [Some("0.16.2"), None, Some("0.18.0")] {
        zls.expect("textDocument/didOpen");
        let mut warnings = vec![];
        editor.interface.wait_for(|event| {
            if let Event::Tool { name, state: ToolState::Missing { hint } } = event {
                assert_eq!(name, "Zig");
                warnings.push(hint.clone());
            }
            matches!(event, Event::Tool { name, state: ToolState::Ready } if name == "zls")
        });
        assert_eq!(warnings.len(), usize::from(expected.is_some()), "{warnings:?}");
        if let Some(version) = expected {
            assert!(warnings[0].contains(version) && warnings[0].contains("0.17.1"), "{warnings:?}");
            assert_eq!(warnings[0].contains("ZLS"), version == "0.16.2");
        }
        report(&mut editor, &mut zls, "a.zig");
        if expected == Some("0.18.0") {
            break;
        }
        drop(zls);
        editor.wait_for_end_of("zls");
        if expected.is_none() {
            editor.write("version", "0.17.0");
        }
        editor.sync("a.zig", 1, "text");
        zls = editor.server("zls");
    }
    editor.write("build.zig.zon", r#".{ .minimum_zig_version = "0.17.1", }"#);
    zls.expect_stop();
    let mut restarted = editor.server("zls");
    restarted.expect("textDocument/didOpen");
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name != "file watcher"));
    assert_eq!(event, Event::Tool { name: "Zig".into(), state: ToolState::Ready });
    report(&mut editor, &mut restarted, "a.zig");
}

#[test]
fn a_toolchain_check_ends_with_trust_or_after_three_seconds() {
    for revoke in [true, false] {
        let mut editor = Editor::start(if revoke { "lost trust" } else { "timeout" }, &["rustup", "rust-analyzer"]);
        editor.write("hang", "");
        editor.interface.open(&editor.folder.clone(), true);
        editor.sync("a.rs", 1, "");
        let check = editor.silent_server();
        assert_eq!(check.name, "rustup");
        let start = std::time::Instant::now();
        if revoke {
            editor.interface.open(&editor.folder.clone(), false);
            check.wait_until_killed();
            assert!(start.elapsed().as_secs() < 2);
        } else {
            check.wait_until_killed();
            let event =
                editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name != "file watcher"));
            let Event::Tool { state: ToolState::Stopped { last_error }, .. } = event else { panic!("{event:?}") };
            assert!(last_error.contains("did not answer in time"), "{last_error}");
        }
        assert_eq!(editor.end(), ["rustup"]);
    }
}

#[test]
fn without_a_pin_or_rustup_the_users_own_rust_still_works() {
    let mut editor = Editor::start("rust standalone", &["rust-analyzer"]);
    // The usual test folder is under superedit's own rust-toolchain.toml.
    let folder = project::RUST.make("standalone");
    editor.interface.open(&folder, true);
    editor.folder = folder.clone();
    editor.sync("src/lib.rs", 1, "one");
    let mut server = editor.server("rust-analyzer");
    assert_eq!(server.variables[0].as_deref(), Some("0"));
    assert_eq!(server.variables[2], None);
    server.expect("textDocument/didOpen");
    drop(server);
    editor.end();
    fs::remove_dir_all(folder.parent().unwrap()).unwrap();
}

#[test]
fn only_the_projects_own_minimum_counts_even_across_lines() {
    let manifest = r#".{
        .paths = .{ "a//b", "a\"}", },
        // .minimum_zig_version = "9.9.9",
        .dependencies = .{ .example = .{ .minimum_zig_version = "8.8.8" } },
        .minimum_zig_version =
            "0.17.0-dev.123+abc",
    }"#;
    assert_eq!(backend::minimum_zig_version(manifest).unwrap().to_string(), "0.17.0-dev.123+abc");
    assert_eq!(backend::minimum_zig_version(".{ .minimum_zig_version = \"broken\", }"), None);
}

#[test]
fn zig_uses_the_configured_compiler_and_distinguishes_development_from_release() {
    let mut editor = Editor::start("zig development", &["zls"]);
    let settings = editor.program("zls").with_file_name(".config/superedit");
    fs::create_dir_all(&settings).unwrap();
    let zig = Fake::install(&editor.place, "zig");
    fs::write(settings.join("tools.json"), json!({ "zig": [zig] }).to_string()).unwrap();
    editor.write("version", "0.17.0-dev.123");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.zig", 1, "text");
    let zls = editor.server("zls");
    assert_eq!(env::split_paths(zls.variables[1].as_ref().unwrap()).next(), Some(editor.place.clone()));
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name != "file watcher"));
    let Event::Tool { state: ToolState::Missing { hint }, .. } = event else { panic!("{event:?}") };
    assert!(hint.contains("0.17.0-dev.123") && hint.contains("0.17.1"), "{hint}");
}
