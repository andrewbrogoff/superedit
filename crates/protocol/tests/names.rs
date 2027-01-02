//! How the editor and backend agree on file names, places and Cargo test groups.

use std::path::Path;

#[test]
fn a_place_follows_the_longest_existing_file_name() {
    let argument = "shop:12:5";
    let point = |line, utf16| Some(text::Point { line, utf16 });
    assert_eq!(protocol::file_place(argument, |name| name == argument), (argument, None));
    assert_eq!(protocol::file_place(argument, |name| name == "shop:12"), ("shop:12", point(4, 0)));
    assert_eq!(protocol::file_place(argument, |_| false), ("shop", point(11, 4)));
    for name in [":12", "shop::", "shop:two"] {
        assert_eq!(protocol::file_place(name, |_| false), (name, None));
    }
}

#[test]
fn cargo_test_groups_keep_the_package_but_drop_the_library_name() {
    assert_eq!(protocol::cargo_package("path+file:///project#shop@0.1.0"), Some("shop"));
    assert_eq!(protocol::cargo_package("path+file:///project/shop#0.1.0"), Some("shop"));
    assert_eq!(protocol::cargo_package("shop"), None);
    assert_eq!(protocol::cargo_group("shop · lib storefront"), "shop · lib");
    assert_eq!(protocol::cargo_group("shop · test basket"), "shop · test basket");
}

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
fn a_project_name_is_one_name_in_the_chosen_folder() {
    for name in ["shop", "My shop 2", "Größe", ".config", "a..b", "-x", " a"] {
        assert!(protocol::project_name(name).is_ok(), "{name}");
    }
    for name in ["", ".", "..", "/", "/shop", "shop/", "shop/.", "./shop", "a/b", "../shop", "a\0b"] {
        assert!(protocol::project_name(name).is_err(), "{name:?}");
    }
    for name in ["con", "a\\b", "C:", "C:shop", "shop.", "a?"] {
        assert_eq!(protocol::project_name(name).is_err(), cfg!(windows), "{name}");
    }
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

#[test]
fn installed_packages_are_known_by_the_names_of_their_folders() {
    let is_in_package = |path: &str| protocol::is_in_package(Path::new(path));
    assert!(["node_modules/a.js", "web/Node_Modules/b/c.js", "bower_components"].into_iter().all(is_in_package));
    assert!(!["a.js", "web/my_node_modules/a.js", "node_modules.js"].into_iter().any(is_in_package));
}

/// The window opens it, and only the name says whether the editor knows its language.
#[test]
fn a_new_project_begins_with_a_file_in_its_own_language() {
    use protocol::ProjectKind::{Empty, JavaScript, Python, Rust};
    let files = [Empty, Python, JavaScript, Rust].map(protocol::ProjectKind::main_file);
    assert_eq!(files, [None, Some("main.py"), Some("main.js"), Some("src/main.rs")]);
}
