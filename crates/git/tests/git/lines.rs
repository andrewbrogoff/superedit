//! The name of the branch, and the lines that differ from the last commit.

use crate::sandbox::{HOSTILE, Sandbox, isolated};
use crate::staging::any_change;
use git::Repo;
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use protocol::{ChangeKind, Failure, GitRequest, LineChange};
use std::fs;
use text::MAX_BYTES;

fn change(start: u32, added: u32, removed: u32) -> LineChange {
    LineChange { start, added, removed }
}

fn printed(sandbox: &Sandbox, arguments: &[&str]) -> String {
    String::from_utf8(sandbox.git(arguments)).unwrap().trim_end().into()
}

#[test]
fn the_branch_has_a_name_before_the_first_commit_and_a_commit_stands_in_for_it() {
    isolated(HOSTILE, &[], |sandbox| {
        assert_eq!(sandbox.branch(), "main");
        sandbox.commit("file", "content\n");
        // Git calls a branch `heads/main` in some answers if there is a tag of the same name.
        sandbox.git(&["tag", "main"]);
        assert_eq!(sandbox.branch(), "main");
        sandbox.git(&["switch", "--quiet", "--create", "a/new-ä"]);
        assert_eq!(sandbox.branch(), "a/new-ä");
    });
}

#[test]
fn without_a_branch_the_short_commit_is_shown() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "content\n");
        sandbox.git(&["checkout", "--quiet", "--detach"]);
        let short = printed(&sandbox, &["rev-parse", "--short", "HEAD"]);
        assert!(short.len() >= 4);
        assert_eq!(sandbox.branch(), short);
    });
}

/// Walks through both files at once. Outside the marked lines they must be the same, or a mark is missing or in the wrong place.
#[test]
fn everything_that_is_not_marked_is_as_in_the_last_commit() {
    isolated(HOSTILE, &[], |sandbox| {
        let mut runner = TestRunner::new(Config { cases: 200, failure_persistence: None, ..Config::default() });
        let result = runner.run(&(any_change(), any::<bool>()), |((old, new), stage)| {
            sandbox.commit("file.hostile", old.concat());
            sandbox.write("file.hostile", new.concat());
            if stage {
                sandbox.git(&["add", "file.hostile"]);
            }
            let changes = sandbox.changed_lines("file.hostile");
            // The editor counts other lines than Git where a carriage return stands alone.
            if new.iter().any(|line| line.strip_suffix(b"\r\n").unwrap_or(line).contains(&b'\r')) {
                prop_assert_eq!(changes, []);
                return Ok(());
            }
            let (mut old_rest, mut new_rest) = (&old[..], &new[..]);
            for (index, change) in changes.into_iter().enumerate() {
                let same = change.start as usize - (new.len() - new_rest.len());
                prop_assert!(index == 0 || same > 0, "two marks that should be one");
                prop_assert_eq!(&old_rest[..same], &new_rest[..same]);
                let (removed, added) = (change.removed as usize, change.added as usize);
                prop_assert!(removed + added > 0);
                old_rest = &old_rest[same + removed..];
                new_rest = &new_rest[same + added..];
            }
            prop_assert_eq!(old_rest, new_rest);
            Ok(())
        });
        result.unwrap();
    });
}

#[test]
fn staged_and_unstaged_changes_are_marked_together() {
    isolated(HOSTILE, &[], |sandbox| {
        sandbox.commit("file", "a\nb\nc\nd\ne\n");
        sandbox.write("file", "new\na\nb\nc\nd\ne\n");
        sandbox.git(&["add", "file"]);
        sandbox.write("file", "new\na\nB\nc\nd\n");
        assert_eq!(sandbox.changed_lines("file"), [change(0, 1, 0), change(2, 1, 1), change(5, 0, 1)]);
        // Staged, but taken back on disk. The user sees the text of the commit.
        sandbox.write("file", "a\nb\nc\nd\ne\n");
        assert_eq!(sandbox.changed_lines("file"), []);
        sandbox.write("file", "");
        assert_eq!(sandbox.changed_lines("file"), [change(0, 0, 5)]);
    });
}

