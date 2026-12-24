//! Which folder is opened, and where unsaved text is kept.

use std::path::{MAIN_SEPARATOR_STR, Path, PathBuf};
use std::process::Command;
use std::{env, fs};
use superedit::{folder_to_open, state_folder};

/// Tests run in the folder of their crate.
fn crate_folder() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn empty_folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("startup").join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// Compared as text, because paths that differ only in a slash count as equal.
#[test]
fn every_way_to_write_a_folder_gives_the_same_path() {
    let tests = crate_folder().join("tests");
    let with_slash = format!("tests{MAIN_SEPARATOR_STR}");
    for written in ["tests", &with_slash, "./tests/.", "src/../tests", tests.to_str().unwrap()] {
        assert_eq!(folder_to_open(Path::new(written)).unwrap().to_str(), tests.to_str(), "{written}");
    }
    assert_eq!(folder_to_open(Path::new(".")).unwrap().to_str(), crate_folder().to_str());
}

#[cfg(unix)]
#[test]
fn a_link_keeps_its_name_and_what_is_above_it_is_found_on_the_disk() {
    let folder = empty_folder("links").canonicalize().unwrap();
    fs::create_dir_all(folder.join("real/project")).unwrap();
    std::os::unix::fs::symlink("real/project", folder.join("link")).unwrap();
    assert_eq!(folder_to_open(&folder.join("link")), Ok(folder.join("link")));
    assert_eq!(folder_to_open(&folder.join("link/..")), Ok(folder.join("real")));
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
    // The other systems do not let anyone create such a folder.
    #[cfg(target_os = "linux")]
    {
        let folder = empty_folder("names").join(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff"));
        fs::create_dir(&folder).unwrap();
        refuses(&folder, "not valid Unicode");
    }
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
    let home = empty_folder("home");
    let (variable, below) = match env::consts::OS {
        "windows" => ("LOCALAPPDATA", ""),
        "macos" => ("HOME", "Library/Application Support"),
        _ => ("HOME", ".local/state"),
    };
    let usual = home.join(below).join("superedit");
    assert_eq!(state_folder_with(&[(variable, &home)]), Ok(usual.clone()));
    assert!(usual.is_dir());
    // The second start finds the folder already there.
    assert_eq!(state_folder_with(&[(variable, &home)]), Ok(usual.clone()));
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&usual).unwrap().permissions()) & 0o777, 0o700);

    // A relative path would lead into the folder that we were started in.
    let relative = Path::new("target");
    assert!(state_folder_with(&[(variable, relative)]).unwrap_err().contains("no home folder"));
    let occupied = home.join("file");
    fs::write(&occupied, "").unwrap();
    assert!(state_folder_with(&[(variable, &occupied)]).unwrap_err().contains("cannot be created"));

    if cfg!(target_os = "linux") {
        let chosen = empty_folder("chosen");
        let both = |chosen| state_folder_with(&[("HOME", &home), ("XDG_STATE_HOME", chosen)]);
        assert_eq!(both(&chosen), Ok(chosen.join("superedit")));
        assert_eq!(both(relative), Ok(usual));
    }
}
