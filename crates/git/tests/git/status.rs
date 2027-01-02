//! Finding the repository, listing what changed, and which files belong to it.

use crate::sandbox::{Sandbox, isolated};
use git::Repo;
use protocol::{ChangeKind, Failure, GitRequest, Side, Stamp};
use std::fs;
use std::time::SystemTime;

#[test]
fn a_repository_is_found_from_any_folder_in_it() {
    isolated("", &[], |sandbox| {
        sandbox.write("deep/er/file", "content\n");
        let sandbox = Sandbox { opened: sandbox.root.join("deep/er"), ..sandbox };
        assert_eq!(sandbox.status(), [(sandbox.path("deep/er/file"), None, Some(ChangeKind::Untracked))]);
        sandbox.apply_file("deep/er/file", Side::Unstaged);
        assert_eq!(sandbox.staged("deep/er/file"), b"content\n");
    });
}

#[test]
fn an_agent_gets_the_working_copy_of_source_that_git_includes() {
    isolated("", &[], |sandbox| {
        sandbox.write(".gitignore", "*.tmp\n");
        sandbox.write("src/example.tmp", "");
        sandbox.write("src/example.rs", "");
        let repo = Repo::find(&sandbox.root.join("src")).unwrap().unwrap();
        let copy = |name: &str| repo.source_copy(&sandbox.root.join(name));
        assert_eq!(copy("src/example.tmp"), Ok(None));
        let [root, git] = copy("src/example.rs").unwrap().unwrap();
        assert_eq!(root, sandbox.root);
        assert_eq!(git.canonicalize().unwrap(), root.join(".git").canonicalize().unwrap());
        assert_eq!(repo.source_copy(&sandbox.home.join("other")), Err(Failure::Stale));
    });
}

#[test]
fn a_folder_without_a_repository_is_not_a_failure_but_a_broken_repository_is() {
    // The language matters only where Git's German messages are installed. Elsewhere Git speaks English anyway.
    isolated("", &[("LC_ALL", "en_US.UTF-8"), ("LANGUAGE", "de")], |sandbox| {
        assert!(Repo::find(&sandbox.home).unwrap().is_none());
        assert!(matches!(Repo::find(&sandbox.home.join("missing")), Err(Failure::Failed(_))));
        fs::create_dir(sandbox.home.join("broken")).unwrap();
        fs::write(sandbox.home.join("broken/.git"), "gitdir: /gone").unwrap();
        assert!(matches!(Repo::find(&sandbox.home.join("broken")), Err(Failure::Failed(_))));
    });
}

#[test]
fn a_missing_git_program_is_explained() {
    isolated("", &[("PATH", "/nowhere")], |sandbox| {
        let reason = sandbox.failure(GitRequest::Status);
        assert!(reason.contains("not installed") && reason.contains("https://git-scm.com/"), "{reason}");
    });
}

/// The program that started the editor may have been started by Git, which tells it about another repository.
#[test]
fn variables_for_another_repository_are_ignored() {
    let elsewhere = ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY"];
    let mut environment: Vec<_> = elsewhere.iter().map(|name| (*name, "/elsewhere")).collect();
    environment.extend([("GIT_GLOB_PATHSPECS", "1"), ("GIT_ICASE_PATHSPECS", "1"), ("GIT_DIFF_OPTS", "--unified=0")]);
    isolated("", &environment, |sandbox| {
        sandbox.commit("file", "a\nb\nc\n");
        sandbox.write("file", "a\nB\nc\n");
        assert_eq!(sandbox.diff("file", Side::Unstaged).1[0].lines.len(), 4);
        sandbox.apply_hunks("file", Side::Unstaged, &[0]);
        assert_eq!(sandbox.staged("file"), b"a\nB\nc\n");
    });
}

#[test]
fn every_kind_of_conflict_is_reported_and_staging_the_file_ends_it() {
    isolated("", &[], |sandbox| {
        let blob = String::from_utf8(sandbox.git_with_input(&["hash-object", "-w", "--stdin"], b"text\n")).unwrap();
        sandbox.commit("other", "text\n");
        // Git keeps up to three versions of a file in conflict: 1 is the common one, 2 is ours and 3 is theirs.
        for versions in ["1", "2", "3", "12", "13", "23", "123"] {
            sandbox.write("file", "text\n");
            let entries: String =
                versions.chars().map(|version| format!("100644 {} {version}\tfile\n", blob.trim())).collect();
            sandbox.git_with_input(&["update-index", "--index-info"], entries.as_bytes());
            assert_eq!(sandbox.status(), [(sandbox.path("file"), None, Some(ChangeKind::Conflicted))], "{versions}");
            assert_eq!(sandbox.diff("file", Side::Unstaged).1, []);
            assert_eq!(sandbox.diff("file", Side::Staged).1, []);
            // As when the user solves it.
            sandbox.write("file", "solved\n");
            assert_eq!(sandbox.diff("file", Side::Unstaged).1, [], "{versions}");

            sandbox.apply_file("file", Side::Unstaged);
            assert_eq!(sandbox.status(), [(sandbox.path("file"), Some(ChangeKind::Added), None)]);
            sandbox.apply_file("file", Side::Staged);
        }
    });
}

