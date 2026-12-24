//! Staging and unstaging: random changes and choices compared with `git add --patch`, then each known trap.

use crate::sandbox::{HOSTILE, Sandbox, isolated};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use protocol::{ChangeKind, Failure, GitRequest, Hunk, HunkLine, LineKind, Side};

/// A file as a list of lines with their ends.
type Lines = Vec<Vec<u8>>;

fn any_line() -> impl Strategy<Value = Vec<u8>> {
    let special = prop::sample::select(vec![
        &b" "[..],
        b"trailing space ",
        b"\ttab",
        b"windows line\r",
        b"not unicode \xff\xfe",
        b"-- looks like a header",
        b"@@ -1,2 +1,2 @@",
        b"diff --git a/x b/x",
    ]);
    prop_oneof![
        4 => prop::sample::select(vec![&b"a"[..], b"b", b"}", b""]),
        1 => special,
    ]
    .prop_map(|line| [line, b"\n"].concat())
}

/// A file before and after a few changes, either of them perhaps without a final line end.
/// The file repeats a block, so that a hunk put in a slightly wrong place still fits there, and only the result is wrong.
fn any_change() -> impl Strategy<Value = (Lines, Lines)> {
    let edit = (any::<prop::sample::Index>(), 0..3_usize, prop::collection::vec(any_line(), 0..4));
    let lines =
        (prop::collection::vec(any_line(), 0..4), 1..40_usize).prop_map(|(block, times)| vec![block; times].concat());
    let edits = prop::collection::vec(edit, 1..5);
    let (cut_old, cut_new, swap) = (any::<bool>(), any::<bool>(), any::<bool>());
    (lines, edits, cut_old, cut_new, swap).prop_map(|(old, edits, cut_old, cut_new, swap)| {
        let mut new = old.clone();
        for (position, removed, added) in edits {
            let start = position.index(new.len() + 1);
            let end = new.len().min(start + removed);
            new.splice(start..end, added);
        }
        let (old, new) = (end_without_newline(old, cut_old), end_without_newline(new, cut_new));
        // Only a hunk that adds lines and removes none can fit in a wrong place. This gives both directions their share.
        if swap { (new, old) } else { (old, new) }
    })
}

fn end_without_newline(mut lines: Lines, cut: bool) -> Lines {
    if cut && let Some(last) = lines.last_mut() {
        last.pop();
    }
    // Without its line end, an empty last line is nothing.
    lines.retain(|line| !line.is_empty());
    lines
}

/// What Git itself stages if the user answers its questions with these choices.
fn git_add_patch(sandbox: &Sandbox, old: &[u8], new: &[u8], choices: &[bool]) -> Vec<u8> {
    sandbox.write("reference", old);
    sandbox.git(&["add", "reference"]);
    sandbox.write("reference", new);
    let answers: String = choices.iter().map(|chosen| if *chosen { "y\n" } else { "n\n" }).collect();
    sandbox.git_with_input(&["add", "--patch", "reference"], answers.as_bytes());
    sandbox.staged("reference")
}

/// Changes a file the way the shown hunks say, and checks that they fit.
fn follow_hunks(old: &Lines, hunks: &[Hunk]) -> String {
    let old: Vec<_> = old.iter().map(|line| String::from_utf8_lossy(line)).collect();
    let mut next = 0;
    let mut new = Vec::new();
    for hunk in hunks {
        new.extend(old[next..hunk.old_start as usize].iter().map(ToString::to_string));
        next = hunk.old_start as usize;
        assert_eq!(new.len(), hunk.new_start as usize);
        for (position, line) in hunk.lines.iter().enumerate() {
            if line.text.starts_with('\\') {
                continue;
            }
            let ends = hunk.lines.get(position + 1).is_none_or(|line| !line.text.starts_with('\\'));
            let text = format!("{}{}", line.text, if ends { "\n" } else { "" });
            if line.kind != LineKind::Added {
                assert_eq!(old[next], text);
                next += 1;
            }
            if line.kind != LineKind::Removed {
                new.push(text);
            }
        }
    }
    new.extend(old[next..].iter().map(ToString::to_string));
    new.concat()
}

