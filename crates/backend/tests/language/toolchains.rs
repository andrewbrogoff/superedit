//! What reaches the language servers, and what the user hears when a toolchain is missing or too old.

use crate::fake::{Editor, Fake};
use crate::{failure_text, project, report};
use protocol::{Event, LanguageAsk, ToBackend, ToolState};
use serde_json::json;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

pub(super) fn configure(editor: &Editor, tools: serde_json::Value) {
    let settings = editor.program("zls").with_file_name(".config/superedit");
    fs::create_dir_all(&settings).unwrap();
    fs::write(settings.join("tools.json"), tools.to_string()).unwrap();
}

#[test]
fn rust_uses_the_toolchain_of_the_open_folder_without_installing_it() {
    let mut editor = Editor::start("rust environment", &["rustup", "rust-analyzer"]);
    editor.write("rust-toolchain.toml", "first");
    editor.write("nested/rust-toolchain", "other");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("nested/main.rs", 1, "one");
    let mut server = editor.server("rust-analyzer");
    for channel in ["first", "second", "third", "environment"] {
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
    assert_eq!(editor.end(), ["rust-analyzer"; 4]);
}

#[test]
fn rust_explains_a_missing_component() {
    for name in ["rust component", "proxy off PATH"] {
        let mut editor = Editor::start(name, &[]);
        if name == "proxy off PATH" {
            Fake::install(&editor.place, "rustup");
            let server = Fake::install(&editor.place, "rust-analyzer");
            configure(&editor, json!({ "rust-analyzer": [server, "--quiet"] }));
        } else {
            editor.install("rustup");
            editor.install("rust-analyzer");
        }
        editor.interface.open(&editor.folder.clone(), true);
        fs::write(editor.place.join("missing-component"), "").unwrap();
        for version in 1..=4 {
            editor.sync("main.rs", version, "one");
            let reason = failure_text(editor.ask("main.rs", LanguageAsk::Complete));
            assert!(reason.contains("rustup component add rust-analyzer") && reason.contains("stable"), "{reason}");
        }
        // All servers hear of every question that is not wanted any more. That is no reason to try again.
        let file = editor.place.join("missing-component");
        let looks = fs::read(&file).unwrap();
        editor.interface.send(&ToBackend::Cancel { id: 0 });
        thread::sleep(Duration::from_millis(200));
        assert!(!looks.is_empty() && fs::read(&file).unwrap() == looks, "{name}");
        fs::remove_file(&file).unwrap();
        editor.sync("main.rs", 5, "fixed");
        let mut server = editor.server("rust-analyzer");
        assert_eq!(server.expect_text("textDocument/didOpen").1, "fixed");
    }
}

#[test]
fn rustup_cannot_add_components_to_a_toolchain_selected_by_path() {
    let mut editor = Editor::start("custom rust", &["rustup", "rust-analyzer"]);
    let custom = editor.path("local rust");
    editor.write("rust-toolchain", &custom);
    fs::write(editor.place.join("missing-component"), "").unwrap();
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("main.rs", 1, "text");
    let reason = failure_text(editor.ask("main.rs", LanguageAsk::Complete));
    assert!(reason.contains(&custom) && !reason.contains("rustup component add"), "{reason}");
}

#[test]
fn without_rustup_a_pin_gets_a_warning_and_the_server_still_starts() {
    for pin in ["rust-toolchain.toml", "rust-toolchain", ""] {
        let mut editor = Editor::start(&format!("rust parent {pin} test"), &[]);
        let server = Fake::install(&editor.place, "rust-analyzer");
        configure(&editor, json!({ "rust-analyzer": [server] }));
        // The usual test folder is below superedit's own pin.
        editor.folder = project::RUST.make("standalone");
        let parent = editor.folder.parent().unwrap().to_owned();
        if !pin.is_empty() {
            fs::write(parent.join("rust-toolchain.toml"), "").unwrap();
        }
        if pin == "rust-toolchain" {
            editor.write(pin, "");
        }
        editor.interface.open(&editor.folder.clone(), true);
        editor.sync("main.rs", 1, "text");
        let mut warnings = vec![];
        editor.interface.wait_for(|event| {
            if let Event::Tool { name, state: ToolState::Missing { hint } } = event {
                assert_eq!(name, "Rust");
                warnings.push(hint.clone());
            }
            matches!(event, Event::Tool { name, state: ToolState::Starting } if name == "rust-analyzer")
        });
        assert_eq!(warnings.len(), usize::from(!pin.is_empty()));
        if let Some(warning) = warnings.first() {
            assert!(warning.contains(&format!("{pin} ")) && warning.contains("rustup"), "{warning}");
        }
        let server = editor.server("rust-analyzer");
        assert_eq!(server.variables[0].as_deref(), Some("0"));
        assert_eq!(server.variables[2], None);
        drop(server);
        editor.end();
        fs::remove_dir_all(parent).unwrap();
    }
}

#[test]
fn rustup_run_uses_the_requested_server_even_if_the_project_toolchain_lacks_it() {
    let mut editor = Editor::start("rustup run", &["rustup"]);
    configure(&editor, json!({ "rust-analyzer": ["rustup", "run", "stable", "rust-analyzer"] }));
    editor.write("rust-toolchain", "second");
    fs::write(editor.place.join("missing-component"), "").unwrap();
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("main.rs", 1, "text");
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name != "file watcher"));
    assert!(matches!(event, Event::Tool { state: ToolState::Starting, .. }), "{event:?}");
    let server = editor.server("rustup");
    assert_eq!(server.args, ["run", "stable", "rust-analyzer"]);
    assert_eq!(server.variables[0].as_deref(), Some("0"));
    assert_eq!(server.variables[2], None);
}

