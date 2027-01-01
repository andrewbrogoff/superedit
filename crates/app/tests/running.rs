//! A first command and one sent to an open window must agree on the file even when the caller used a symbolic link.

#![cfg(unix)]

#[path = "../../ui/tests/shared/inbox.rs"]
mod inbox;

use inbox::{listening, requests};
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;
use ui::running::OpenFile;

#[test]
fn the_first_and_next_command_use_the_same_link_as_the_tree() {
    let (_home, state, inbox, _lock) = listening("directory-link");
    let project = ui::real_folder(&state);
    fs::create_dir(project.join("src")).unwrap();
    fs::write(project.join("src/file"), "original").unwrap();
    std::os::unix::fs::symlink("src", project.join("link")).unwrap();
    fs::create_dir(project.join(".git")).unwrap();
    fs::create_dir(project.join("cfg")).unwrap();
    std::os::unix::fs::symlink("../src/file", project.join("cfg/current")).unwrap();
    fs::write(inbox.join("folder"), project.to_str().unwrap()).unwrap();
    for name in ["link/file", "cfg/current", "link/new"] {
        let file = project.join(name);
        let first = superedit::window_to_open(&file, state.join("fresh")).unwrap().unwrap();
        assert_eq!(first.folder.as_ref(), Some(&project));
        let next = requested_path(&state, &inbox, &file);
        assert_eq!(next, file);
        assert_eq!(Path::new(&first.file.unwrap().path), next);
    }
}

fn requested_path(state: &Path, inbox: &Path, file: &Path) -> PathBuf {
    thread::scope(|scope| {
        let sender = scope.spawn(|| superedit::window_to_open(file, state.to_owned()).unwrap().is_none());
        let sent = loop {
            if let Some(path) = requests(inbox).next() {
                let file: OpenFile = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                inbox::accept(&path).unwrap();
                break file;
            }
            assert!(!sender.is_finished());
            thread::sleep(Duration::from_millis(2));
        };
        assert!(sender.join().unwrap());
        PathBuf::from(sent.path)
    })
}

#[test]
fn a_link_out_of_the_project_opens_with_its_target() {
    let (_home, state, inbox, lock) = listening("file-link");
    let home = ui::real_folder(&state);
    let source = home.join("cfg/git");
    let target = home.join("dotfiles/git/config");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::create_dir(home.join("dotfiles/.git")).unwrap();
    fs::write(&target, "one\ntwo").unwrap();
    std::os::unix::fs::symlink("../../dotfiles/git/config", source.join("config")).unwrap();
    fs::write(inbox.join("folder"), source.to_str().unwrap()).unwrap();
    let open = || {
        let options = superedit::window_to_open(&source.join("config:2"), state.clone()).unwrap().unwrap();
        assert_eq!(options.folder, Some(home.join("dotfiles")));
        let file = options.file.unwrap();
        assert_eq!(Path::new(&file.path), target);
        assert_eq!(file.point.unwrap().line, 1);
    };
    open();
    fs::write(inbox.join("folder"), home.join("dotfiles").to_str().unwrap()).unwrap();
    assert_eq!(requested_path(&state, &inbox, &source.join("config:2")), target);
    drop(lock);
    open();
}