fn random_choices_match_git(sandbox: &Sandbox, side: Side) {
    let mut runner = TestRunner::new(Config { cases: 200, failure_persistence: None, ..Config::default() });
    let input = (any_change(), prop::collection::vec(any::<bool>(), 20));
    let result = runner.run(&input, |((old, new), choices)| {
        let (before, after) = (old.concat(), new.concat());
        sandbox.commit("file.hostile", &before);
        sandbox.write("file.hostile", &after);
        if side == Side::Staged {
            sandbox.git(&["add", "file.hostile"]);
        }

        let (_, hunks) = sandbox.diff("file.hostile", side);
        prop_assert_eq!(follow_hunks(&old, &hunks), String::from_utf8_lossy(&after));

        let choices = &choices[..hunks.len()];
        let chosen: Vec<usize> = (0..hunks.len()).filter(|hunk| choices[*hunk]).collect();
        sandbox.apply_hunks("file.hostile", side, &chosen);
        // Unstaging is staging the way back.
        let expected = match side {
            Side::Unstaged => git_add_patch(sandbox, &before, &after, choices),
            Side::Staged => git_add_patch(sandbox, &after, &before, choices),
        };
        prop_assert_eq!(sandbox.staged("file.hostile"), expected);
        prop_assert_eq!(std::fs::read(sandbox.root.join("file.hostile")).unwrap(), after);
        Ok(())
    });
    result.unwrap();
}

#[test]
fn staging_random_hunks_does_what_git_does() {
    isolated(HOSTILE, &[], |sandbox| random_choices_match_git(&sandbox, Side::Unstaged));
}

#[test]
fn unstaging_random_hunks_does_what_git_does() {
    isolated(HOSTILE, &[], |sandbox| random_choices_match_git(&sandbox, Side::Staged));
}

/// One letter for each line.
fn letters(text: &str) -> String {
    text.chars().map(|letter| format!("{letter}\n")).collect()
}

#[test]
fn a_hunk_in_a_repeated_block_lands_in_the_right_copy() {
    isolated("", &[], |sandbox| {
        // Moves only the second of two hunks from `before` to `after`, once by staging and once by unstaging.
        let second_hunk_alone = |before: &str, after: &str, expected: &str| {
            sandbox.commit("file", before);
            sandbox.write("file", after);
            sandbox.apply_hunks("file", Side::Unstaged, &[1]);
            assert_eq!(sandbox.staged("file"), expected.as_bytes());

            sandbox.commit("file", after);
            sandbox.write("file", before);
            sandbox.apply_file("file", Side::Unstaged);
            sandbox.apply_hunks("file", Side::Staged, &[1]);
            assert_eq!(sandbox.staged("file"), expected.as_bytes());
        };

        // The first hunk covers one whole block and adds another. So if it is left out, but still counted in some way,
        // the second hunk lands exactly one block off.
        let block = letters("{abcdefg}");
        let first = [letters("123456789"), block.replace("e\n", "E\n")].concat();
        let second = block.replace("d\n", "d\nnew\n");
        let file = |start: &str, middle: &str| [start, &block.repeat(2), middle, &block.repeat(2)].concat();
        second_hunk_alone(&file(&block, &block), &file(&first, &second), &file(&block, &second));

        // With one line repeated, even a mistake of a single line shows.
        let file = |start: &str, middle: &str| [start, &letters("aaaaaaaaaa"), middle, &letters("aaaaaaaaaa")].concat();
        second_hunk_alone(&file("", ""), &file("first\n", "second\n"), &file("", "second\n"));
    });
}

#[test]
fn unstaging_works_when_git_divides_the_way_back_differently() {
    isolated("", &[], |sandbox| {
        // Git shows one hunk for this change, and two for the way back.
        let (old, new) = (letters("cacabcccbbbb"), letters("cbcaabcccbba"));
        sandbox.commit("file", &old);
        sandbox.write("file", &new);
        assert_eq!(sandbox.diff("file", Side::Unstaged).1.len(), 1);
        sandbox.apply_file("file", Side::Unstaged);
        assert_eq!(sandbox.diff("file", Side::Staged).1.len(), 2);

        sandbox.apply_hunks("file", Side::Staged, &[1]);
        assert_eq!(sandbox.staged("file"), letters("cbcaabcccbbbb").as_bytes());
    });
}

#[test]
fn a_diff_shows_removed_lines_before_added_ones_on_both_sides() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "same\r\n-old\nend");
        sandbox.write("file", "same\r\n+new\nend\n");
        let line = |kind, text: &str| HunkLine { kind, text: text.into() };
        let expected = vec![Hunk {
            old_start: 0,
            new_start: 0,
            lines: vec![
                line(LineKind::Context, "same\r"),
                line(LineKind::Removed, "-old"),
                line(LineKind::Removed, "end"),
                line(LineKind::Removed, "\\ No newline at end of file"),
                line(LineKind::Added, "+new"),
                line(LineKind::Added, "end"),
            ],
        }];
        assert_eq!(sandbox.diff("file", Side::Unstaged).1, expected);
        sandbox.apply_file("file", Side::Unstaged);
        assert_eq!(sandbox.diff("file", Side::Staged).1, expected);
    });
}