#[test]
fn rustup_explains_an_unset_default_an_oversized_answer_and_a_helper_that_stays() {
    for (channel, explanation) in [("none", "rustup default"), ("flood", "too long"), ("helper", "in time")] {
        let mut editor = Editor::start(channel, &["rustup", "rust-analyzer"]);
        editor.write("rust-toolchain", channel);
        editor.interface.open(&editor.folder.clone(), true);
        editor.sync("main.rs", 1, "");
        let event =
            editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name == "rust-analyzer"));
        let Event::Tool { state: ToolState::Stopped { last_error }, .. } = event else { panic!("{event:?}") };
        assert!(last_error.contains(explanation), "{last_error}");
        assert_eq!(last_error.contains("rustup default"), channel == "none", "{last_error}");
    }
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
            assert!(!warnings[0].contains("on PATH"));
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
fn questions_waiting_for_a_stuck_toolchain_share_the_timeout() {
    let mut editor = Editor::start("timeout", &["rustup", "rust-analyzer"]);
    editor.write("hang", "");
    editor.interface.open(&editor.folder.clone(), true);
    let start = Instant::now();
    editor.sync("a.rs", 1, "");
    let check = editor.silent_server();
    assert_eq!(check.name, "rustup");
    let ids = [LanguageAsk::Complete, LanguageAsk::Definition].map(|ask| editor.request("a.rs", ask));
    check.wait_until_killed();
    for id in ids {
        let reason = failure_text(editor.interface.answer(id));
        assert!(reason.contains("did not answer in time"), "{reason}");
    }
    assert!((Duration::from_secs(9)..Duration::from_secs(20)).contains(&start.elapsed()), "{:?}", start.elapsed());
    assert_eq!(editor.end(), ["rustup"]);
}

#[test]
fn the_backend_reports_the_probes_group_and_revoking_trust_stops_it_quietly() {
    let mut editor = Editor::start("lost trust", &["rustup", "rust-analyzer"]);
    editor.write("hang", "");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.rs", 1, "");
    let check = editor.silent_server();
    let group = check.variables[0].as_ref().unwrap().parse().unwrap();
    let start = Instant::now();
    editor.interface.open(&editor.folder.clone(), false);
    check.wait_until_killed();
    assert!(start.elapsed() < Duration::from_secs(2));
    fs::remove_file(editor.folder.join("hang")).unwrap();
    editor.interface.open(&editor.folder.clone(), true);
    let mut events = vec![];
    let event = editor.interface.wait_for(|event| {
        if matches!(event, Event::GroupStarted { .. } | Event::GroupEnded { .. }) {
            events.push(event.clone());
        }
        matches!(event, Event::Tool { name, .. } if name == "rust-analyzer")
    });
    assert!(matches!(event, Event::Tool { state: ToolState::Starting, .. }), "{event:?}");
    assert!(events.starts_with(&[Event::GroupStarted { group }, Event::GroupEnded { group }]), "{events:?}");
    drop(editor.server("rust-analyzer"));
}

#[test]
fn a_tool_version_starts_at_the_first_word_after_the_exact_prefix() {
    use backend::tool_version;
    assert_eq!(tool_version("Python 3.12.1 :: Anaconda, Inc.", "Python "), Some("3.12.1"));
    assert_eq!(tool_version("\t0.17.0-dev.123+abc\r\n", ""), Some("0.17.0-dev.123+abc"));
    assert_eq!(tool_version("python 3.12", "Python "), None);
    assert_eq!(tool_version("Python unknown 3.12", "Python "), None);
    assert_eq!(tool_version("Python ３.12", "Python "), None);
    assert_eq!(tool_version("Python \t", "Python "), None);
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
    let zig = Fake::install(&editor.place, "zig.custom");
    configure(&editor, json!({ "zig": [zig] }));
    editor.write("version", "0.17.0-dev.123");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.zig", 1, "text");
    let mut zls = editor.silent_server();
    let hello = zls.expect("initialize");
    assert_eq!(hello["params"]["initializationOptions"]["zig_exe_path"], json!(zig));
    assert_eq!(env::split_paths(zls.variables[1].as_ref().unwrap()).next(), Some(editor.place.clone()));
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name != "file watcher"));
    let Event::Tool { state: ToolState::Missing { hint }, .. } = event else { panic!("{event:?}") };
    assert!(hint.contains("0.17.0-dev.123") && hint.contains("0.17.1"), "{hint}");
}