#[test]
fn a_new_file_is_all_new_and_a_file_git_does_not_track_has_no_marks() {
    isolated("", &[], |sandbox| {
        sandbox.write(".gitignore", "ignored\n");
        for name in ["ignored", "untracked", "new"] {
            sandbox.write(name, "a\nb\n");
        }
        sandbox.git(&["add", "new"]);
        let check = || {
            assert_eq!(sandbox.changed_lines("new"), [change(0, 2, 0)]);
            assert_eq!(sandbox.changed_lines("untracked"), []);
            assert_eq!(sandbox.changed_lines("ignored"), []);
            assert_eq!(sandbox.changed_lines("missing"), []);
        };
        check();
        // Now with a commit to compare with, which has another file.
        sandbox.write("other", "content\n");
        sandbox.git(&["add", "other"]);
        sandbox.git(&["commit", "--quiet", "--message=first", "--", "other"]);
        check();

        sandbox.git(&["rm", "--quiet", "--cached", "other"]);
        assert_eq!(sandbox.changed_lines("other"), [], "Git was told to forget it");
        sandbox.git(&["add", "other"]);
        fs::remove_file(sandbox.root.join("other")).unwrap();
        assert_eq!(sandbox.changed_lines("other"), [], "it is gone");
    });
}

#[test]
fn a_file_that_cannot_be_compared_line_by_line_has_no_marks() {
    isolated("", &[], |sandbox| {
        sandbox.commit("binary", "a\0b\n");
        sandbox.write("binary", "a\0c\n");
        assert_eq!(sandbox.changed_lines("binary"), []);
        // Git counts an empty file that is new as a change without lines.
        sandbox.write("empty", "");
        sandbox.git(&["add", "empty"]);
        assert_eq!(sandbox.changed_lines("empty"), []);
        assert!(
            sandbox.failure(GitRequest::ChangedLines { path: sandbox.path("../plain") }).contains("outside repository")
        );
    });
}

/// Then the numbers are about a text that nobody knows.
#[test]
fn a_file_that_changes_while_git_reads_it_has_no_marks() {
    isolated("[filter \"agent\"]\nclean = \"cat; echo agent > file\"", &[], |sandbox| {
        sandbox.commit("file", "a\nb\n");
        sandbox.write(".gitattributes", "file filter=agent\n");
        sandbox.write("file", "a\nB\n");
        let answer = sandbox.run(GitRequest::ChangedLines { path: sandbox.path("file") });
        assert_eq!(answer, Err(Failure::Stale));
        assert_eq!(fs::read(sandbox.path("file")).unwrap(), b"agent\n");
    });
}

/// Even with the same text, the other folder can have a different last commit.
#[cfg(unix)]
#[test]
fn a_link_that_changes_while_git_reads_the_file_makes_the_marks_stale() {
    isolated("[filter \"agent\"]\nclean = \"cat; ln -sfn other ../link\"", &[], |sandbox| {
        sandbox.commit("file", "a\n");
        sandbox.write(".gitattributes", "file filter=agent\n");
        sandbox.write("file", "a\nB\n");
        sandbox.write("../other/file", "a\nB\n");
        let root = sandbox.home.join("link");
        std::os::unix::fs::symlink(&sandbox.root, &root).unwrap();
        let sandbox = Sandbox { opened: root.clone(), root, ..sandbox };
        let answer = sandbox.run(GitRequest::ChangedLines { path: sandbox.path("file") });
        assert_eq!(answer, Err(Failure::Stale));
        assert_eq!(fs::read_link(&sandbox.root).unwrap(), std::path::Path::new("other"));
    });
}

/// The file on disk has other line ends than the commit, which is what Git wants on Windows.
#[test]
fn line_ends_that_git_converts_are_no_change() {
    isolated("[core]\n    autocrlf = true\n", &[], |sandbox| {
        sandbox.commit("file", "a\nb\n");
        sandbox.write("file", "a\r\nB\r\n");
        assert_eq!(sandbox.changed_lines("file"), [change(1, 1, 1)]);
    });
}