#[test]
fn line_ends_that_git_converts_stay_converted() {
    isolated("[core]\nautocrlf = true\nsafecrlf = false", &[], |sandbox| {
        let old = letters("abcdefghijklmnop");
        let new = old.replace("b\n", "B\n").replace("o\n", "O\n");
        sandbox.commit("file", &old);
        // The file in the folder has Windows line ends, and what Git keeps does not.
        sandbox.write("file", new.replace('\n', "\r\n"));
        sandbox.apply_hunks("file", Side::Unstaged, &[1]);
        assert_eq!(sandbox.staged("file"), old.replace("o\n", "O\n").as_bytes());
        sandbox.apply_hunks("file", Side::Staged, &[0]);
        assert_eq!(sandbox.staged("file"), old.as_bytes());
    });
}

#[test]
fn unusual_names_mean_only_themselves() {
    isolated(HOSTILE, &[], |sandbox| {
        let mut names = vec!["-n", "[ab]", "with space", "é 😀", "folder/- [x]/file"];
        if cfg!(unix) {
            names.extend(["*", ":(top)a", "\"quoted\"\ttab\nnew line", "back\\slash"]);
        }
        let old = letters("abcdefghijklmnop");
        let new = old.replace("b\n", "B\n").replace("o\n", "O\n");
        // "[ab]" and "*" would also mean this file, if they were read as patterns.
        sandbox.commit("a", &old);
        for name in &names {
            sandbox.commit(name, &old);
        }
        sandbox.write("a", &new);
        sandbox.apply_file("a", Side::Unstaged);
        sandbox.write("a", "new\n");
        let others = sandbox.status();
        assert_eq!(others, [(sandbox.path("a"), Some(ChangeKind::Modified), Some(ChangeKind::Modified))]);

        for name in names {
            let status = |staged, unstaged| {
                let mut expected = others.clone();
                expected.push((sandbox.path(name), staged, unstaged));
                expected.sort_by_key(|file| file.0.clone());
                let mut status = sandbox.status();
                status.sort_by_key(|file| file.0.clone());
                assert_eq!(status, expected, "{name}");
            };
            let modified = Some(ChangeKind::Modified);
            sandbox.write(name, &new);
            status(None, modified);
            sandbox.apply_hunks(name, Side::Unstaged, &[0]);
            status(modified, modified);
            sandbox.apply_file(name, Side::Unstaged);
            status(modified, None);
            sandbox.apply_hunks(name, Side::Staged, &[0]);
            status(modified, modified);
            sandbox.apply_file(name, Side::Staged);
            status(None, modified);
            sandbox.write(name, &old);
        }
    });
}

#[test]
fn a_changed_file_mode_moves_only_with_the_whole_file() {
    isolated("[core]\nfileMode = true", &[], |sandbox| {
        let mode = || sandbox.git(&["ls-files", "--stage", "file"])[..6].to_vec();
        sandbox.commit("file", "old\n");
        sandbox.write("file", "new\n");
        sandbox.git(&["add", "file"]);
        sandbox.git(&["update-index", "--chmod=+x", "file"]);

        sandbox.apply_hunks("file", Side::Staged, &[0]);
        assert_eq!((mode(), sandbox.staged("file")), (b"100755".to_vec(), b"old\n".to_vec()));
        // Git ignores file modes on Windows, so there the file in the folder never differs.
        sandbox.apply_hunks("file", Side::Unstaged, &[0]);
        assert_eq!((mode(), sandbox.staged("file")), (b"100755".to_vec(), b"new\n".to_vec()));
        sandbox.apply_file("file", Side::Staged);
        assert_eq!((mode(), sandbox.staged("file")), (b"100644".to_vec(), b"old\n".to_vec()));

        // A change of the mode alone has no hunks.
        sandbox.git(&["checkout", "--quiet", "file"]);
        sandbox.git(&["update-index", "--chmod=+x", "file"]);
        assert_eq!(sandbox.diff("file", Side::Staged).1, []);
    });
}