/// It stays in the folder, so it is a new file at the same time.
#[test]
fn a_file_that_git_was_told_to_forget_is_on_both_sides() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file name", "content\n");
        sandbox.git(&["rm", "--quiet", "--cached", "file name"]);
        let gone = (sandbox.path("file name"), Some(ChangeKind::Deleted), None);
        assert_eq!(sandbox.status(), [gone, (sandbox.path("file name"), None, Some(ChangeKind::Untracked))]);
        for side in [Side::Staged, Side::Unstaged] {
            assert_eq!(sandbox.diff("file name", side).1[0].lines[0].text, "content");
        }
        sandbox.apply_hunks("file name", Side::Unstaged, &[0]);
        assert_eq!(sandbox.status(), []);
    });
}

#[test]
fn a_file_outside_the_repository_is_refused() {
    isolated("", &[], |sandbox| {
        let path = sandbox.path("../plain");
        assert!(sandbox.failure(GitRequest::Diff { path, side: Side::Unstaged }).contains("outside repository"));
        assert!(sandbox.apply_files(&["../plain"], Side::Unstaged)[0].1.contains("outside repository"));
    });
}

/// Such a name is listed with replacement marks, and another file may really be called that.
#[test]
fn a_name_that_is_not_unicode_is_listed_and_never_mistaken_for_another() {
    isolated("", &[], |sandbox| {
        let shown = "file\u{FFFD}";
        sandbox.write(shown, "another file\n");
        sandbox.write(".git/info/exclude", shown);
        // Most systems refuse to make a file with this name, but Git can have it from elsewhere.
        let blob = String::from_utf8(sandbox.git_with_input(&["hash-object", "-w", "--stdin"], b"text\n")).unwrap();
        let entry = [format!("100644 {}\tfile", blob.trim()).as_bytes(), b"\xff\0"].concat();
        sandbox.git_with_input(&["update-index", "-z", "--index-info"], &entry);
        let status = [(sandbox.path(shown), Some(ChangeKind::Added), Some(ChangeKind::Deleted))];
        assert_eq!(sandbox.status(), status);

        let path = sandbox.path(shown);
        for side in [Side::Unstaged, Side::Staged] {
            for request in [
                GitRequest::Diff { path: path.clone(), side },
                GitRequest::ApplyLines {
                    path: path.clone(),
                    side,
                    diff: Stamp::of(b""),
                    old: [0].into(),
                    new: [0].into(),
                },
                GitRequest::ApplyFile { path: path.clone(), side, diff: Stamp::of(b"") },
            ] {
                let refused = matches!(sandbox.run(request), Err(Failure::Unsupported(why)) if why.contains("Unicode"));
                assert!(refused);
            }
            let left = sandbox.apply_files(&[shown], side);
            assert!(left[0].1.contains("Unicode"), "{left:?}");
        }
        assert_eq!(sandbox.status(), status);
    });
}

#[test]
fn looking_at_changes_leaves_the_repository_alone() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "content\n");
        let index = || fs::read(sandbox.root.join(".git/index")).unwrap();
        let before = index();
        // Git would note the new time, and lock out a commit in the user's terminal for that moment.
        fs::File::options()
            .write(true)
            .open(sandbox.root.join("file"))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
        assert_eq!(sandbox.status(), []);
        assert_eq!(sandbox.diff("file", Side::Unstaged).1, []);
        assert!(index() == before);
    });
}

/// Windows has no such names.
#[cfg(unix)]
#[test]
fn a_folder_whose_name_ends_in_a_new_line_is_not_mistaken_for_another() {
    isolated("", &[], |sandbox| {
        let root = sandbox.home.join("work\n");
        fs::create_dir(&root).unwrap();
        let sandbox = Sandbox { opened: root.clone(), root, ..sandbox };
        sandbox.git(&["init", "--quiet"]);
        sandbox.write("file", "content\n");
        assert_eq!(sandbox.status(), [(sandbox.path("file"), None, Some(ChangeKind::Untracked))]);
    });
}