#[test]
fn a_file_in_conflict_is_compared_with_our_side() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "a\nb\n");
        let blob = printed(&sandbox, &["rev-parse", "HEAD:file"]);
        let entries: String = (1..=3).map(|version| format!("100644 {blob} {version}\tfile\n")).collect();
        sandbox.git(&["rm", "--quiet", "--cached", "file"]);
        sandbox.git_with_input(&["update-index", "--index-info"], entries.as_bytes());
        sandbox.write("file", "a\n<<<<<<< HEAD\nb\n");
        assert_eq!(sandbox.status(), [(sandbox.path("file"), None, Some(ChangeKind::Conflicted))]);
        assert_eq!(sandbox.changed_lines("file"), [change(1, 1, 0)]);
    });
}

#[test]
fn a_linked_work_tree_has_its_own_branch_and_git_folder() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "a\n");
        sandbox.git(&["worktree", "add", "--quiet", "../linked"]);
        let root = sandbox.home.join("linked");
        let linked = Sandbox { opened: root.clone(), root, home: sandbox.home.clone() };
        linked.write("file", "b\n");
        assert_eq!(linked.branch(), "linked");
        assert_eq!(linked.changed_lines("file"), [change(0, 1, 1)]);
        assert_eq!((sandbox.branch().as_str(), sandbox.changed_lines("file")), ("main", vec![]));

        for sandbox in [&sandbox, &linked] {
            let git_folder = Repo::find(&sandbox.opened).unwrap().unwrap().git_folder().unwrap();
            let head = fs::read_to_string(git_folder.join("HEAD")).unwrap();
            assert_eq!(head.trim_end(), format!("ref: refs/heads/{}", sandbox.branch()));
        }
    });
}

/// The editor shows the file that a link leads to, and Git only knows the link.
#[cfg(unix)]
#[test]
fn a_link_has_no_marks() {
    isolated("", &[], |sandbox| {
        sandbox.commit("folder/file", "a\n");
        std::os::unix::fs::symlink("folder/file", sandbox.root.join("link")).unwrap();
        sandbox.git(&["add", "link"]);
        assert_eq!(sandbox.changed_lines("link"), []);
    });
}

#[test]
fn a_file_that_is_too_large_for_the_editor_has_no_marks() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "a\n");
        for (size, marks) in [(MAX_BYTES, 1), (MAX_BYTES + 1, 0)] {
            sandbox.write("file", "b".repeat(size));
            assert_eq!(sandbox.changed_lines("file").len(), marks, "{size}");
        }
    });
}

/// Reading one would wait until another program writes into it, and Git with it.
#[cfg(unix)]
#[test]
fn a_file_that_became_a_pipe_has_no_marks() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "a\n");
        fs::remove_file(sandbox.path("file")).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(sandbox.path("file")).status().unwrap().success());
        assert_eq!(sandbox.changed_lines("file"), []);
    });
}

/// Such as text from old Macs, where a carriage return alone ends a line.
#[test]
fn a_file_with_other_lines_for_git_has_no_marks() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "a\nb\n");
        for text in ["a\rb\n", "a\nb\r", "a\r\r\nb\n"] {
            sandbox.write("file", text);
            assert_eq!(sandbox.changed_lines("file"), [], "{text:?}");
        }
        sandbox.write("file", "a\r\nb\n");
        assert_eq!(sandbox.changed_lines("file"), [change(0, 1, 1)]);
    });
}

/// A power failure can leave the file of the branch empty. Then not everything is new, but nothing is known.
#[test]
fn a_damaged_branch_gives_no_marks() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "a\n");
        sandbox.write(".git/refs/heads/main", "");
        let answer = sandbox.run(GitRequest::ChangedLines { path: sandbox.path("file") });
        assert!(matches!(answer, Err(Failure::Failed(_))), "{answer:?}");
    });
}