#[test]
fn new_deleted_and_renamed_files_can_be_moved_both_ways() {
    isolated(HOSTILE, &[], |sandbox| {
        let deleted = |staged, unstaged| (sandbox.path("before"), staged, unstaged);
        let new = |staged, unstaged| (sandbox.path("later"), staged, unstaged);
        // Git would call this a rename.
        sandbox.commit("before", "content\n");
        std::fs::rename(sandbox.root.join("before"), sandbox.root.join("later")).unwrap();
        let start = [deleted(None, Some(ChangeKind::Deleted)), new(None, Some(ChangeKind::Untracked))];
        assert_eq!(sandbox.status(), start);

        // The deletion alone, first as a hunk and then as a whole file.
        let half = [deleted(Some(ChangeKind::Deleted), None), new(None, Some(ChangeKind::Untracked))];
        sandbox.apply_hunks("before", Side::Unstaged, &[0]);
        assert_eq!(sandbox.status(), half);
        sandbox.apply_hunks("before", Side::Staged, &[0]);
        assert_eq!(sandbox.status(), start);
        sandbox.apply_file("before", Side::Unstaged);
        assert_eq!(sandbox.status(), half);

        // Git has no diff for a file it does not follow yet.
        assert_eq!(sandbox.diff("later", Side::Unstaged).1, []);
        sandbox.apply_file("later", Side::Unstaged);
        assert_eq!(sandbox.status(), [deleted(Some(ChangeKind::Deleted), None), new(Some(ChangeKind::Added), None)]);
        // Choosing nothing does nothing.
        sandbox.apply_hunks("later", Side::Staged, &[]);
        assert_eq!(sandbox.staged("later"), b"content\n");
        sandbox.apply_hunks("later", Side::Staged, &[0]);
        assert_eq!(sandbox.status(), half);
        sandbox.apply_file("before", Side::Staged);
        assert_eq!(sandbox.status(), start);
    });
}

#[test]
fn a_file_and_the_folder_that_took_its_place_are_staged_separately() {
    isolated("", &[], |sandbox| {
        let deleted = |staged, unstaged| (sandbox.path("name"), staged, unstaged);
        let child = |staged, unstaged| (sandbox.path("name/child"), staged, unstaged);
        sandbox.commit("name", "content\n");
        std::fs::remove_file(sandbox.root.join("name")).unwrap();
        sandbox.write("name/child", "content\n");

        sandbox.apply_file("name", Side::Unstaged);
        let half = [deleted(Some(ChangeKind::Deleted), None), child(None, Some(ChangeKind::Untracked))];
        assert_eq!(sandbox.status(), half);
        sandbox.apply_file("name", Side::Staged);
        // Git cannot keep both names at once, so staging the new file stages the deletion too.
        sandbox.apply_file("name/child", Side::Unstaged);
        let both = [deleted(Some(ChangeKind::Deleted), None), child(Some(ChangeKind::Added), None)];
        assert_eq!(sandbox.status(), both);
    });
}

#[test]
fn a_new_file_marked_to_be_added_later_is_staged_by_hunk() {
    isolated("", &[], |sandbox| {
        sandbox.write("file", "content\n");
        sandbox.git(&["add", "--intent-to-add", "file"]);
        assert_eq!(sandbox.status(), [(sandbox.path("file"), None, Some(ChangeKind::Added))]);
        sandbox.apply_hunks("file", Side::Unstaged, &[0]);
        assert_eq!(sandbox.status(), [(sandbox.path("file"), Some(ChangeKind::Added), None)]);
    });
}

#[test]
fn a_binary_file_has_no_hunks_and_moves_as_a_whole() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", b"\0old\n");
        sandbox.write("file", b"\0new\n");
        assert_eq!(sandbox.diff("file", Side::Unstaged).1, []);
        sandbox.apply_file("file", Side::Unstaged);
        assert_eq!(sandbox.staged("file"), b"\0new\n");
        assert_eq!(sandbox.diff("file", Side::Staged).1, []);
        sandbox.apply_file("file", Side::Staged);
        assert_eq!(sandbox.staged("file"), b"\0old\n");
    });
}

#[test]
fn a_file_that_became_a_link_has_no_hunks_and_moves_as_a_whole() {
    isolated("", &[], |sandbox| {
        for old in ["text\n", ""] {
            sandbox.commit("file", old);
            // Put the link into the staged files directly, because Windows needs special rights to make one in a folder.
            let target =
                String::from_utf8(sandbox.git_with_input(&["hash-object", "-w", "--stdin"], b"target")).unwrap();
            sandbox.git(&["update-index", "--cacheinfo", "120000", target.trim(), "file"]);
            assert_eq!(sandbox.status()[0].1, Some(ChangeKind::Modified));
            assert_eq!(sandbox.diff("file", Side::Staged).1, []);
            sandbox.apply_file("file", Side::Staged);
            assert_eq!(sandbox.status(), []);
        }
    });
}