#[cfg(unix)]
mod links {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_folder_opened_through_a_link_keeps_the_paths_the_user_knows() {
        isolated("", &[], |sandbox| {
            sandbox.write("folder/file", "content\n");
            symlink(&sandbox.root, sandbox.home.join("link")).unwrap();
            let root = sandbox.home.join("link");
            let sandbox = Sandbox { opened: root.join("folder"), root, ..sandbox };
            assert_eq!(sandbox.status(), [(sandbox.path("folder/file"), None, Some(ChangeKind::Untracked))]);
            sandbox.apply_file("folder/file", Side::Unstaged);
            assert_eq!(sandbox.diff("folder/file", Side::Staged).1.len(), 1);
        });
    }

    #[test]
    fn a_link_into_the_repository_gives_the_real_paths() {
        isolated("", &[], |sandbox| {
            sandbox.write("folder/file", "content\n");
            symlink(sandbox.root.join("folder"), sandbox.home.join("link")).unwrap();
            let real = fs::canonicalize(&sandbox.root).unwrap();
            let sandbox = Sandbox { opened: sandbox.home.join("link"), root: real, ..sandbox };
            assert_eq!(sandbox.status(), [(sandbox.path("folder/file"), None, Some(ChangeKind::Untracked))]);
        });
    }

    #[test]
    fn a_link_is_staged_as_a_link_and_files_behind_it_are_refused() {
        isolated("", &[], |sandbox| {
            sandbox.commit("folder/file", "content\n");
            sandbox.write("folder/file", "new\n");
            symlink("folder", sandbox.root.join("link")).unwrap();
            let request = GitRequest::Diff { path: sandbox.path("link/file"), side: Side::Unstaged };
            assert!(sandbox.failure(request).contains("link"));
            // Git has no file of that name.
            sandbox.apply_files(&["link/file"], Side::Unstaged);
            assert_eq!(sandbox.git(&["ls-files"]), b"folder/file\n");
            // The user sees where it leads, and not what is there.
            let lines = &sandbox.diff("link", Side::Unstaged).1[0].lines;
            assert_eq!((lines[0].text.as_str(), lines.len()), ("folder", 1));
            sandbox.apply_file("link", Side::Unstaged);
            assert_eq!(sandbox.staged("link"), b"folder");
            // A link to another place is a changed line, and is staged like one.
            fs::remove_file(sandbox.root.join("link")).unwrap();
            symlink("elsewhere", sandbox.root.join("link")).unwrap();
            sandbox.apply_hunks("link", Side::Unstaged, &[0]);
            assert_eq!(sandbox.staged("link"), b"elsewhere");
        });
    }

    #[test]
    fn a_folder_replaced_by_a_link_still_shows_its_deleted_files() {
        isolated("", &[], |sandbox| {
            sandbox.commit("folder/file", "content\n");
            fs::remove_dir_all(sandbox.root.join("folder")).unwrap();
            symlink("/", sandbox.root.join("folder")).unwrap();
            assert_eq!(sandbox.diff("folder/file", Side::Unstaged).1.len(), 1);
            sandbox.apply_file("folder/file", Side::Unstaged);
            assert_eq!(sandbox.git(&["ls-files"]), b"");
            sandbox.apply_file("folder", Side::Unstaged);
            let staged = [("folder", ChangeKind::Added), ("folder/file", ChangeKind::Deleted)];
            assert_eq!(sandbox.status(), staged.map(|(name, kind)| (sandbox.path(name), Some(kind), None)));
        });
    }
}

/// Git names the folder that the link leads to, and with replacement marks that would be the name of the other one.
/// Only Linux allows such a name.
#[cfg(target_os = "linux")]
#[test]
fn a_repository_whose_name_is_not_unicode_is_never_mistaken_for_another() {
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    isolated("", &[], |sandbox| {
        for name in [b"repo\xff".as_slice(), "repo\u{FFFD}".as_bytes()] {
            let folder = sandbox.home.join(std::ffi::OsStr::from_bytes(name));
            sandbox.git(&["init", "--quiet", "new"]);
            fs::rename(sandbox.root.join("new"), folder).unwrap();
        }
        symlink(std::ffi::OsStr::from_bytes(b"repo\xff"), sandbox.home.join("link")).unwrap();
        assert!(matches!(Repo::find(&sandbox.home.join("link")), Err(Failure::Unsupported(_))));
    });
}
