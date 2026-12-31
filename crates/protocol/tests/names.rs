//! The tree and the file worker agree on which paths stay inside the project.

use std::path::Path;

#[test]
fn an_agent_can_name_source_files_but_not_private_files_or_their_children() {
    for name in ["a.js", "./src/main.rs", "a/.github/check", "a/.environment", ".gitignore", "日本語.py"] {
        assert!(protocol::source_path(Path::new(name)), "{name}");
    }
    for name in [
        "",
        ".",
        "/project/a",
        "a/../b",
        "NUL.py",
        "a:b",
        "src/.git/config",
        ".GIT",
        "a/.env",
        ".Env.local",
        "a/.ENV.prod/b",
        ".env/b",
    ] {
        assert!(!protocol::source_path(Path::new(name)), "{name}");
    }
}

#[test]
fn a_name_stays_inside_the_folder_and_can_be_used_on_windows() {
    let root = Path::new("project");
    let check = |name: &str| protocol::tree_path(root, &root.join(name)).map(Path::to_owned);
    for name in ["", "..", "dir/../a", "a\0b"] {
        assert!(check(name).is_err(), "{name:?}");
    }
    for name in ["a.", "x ", "con.txt", "COM1", "lpt².ini", "a:b", "a?", "a\x1f"] {
        assert!(!protocol::windows_name(name));
        assert_eq!(check(name).is_err(), cfg!(windows), "{name:?}");
    }
    for name in ["COM10.rs", "a b/.gitignore", "auxiliary", "lpt", "x/你好"] {
        assert!(Path::new(name).iter().all(|part| protocol::windows_name(part.to_str().unwrap())));
        assert_eq!(check(name).unwrap(), Path::new(name));
    }
    assert!(protocol::tree_path(root, Path::new("project2/a")).is_err());
}

#[test]
fn temporary_saves_match_only_the_names_the_writer_produces() {
    let long = "🍎".repeat(50);
    let file = protocol::temporary_save_name(&format!("{long}x"), u32::MAX);
    assert_eq!(file, format!(".{long}.superedit-4294967295"));
    for name in [file.as_str(), "src/.a.superedit-0", "..a.superedit-0.superedit-1", ".file.superedit-.superedit-0"] {
        assert!(protocol::is_temporary_save(Path::new(name)), "{name}");
    }
    for name in [
        "",
        ".superedit-0",
        "..superedit-0",
        "a.superedit-0",
        ".a.superedit-01",
        ".a.superedit-+1",
        ".a.superedit-4294967296",
        ".a.superedit-1/test.py",
        &format!(".{long}x.superedit-0"),
    ] {
        assert!(!protocol::is_temporary_save(Path::new(name)), "{name}");
    }
}

#[test]
fn a_tool_path_can_be_resolved_before_the_tool_exists() {
    let folder = Path::new("project");
    let tool = Path::new("tools").join("zig.custom");
    assert_eq!(protocol::chosen_path("tools/zig.custom", folder).as_os_str(), folder.join(&tool).as_os_str());
    if let Some(home) = std::env::home_dir() {
        assert_eq!(protocol::chosen_path("~/tools/zig.custom", folder), home.join(tool));
    }
}
