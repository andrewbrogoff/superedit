//! Which folder is opened, and where unsaved text is kept.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};
use superedit::{folder_to_open, state_folder};

/// Tests run in the folder of their crate.
fn crate_folder() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn empty_folder() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

#[test]
fn an_unknown_option_before_a_path_shows_usage() {
    let home = empty_folder();
    let output = Command::new(env!("CARGO_BIN_EXE_superedit"))
        .current_dir(home.path())
        .envs(["HOME", "XDG_STATE_HOME", "LOCALAPPDATA"].map(|name| (name, home.path())))
        .args(["--unknown", "missing/file"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr).unwrap().contains("usage: superedit"));
}

#[cfg(unix)]
#[test]
fn a_device_is_not_a_regular_file() {
    let state = empty_folder();
    let error = superedit::window_to_open(Path::new("/dev/null"), state.path().to_owned()).err().unwrap();
    assert!(error.contains("choose a regular file"), "{error}");
}

#[cfg(unix)]
#[test]
fn an_overlong_file_name_preserves_the_lookup_error() {
    let directory = empty_folder();
    let home = directory.path();
    let path = home.join("x".repeat(4096));
    let reason = path.symlink_metadata().unwrap_err();
    let error = superedit::window_to_open(&path, home.to_owned()).err();
    assert_eq!(error, Some(format!("{} cannot be opened: {reason}", path.display())));
}

#[test]
fn a_folder_gets_its_absolute_path() {
    let tests = crate_folder().join("tests");
    for written in ["tests", "./tests", tests.to_str().unwrap()] {
        assert_eq!(folder_to_open(Path::new(written)), Ok(tests.clone()), "{written}");
    }
}

#[test]
fn what_cannot_be_opened_is_refused_with_the_reason() {
    let refuses = |path: &Path, reason: &str| {
        let refusal = folder_to_open(path).unwrap_err();
        assert!(refusal.contains(reason), "{refusal}");
    };
    refuses(Path::new("Cargo.toml"), "Cargo.toml is not a folder");
    let reason = fs::metadata("missing").unwrap_err().to_string();
    refuses(Path::new("missing"), &format!("missing cannot be opened: {reason}"));
    refuses(Path::new(""), "cannot be opened");
    // Windows does not look at the disk for "..", so there this is the folder we are in.
    #[cfg(unix)]
    refuses(Path::new("missing/.."), "cannot be opened");
}

/// Runs this test again in a process with other variables, because a process cannot safely change its own.
fn state_folder_with(variables: &[(&str, &Path)]) -> Result<PathBuf, String> {
    let mut command = Command::new(env::current_exe().unwrap());
    command.args(["--exact", "unsaved_text_is_kept_in_the_usual_place_of_the_system", "--nocapture"]);
    for name in ["HOME", "XDG_STATE_HOME", "LOCALAPPDATA"] {
        command.env_remove(name);
    }
    let output = command.env(CHILD, "").envs(variables.iter().copied()).output().unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    let find = |word| said.lines().find_map(|line| line.split_once(word)).map(|(_, rest)| rest.to_owned());
    find("kept in ").map(PathBuf::from).ok_or_else(|| find("refused: ").expect(&said))
}

const CHILD: &str = "SUPEREDIT_TEST_CHILD";

#[test]
fn unsaved_text_is_kept_in_the_usual_place_of_the_system() {
    if env::var_os(CHILD).is_some() {
        match state_folder() {
            Ok(folder) => println!("\nkept in {}", folder.display()),
            Err(reason) => println!("\nrefused: {reason}"),
        }
        return;
    }
    let directory = empty_folder();
    let home = directory.path();
    let (variable, below) = match env::consts::OS {
        "windows" => ("LOCALAPPDATA", ""),
        "macos" => ("HOME", "Library/Application Support"),
        _ => ("HOME", ".local/state"),
    };
    let usual = home.join(below).join("superedit");
    assert_eq!(state_folder_with(&[(variable, home)]), Ok(usual.clone()));
    assert!(usual.is_dir());
    // The second start finds the folder already there.
    assert_eq!(state_folder_with(&[(variable, home)]), Ok(usual.clone()));
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&usual).unwrap().permissions()) & 0o777, 0o700);

    // A relative path would lead into the folder that we were started in.
    let relative = Path::new("target");
    assert!(state_folder_with(&[(variable, relative)]).unwrap_err().contains("no home folder"));
    let occupied = home.join("file");
    fs::write(&occupied, "").unwrap();
    assert!(state_folder_with(&[(variable, &occupied)]).unwrap_err().contains("cannot be created"));

    if cfg!(target_os = "linux") {
        let chosen = empty_folder();
        let both = |chosen| state_folder_with(&[("HOME", home), ("XDG_STATE_HOME", chosen)]);
        assert_eq!(both(chosen.path()), Ok(chosen.path().join("superedit")));
        assert_eq!(both(relative), Ok(usual));
    }
}