/// PATH separates its folders with a `:`, so a folder with one in its name cannot be on it.
#[cfg(unix)]
#[test]
fn zls_hears_of_a_zig_whose_folder_cannot_be_on_path() {
    let mut editor = Editor::start("zig colon", &["zls"]);
    let folder = editor.place.join("zig:own");
    fs::create_dir(&folder).unwrap();
    let zig = Fake::install(&folder, "zig");
    configure(&editor, json!({ "zig": [zig] }));
    editor.write("version", "0.17.1");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.zig", 1, "text");
    let hello = editor.silent_server().expect("initialize");
    assert_eq!(hello["params"]["initializationOptions"]["zig_exe_path"], json!(zig));
}

#[test]
fn the_usual_zig_name_leaves_zls_free_to_use_its_own_settings() {
    let mut editor = Editor::start("zig settings", &["zig", "zls"]);
    editor.write("version", "0.17.1");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.zig", 1, "text");
    let mut zls = editor.silent_server();
    let hello = zls.expect("initialize");
    assert!(hello["params"]["initializationOptions"].get("zig_exe_path").is_none());
}

#[test]
fn zls_can_find_its_own_zig_when_the_one_on_the_path_fails() {
    let mut editor = Editor::start("broken zig", &["zig", "zls"]);
    editor.write("broken-zig", "");
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.zig", 1, "text");
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name != "file watcher"));
    let Event::Tool { name, state: ToolState::Missing { hint } } = event else { panic!("{event:?}") };
    assert_eq!(name, "Zig");
    assert!(hint.contains("gave no version when asked: unknown"), "{hint}");
    let mut zls = editor.silent_server();
    assert!(zls.expect("initialize")["params"]["initializationOptions"].get("zig_exe_path").is_none());
}

#[test]
fn an_unreadable_zls_version_does_not_hide_the_minimum_zig_version() {
    let mut editor = Editor::start("unknown zls", &["zig", "zls"]);
    editor.write("version", "unknown");
    editor.write("build.zig.zon", r#".{ .minimum_zig_version = "0.18.0", }"#);
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.zig", 1, "text");
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name != "file watcher"));
    let Event::Tool { state: ToolState::Missing { hint }, .. } = event else { panic!("{event:?}") };
    assert!(hint.contains("zls") && hint.contains("0.18.0") && hint.contains("0.17.1"), "{hint}");
    drop(editor.server("zls"));
}

#[test]
fn losing_trust_clears_a_zig_warning_before_another_server_starts() {
    let mut editor = Editor::start("zig warning", &["zig", "zls"]);
    editor.write("version", &"a".repeat(65536));
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("a.zig", 1, "text");
    let mut zls = editor.server("zls");
    zls.expect("textDocument/didOpen");
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name != "file watcher"));
    let Event::Tool { state: ToolState::Missing { hint }, .. } = event else { panic!("{event:?}") };
    assert!(hint.contains("too long"), "{hint}");
    editor.interface.wait_for(|event| matches!(event, Event::Tool { name, state: ToolState::Ready } if name == "zls"));
    editor.interface.open(&editor.folder.clone(), false);
    zls.expect_stop();
    editor.interface.open(&editor.folder.clone(), true);
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name != "file watcher"));
    assert_eq!(event, Event::Tool { name: "Zig".into(), state: ToolState::Ready });
}

#[test]
fn a_separate_rust_analyzer_does_not_need_the_rustup_component() {
    let mut editor = Editor::start("separate analyzer", &["rustup"]);
    // The test normally gives each program a hard link to the same executable, as rustup does.
    let server = editor.program("standalone");
    fs::copy(editor.program("rustup"), &server).unwrap();
    configure(&editor, json!({ "rust-analyzer": [server] }));
    fs::write(editor.place.join("missing-component"), "").unwrap();
    editor.interface.open(&editor.folder.clone(), true);
    editor.sync("main.rs", 1, "text");
    let event = editor.interface.wait_for(|event| matches!(event, Event::Tool { name, .. } if name == "rust-analyzer"));
    assert!(matches!(event, Event::Tool { state: ToolState::Starting, .. }), "{event:?}");
    drop(editor.server("standalone"));
}