#[test]
fn a_repository_inside_the_repository_is_one_line() {
    isolated(HOSTILE, &[], |sandbox| {
        sandbox.commit("file", "content\n");
        sandbox.git(&["clone", "--quiet", ".", "inner"]);
        sandbox.git(&["-c", "advice.addEmbeddedRepo=false", "add", "inner"]);
        sandbox.git(&["commit", "--quiet", "--message=inner"]);
        let first = sandbox.git(&["rev-parse", ":inner"]);
        sandbox.write("inner/file", "new\n");
        sandbox.git(&["-C", "inner", "commit", "--quiet", "--all", "--message=second"]);

        sandbox.apply_hunks("inner", Side::Unstaged, &[0]);
        let second = sandbox.git(&["rev-parse", ":inner"]);
        assert_eq!(second, sandbox.git(&["-C", "inner", "rev-parse", "HEAD"]));
        sandbox.apply_hunks("inner", Side::Staged, &[0]);
        assert_eq!(sandbox.git(&["rev-parse", ":inner"]), first);
    });
}

/// Git sees a folder with a damaged repository in it as a folder.
#[test]
fn a_folder_with_a_damaged_repository_is_not_staged_with_the_file_it_replaced() {
    isolated("", &[], |sandbox| {
        sandbox.commit("name", "file\n");
        std::fs::remove_file(sandbox.root.join("name")).unwrap();
        std::fs::create_dir_all(sandbox.root.join("name/.git")).unwrap();
        sandbox.write("name/child", "child\n");
        sandbox.apply_file("name", Side::Unstaged);
        let deleted = (sandbox.path("name"), Some(ChangeKind::Deleted), None);
        assert_eq!(sandbox.status(), [deleted, (sandbox.path("name/child"), None, Some(ChangeKind::Untracked))]);
    });
}

#[test]
fn a_repository_that_took_the_place_of_a_file_is_staged_in_one_step() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "content\n");
        std::fs::remove_file(sandbox.root.join("file")).unwrap();
        sandbox.git(&["clone", "--quiet", ".", "file"]);
        sandbox.apply_file("file", Side::Unstaged);
        assert_eq!(sandbox.status(), [(sandbox.path("file"), Some(ChangeKind::Modified), None)]);
        assert_eq!(sandbox.git(&["rev-parse", ":file"]), sandbox.git(&["rev-parse", "HEAD"]));
    });
}

#[test]
fn a_file_that_git_was_told_to_leave_alone_is_not_staged() {
    isolated("", &[], |sandbox| {
        let refuses = |name: &str| {
            let before = sandbox.git(&["ls-files", "--stage"]);
            sandbox.failure(GitRequest::ApplyFile { path: sandbox.path(name), side: Side::Unstaged });
            assert_eq!(sandbox.git(&["ls-files", "--stage"]), before);
        };
        // The user can do this in a terminal after the interface listed the file as changed.
        sandbox.commit("file", "content\n");
        sandbox.write("file", "new\n");
        sandbox.git(&["update-index", "--skip-worktree", "file"]);
        refuses("file");
        std::fs::remove_file(sandbox.root.join("file")).unwrap();
        sandbox.write("file/child", "child\n");
        refuses("file");

        // Files of a repository inside this one belong to that one.
        sandbox.git(&["clone", "--quiet", ".", "inner"]);
        sandbox.git(&["-c", "advice.addEmbeddedRepo=false", "add", "inner"]);
        sandbox.write("inner/file", "new\n");
        refuses("inner/file");
    });
}

#[test]
fn hunks_chosen_from_an_older_diff_are_refused() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "old\n");
        for side in [Side::Unstaged, Side::Staged] {
            sandbox.write("file", "seen by the user\n");
            sandbox.git(&["add", "--intent-to-add", "file"]);
            if side == Side::Staged {
                sandbox.git(&["add", "file"]);
            }
            let (diff, _) = sandbox.diff("file", side);
            sandbox.write("file", "changed since\n");
            if side == Side::Staged {
                sandbox.git(&["add", "file"]);
            }
            let before = sandbox.staged("file");
            let request = GitRequest::ApplyHunks { path: sandbox.path("file"), side, diff, hunks: vec![0] };
            assert_eq!(sandbox.run(request), Err(Failure::Stale));
            assert_eq!(sandbox.staged("file"), before);
        }
    });
}