#[test]
fn a_place_must_be_at_the_end_and_counts_from_one() {
    let point = |line, utf16| Some(text::Point { line, utf16 });
    for (name, path, at) in [
        (r"C:\a.rs:12", r"C:\a.rs", point(11, 0)),
        ("a:2:5", "a", point(1, 4)),
        ("a:1:0", "a", point(0, 0)),
        ("a:99999999999999", "a", point(u32::MAX - 1, 0)),
        ("a:12:b:3", "a:12:b", point(2, 0)),
        ("a:3:4 tail", "a:3:4 tail", None),
        ("a:", "a:", None),
        ("a:2:", "a", point(1, 0)),
        ("x.c:12:5:", "x.c", point(11, 4)),
        ("a:2::", "a:2::", None),
        (":3", ":3", None),
    ] {
        assert_eq!(protocol::file_place(name, |_| false), (path, at));
    }
}

#[test]
fn opening_a_file_finds_its_working_copy_then_prefers_a_more_specific_recent_folder() {
    let directory = empty_folder();
    let home = ui::real_folder(directory.path());
    let project = home.join("project");
    let inner = project.join("src");
    let parent = inner.join("child");
    fs::create_dir_all(&parent).unwrap();
    fs::write(project.join(".git"), "worktree").unwrap();
    let path = parent.join("name");
    let open = |file: &Path| superedit::window_to_open(file, home.clone()).unwrap().unwrap();
    let options = open(&path.with_file_name("name:4:7"));
    assert_eq!(options.folder.as_ref(), Some(&project));
    let file = options.file.unwrap();
    assert_eq!(Path::new(&file.path), path);
    assert_eq!(file.point, Some(text::Point { line: 3, utf16: 6 }));
    assert!(!path.exists());
    fs::write(&path, "disk").unwrap();
    let upper = parent.join("NAME");
    if upper.exists() {
        assert_eq!(Path::new(&open(&upper).file.unwrap().path), path);
    }
    fs::create_dir(inner.join(".git")).unwrap();
    assert_eq!(open(&path).folder.as_ref(), Some(&inner));
    let recent = serde_json::json!([{"path":home},{"path":parent},{"path":inner}]);
    fs::write(home.join("folders.json"), recent.to_string()).unwrap();
    assert_eq!(open(&path).folder.as_ref(), Some(&parent));
    assert!(superedit::window_to_open(&parent.with_file_name("child:1"), home.clone()).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let bad = parent.join(std::ffi::OsStr::from_bytes(b"\xff"));
        assert!(superedit::window_to_open(&bad, home.clone()).is_err());
        let numbered = parent.join("name:4");
        fs::write(&numbered, "").unwrap();
        let file = parent.join("name:4:7");
        let request = open(&file).file.unwrap();
        assert_eq!(Path::new(&request.path), numbered);
        assert_eq!(request.point, Some(text::Point { line: 6, utf16: 0 }));
        fs::write(&file, "").unwrap();
        let chosen = open(&file).file.unwrap();
        assert_eq!(Path::new(&chosen.path), file);
        assert_eq!(chosen.point, None);
        let folder = parent.join("notes:3");
        fs::create_dir(&folder).unwrap();
        let options = open(&folder);
        assert_eq!(options.folder, Some(folder));
        assert!(options.file.is_none());
    }
}

#[cfg(unix)]
#[test]
fn the_folder_is_resolved_but_a_link_keeps_the_name_of_its_tab() {
    let directory = empty_folder();
    let home = ui::real_folder(directory.path());
    let project = home.join("project");
    fs::create_dir_all(project.join(".git")).unwrap();
    fs::write(project.join("file"), "disk").unwrap();
    std::os::unix::fs::symlink("file", project.join("link")).unwrap();
    std::os::unix::fs::symlink(&project, home.join("alias")).unwrap();
    let options = superedit::window_to_open(&home.join("alias/link:5"), home.clone()).unwrap().unwrap();
    assert_eq!(options.folder.as_ref(), Some(&project));
    assert_eq!(Path::new(&options.file.unwrap().path), project.join("link"));
}

#[cfg(windows)]
#[test]
fn a_junction_keeps_its_recent_folder_unless_the_target_is_outside_it() {
    let directory = empty_folder();
    let home = ui::real_folder(directory.path());
    let real = home.join("Real");
    let project = home.join("project");
    let link = project.join("link");
    fs::create_dir_all(real.join(".git")).unwrap();
    fs::create_dir(&project).unwrap();
    fs::write(real.join("a.rs"), "disk").unwrap();
    let status = Command::new("cmd")
        .current_dir(&home)
        .args(["/d", "/c", "mklink", "/J", r"project\link", "Real"])
        .status()
        .unwrap();
    assert!(status.success());

    let recent =
        |folder: &Path| fs::write(home.join("folders.json"), serde_json::json!([{"path":folder}]).to_string()).unwrap();
    let open = |file: &str| superedit::window_to_open(&link.join(file), home.clone()).unwrap().unwrap();
    recent(&link);
    for name in ["a.rs", "new.rs"] {
        let options = open(name);
        assert_eq!(options.folder.as_ref(), Some(&link));
        assert_eq!(Path::new(&options.file.unwrap().path), link.join(name));
    }
    recent(&project);
    let options = open("a.rs");
    assert_eq!(options.folder.as_ref(), Some(&real));
    assert_eq!(Path::new(&options.file.unwrap().path), real.join("a.rs"));
}
