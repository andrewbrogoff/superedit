//! Staging and unstaging: random changes and choices with the real `git apply`, then each known trap.
//!
//! `git add --patch` can split hunks too, but it is no help here: with changes at the end of a file, its own patch may not apply.

use crate::sandbox::{HOSTILE, Sandbox, isolated, numbered};
use LineKind::{Added, Removed};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use protocol::{ChangeKind, Failure, GitRequest, Hunk, HunkLine, LineKind, MOST_SHOWN_LINES, Response, Side};
use std::path::Path;

/// A file as a list of lines with their ends.
pub type Lines = Vec<Vec<u8>>;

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
pub fn any_change() -> impl Strategy<Value = (Lines, Lines)> {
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

/// Puts the staged file together line by line: the unchanged lines and, of the others, the old ones that have not gone and the new ones
/// that have come. `has_moved` says so for a line, by its number. Where as many have gone as have come, each new one is in the place of
/// its old one, and elsewhere below them all.
fn rebuild(old: &Lines, new: &Lines, changes: &[Hunk], has_moved: impl Fn((LineKind, u32)) -> bool) -> Lines {
    let mut next = 0;
    let mut staged = Lines::new();
    for change in changes {
        let count = |kind| change.lines.iter().filter(|line| line.kind == kind).count();
        let above = change.lines.iter().take_while(|line| !is_edit(line)).count();
        let start = change.old_start as usize + above;
        staged.extend_from_slice(&old[next..start]);
        next = start + count(LineKind::Removed);
        let gone = (start..next).map(|line| (!has_moved((LineKind::Removed, line as u32))).then(|| old[line].clone()));
        let start = change.new_start as usize + above;
        let come = start..start + count(LineKind::Added);
        let come = come.map(|line| has_moved((LineKind::Added, line as u32)).then(|| new[line].clone()));
        if gone.len() == come.len() {
            staged.extend(gone.zip(come).flat_map(|(gone, come)| [gone, come]).flatten());
        } else {
            staged.extend(gone.chain(come).flatten());
        }
    }
    staged.extend_from_slice(&old[next..]);
    staged
}

/// The bytes of a file. Only its last line can be without an ending, so another one gets the given one.
fn with_endings(mut lines: Lines, ending: &[u8]) -> Vec<u8> {
    if let Some((_, others)) = lines.split_last_mut() {
        for line in others.iter_mut().filter(|line| !line.ends_with(b"\n")) {
            line.truncate(line.strip_suffix(b"\r").unwrap_or(line).len());
            line.extend(ending);
        }
    }
    lines.concat()
}

fn is_edit(line: &HunkLine) -> bool {
    line.kind != LineKind::Context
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
        for line in &hunk.lines {
            let text = format!("{}{}", line.text, if line.ends { "\n" } else { "" });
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

fn only_the_chosen_lines_move(sandbox: &Sandbox, side: Side) {
    let mut runner = TestRunner::new(Config { cases: 200, failure_persistence: None, ..Config::default() });
    let input = (any_change(), prop::collection::vec(any::<bool>(), 200), any::<bool>());
    let result = runner.run(&input, |((old, new), choices, whole_changes)| {
        let (before, after) = (old.concat(), new.concat());
        sandbox.commit("file.hostile", &before);
        sandbox.write("file.hostile", &after);
        if side == Side::Staged {
            sandbox.git(&["add", "file.hostile"]);
        }

        let (_, hunks) = sandbox.diff("file.hostile", side);
        prop_assert_eq!(follow_hunks(&old, &hunks), String::from_utf8_lossy(&after));
        for hunk in &hunks {
            let edits = hunk.lines.chunk_by(|one, other| is_edit(one) == is_edit(other));
            prop_assert_eq!(edits.filter(|lines| is_edit(&lines[0])).count(), 1, "{:?}", hunk);
        }

        let lines = hunks
            .iter()
            .enumerate()
            .flat_map(|(hunk, change)| numbered(change).into_iter().map(move |line| (hunk, line)));
        let is_chosen = |(line, (hunk, _)): &(usize, (usize, _))| choices[if whole_changes { *hunk } else { *line }];
        let chosen: Vec<_> = lines.enumerate().filter(is_chosen).map(|(_, (_, line))| line).collect();
        sandbox.apply_lines("file.hostile", side, &chosen);
        // What is unstaged is as in the old file again.
        let expected = rebuild(&old, &new, &hunks, |line| chosen.contains(&line) == (side == Side::Unstaged));
        let staged = sandbox.staged("file.hostile");
        let endings = [&b"\n"[..], b"\r\n"];
        prop_assert!(
            endings.iter().any(|ending| with_endings(expected.clone(), ending) == staged),
            "{} instead of {}",
            staged.escape_ascii(),
            expected.concat().escape_ascii()
        );
        prop_assert_eq!(std::fs::read(sandbox.root.join("file.hostile")).unwrap(), after);
        Ok(())
    });
    result.unwrap();
}

#[test]
fn only_the_chosen_lines_are_staged() {
    isolated(HOSTILE, &[], |sandbox| only_the_chosen_lines_move(&sandbox, Side::Unstaged));
}

#[test]
fn only_the_chosen_lines_are_unstaged() {
    isolated(HOSTILE, &[], |sandbox| only_the_chosen_lines_move(&sandbox, Side::Staged));
}

/// Git has rules of its own for the first and the last line of a file. In a small file, most changes touch one of them.
#[test]
fn each_change_of_every_small_file_moves_alone() {
    isolated("", &[], |sandbox| {
        let files = |most: u32| (0..=most).flat_map(|lines| (0..1 << lines).map(move |letters| (lines, letters)));
        let text = |(lines, letters): (u32, u32)| -> Lines {
            (0..lines).map(|line| if letters >> line & 1 == 0 { b"a\n".to_vec() } else { b"b\n".to_vec() }).collect()
        };
        let pairs: Vec<_> = files(3).flat_map(|old| files(4).map(move |new| (text(old), text(new)))).collect();
        let name = |number: usize| format!("file{number}");
        for (number, (old, _)) in pairs.iter().enumerate() {
            sandbox.write(&name(number), old.concat());
        }
        sandbox.git(&["add", "."]);
        sandbox.git(&["commit", "--quiet", "--message=before"]);
        for (number, (_, new)) in pairs.iter().enumerate() {
            sandbox.write(&name(number), new.concat());
        }
        for side in [Side::Unstaged, Side::Staged] {
            if side == Side::Staged {
                sandbox.git(&["add", "."]);
            }
            for (number, (old, new)) in pairs.iter().enumerate() {
                let file = name(number);
                let (_, changes) = sandbox.diff(&file, side);
                let changes_alone = changes.iter().map(numbered);
                let all: Vec<_> = changes_alone.clone().flatten().collect();
                let first_half = all[..all.len() / 2].to_vec();
                for chosen in changes_alone.chain([first_half]).filter(|lines| !lines.is_empty()) {
                    sandbox.apply_lines(&file, side, &chosen);
                    let has_moved = |line| chosen.contains(&line) == (side == Side::Unstaged);
                    let expected = rebuild(old, new, &changes, has_moved).concat();
                    assert_eq!(sandbox.staged(&file), expected, "{side:?} {chosen:?} of {old:?} to {new:?}");
                    let back: &[&str] = if side == Side::Staged { &["add"] } else { &["reset", "--quiet"] };
                    sandbox.git(&[back, &["--", &file]].concat());
                }
            }
        }
    });
}

/// One letter for each line.
fn letters(text: &str) -> String {
    text.chars().map(|letter| format!("{letter}\n")).collect()
}

#[test]
fn a_line_takes_the_place_of_its_counterpart_or_follows_the_old_ones() {
    isolated("", &[], |sandbox| {
        for (old, new, staged, lines, expected) in [
            // As many new lines as old ones.
            ("abcd", "aXYd", Side::Unstaged, vec![(Removed, 1), (Added, 1)], "aXcd"),
            ("abcd", "aXYd", Side::Staged, vec![(Removed, 1), (Added, 1)], "abYd"),
            // Otherwise nothing says which line took which place.
            ("abcd", "aXYZd", Side::Unstaged, vec![(Added, 2)], "abcYd"),
            ("abcd", "aXYZd", Side::Staged, vec![(Removed, 1)], "abXYZd"),
            ("abcd", "aXYZd", Side::Staged, vec![(Added, 1), (Added, 3)], "aYd"),
        ] {
            sandbox.commit("file", letters(old));
            sandbox.write("file", letters(new));
            if staged == Side::Staged {
                sandbox.apply_file("file", Side::Unstaged);
            }
            sandbox.apply_lines("file", staged, &lines);
            assert_eq!(sandbox.staged("file"), letters(expected).as_bytes(), "{staged:?} {lines:?}");
        }
    });
}

/// Only the last line of a file can be without a line ending.
#[test]
fn what_was_the_last_line_gets_an_ending_if_another_one_follows() {
    isolated("", &[], |sandbox| {
        for ending in ["\n", "\r\n"] {
            let file = |lines: &str| lines.replace('|', ending);
            let (old, new) = (file("one|end"), file("one|end|more|last"));
            sandbox.commit("file", &old);
            sandbox.write("file", &new);
            sandbox.apply_lines("file", Side::Unstaged, &[(Added, 3)]);
            assert_eq!(sandbox.staged("file"), file("one|end|last").as_bytes());
            sandbox.apply_file("file", Side::Unstaged);
            sandbox.apply_lines("file", Side::Staged, &[(Added, 1), (Added, 2)]);
            assert_eq!(sandbox.staged("file"), file("one|last").as_bytes());
            // The old last line comes back above the new ones.
            sandbox.apply_file("file", Side::Unstaged);
            sandbox.apply_lines("file", Side::Staged, &[(Removed, 1)]);
            assert_eq!(sandbox.staged("file"), file("one|end|end|more|last").as_bytes());
            // Only a line that was not chosen says which ending the file has now.
            sandbox.commit("file", "one");
            sandbox.write("file", file("one|two"));
            sandbox.apply_lines("file", Side::Unstaged, &[(Added, 1)]);
            assert_eq!(sandbox.staged("file"), file("one|two").as_bytes());
        }
    });
}

#[test]
fn some_lines_of_a_new_or_deleted_file_can_be_moved_both_ways() {
    isolated(HOSTILE, &[], |sandbox| {
        let names = ["file", "-", "with space", "é 😀/- [x]"]
            .into_iter()
            .chain(cfg!(unix).then_some("\"quoted\"\ttab\nline\\"));
        let status = |name: &str| sandbox.status().into_iter().find(|file| file.0 == sandbox.path(name)).unwrap();
        for name in names {
            sandbox.write(name, letters("abcd"));
            sandbox.apply_lines(name, Side::Unstaged, &[(Added, 1), (Added, 3)]);
            assert_eq!(sandbox.staged(name), letters("bd").as_bytes());
            assert_eq!(status(name).1, Some(ChangeKind::Added));
            sandbox.apply_lines(name, Side::Staged, &[(Added, 0)]);
            assert_eq!(sandbox.staged(name), letters("d").as_bytes());
            sandbox.apply_lines(name, Side::Staged, &[(Added, 0)]);
            assert_eq!(status(name).2, Some(ChangeKind::Untracked), "nothing of it is left");

            sandbox.commit(name, letters("abcd"));
            std::fs::remove_file(sandbox.root.join(name)).unwrap();
            sandbox.apply_lines(name, Side::Unstaged, &[(Removed, 0), (Removed, 2)]);
            assert_eq!(sandbox.staged(name), letters("bd").as_bytes());
            assert_eq!(status(name).1, Some(ChangeKind::Modified));
            sandbox.apply_lines(name, Side::Unstaged, &[(Removed, 0), (Removed, 1)]);
            assert_eq!(status(name).1, Some(ChangeKind::Deleted));
            sandbox.apply_lines(name, Side::Staged, &[(Removed, 3)]);
            assert_eq!(sandbox.staged(name), letters("d").as_bytes());
            sandbox.apply_file(name, Side::Staged);
            sandbox.write(name, letters("abcd"));
        }
    });
}

/// Git may keep another text of a new file than the one in the folder, which is what the user sees.
#[test]
fn lines_of_a_new_file_are_staged_as_git_would_keep_them() {
    let settings =
        "[core]\nautocrlf = true\n[filter \"upper\"]\nclean = \"case %f in dir/*) tr a-z A-Z;; *) cat;; esac\"";
    isolated(settings, &[], |sandbox| {
        sandbox.write("windows", "one\r\ntwo\r\nend");
        sandbox.apply_lines("windows", Side::Unstaged, &[(Added, 1), (Added, 2)]);
        assert_eq!(sandbox.staged("windows"), b"two\nend");

        sandbox.write(".gitattributes", "*.upper filter=upper\n");
        sandbox.write("dir/new.upper", "one\ntwo\n");
        let before = sandbox.status();
        let request = sandbox.lines_request("dir/new.upper", Side::Unstaged, &[(Added, 1)]);
        let reason = sandbox.failure(request);
        assert!(reason.starts_with("Git does not show its lines as they are here"), "{reason}");
        assert_eq!(sandbox.status(), before);
        sandbox.apply_hunks("dir/new.upper", Side::Unstaged, &[0]);
        assert_eq!(sandbox.staged("dir/new.upper"), b"ONE\nTWO\n");
        // From then on Git compares what it keeps.
        sandbox.write("dir/new.upper", "one\ntwo\nthree\nfour\n");
        sandbox.apply_lines("dir/new.upper", Side::Unstaged, &[(Added, 3)]);
        assert_eq!(sandbox.staged("dir/new.upper"), b"ONE\nTWO\nFOUR\n");

        sandbox.write(".gitattributes", "*.hidden -diff\n");
        sandbox.write("new.hidden", "one\ntwo\n");
        let request = sandbox.lines_request("new.hidden", Side::Unstaged, &[(Added, 1)]);
        let reason = sandbox.failure(request);
        assert!(reason.starts_with("Git does not show its lines as they are here"), "{reason}");
    });
}

/// An agent can write the rule after the window has shown the file.
#[test]
fn lines_of_a_new_file_that_git_ignores_by_now_are_not_staged() {
    isolated("", &[], |sandbox| {
        for name in ["new", ":(top)new"].into_iter().take(if cfg!(windows) { 1 } else { 2 }) {
            sandbox.write(".git/info/exclude", "");
            sandbox.write(name, "one\ntwo\n");
            let request = sandbox.lines_request(name, Side::Unstaged, &[(Added, 0)]);
            sandbox.write(".git/info/exclude", format!("{name}\n"));
            assert_eq!(sandbox.failure(request), "Git ignores it");
            assert_eq!(sandbox.git(&["ls-files"]), b"");
        }
    });
}

#[cfg(unix)]
#[test]
fn a_new_program_stays_one_unless_git_does_not_ask_the_disk() {
    isolated("", &[], |sandbox| {
        for (trust, mode) in [("true", "100755"), ("false", "100644")] {
            sandbox.git(&["config", "core.fileMode", trust]);
            sandbox.script("new", "one\ntwo");
            sandbox.apply_lines("new", Side::Unstaged, &[(Added, 0)]);
            assert_eq!(sandbox.git(&["ls-files", "--stage"])[..6], *mode.as_bytes());
            assert_eq!(sandbox.staged("new"), b"#!/bin/sh\n");
            sandbox.apply_file("new", Side::Staged);
        }
    });
}

#[test]
fn a_very_long_line_moves_alone() {
    isolated("", &[], |sandbox| {
        let long = |letter: &str| letter.repeat(100_000) + "\n";
        sandbox.commit("file", long("a") + &long("b"));
        sandbox.write("file", long("c") + &long("d"));
        sandbox.apply_lines("file", Side::Unstaged, &[(Removed, 1), (Added, 1)]);
        assert_eq!(sandbox.staged("file"), (long("a") + &long("d")).as_bytes());
    });
}

#[test]
fn a_hunk_in_a_repeated_block_lands_in_the_right_copy() {
    isolated("", &[], |sandbox| {
        let last = |side| sandbox.diff("file", side).1.len() - 1;
        // Moves only the last change from `before` to `after`, once by staging and once by unstaging.
        let last_change_alone = |before: &str, after: &str, expected: &str| {
            sandbox.commit("file", before);
            sandbox.write("file", after);
            sandbox.apply_hunks("file", Side::Unstaged, &[last(Side::Unstaged)]);
            assert_eq!(sandbox.staged("file"), expected.as_bytes());

            sandbox.commit("file", after);
            sandbox.write("file", before);
            sandbox.apply_file("file", Side::Unstaged);
            sandbox.apply_hunks("file", Side::Staged, &[last(Side::Staged)]);
            assert_eq!(sandbox.staged("file"), expected.as_bytes());
        };

        // The first hunk covers one whole block and adds another. So if it is left out, but still counted in some way,
        // the second hunk lands exactly one block off.
        let block = letters("{abcdefg}");
        let first = [letters("123456789"), block.replace("e\n", "E\n")].concat();
        let second = block.replace("d\n", "d\nnew\n");
        let file = |start: &str, middle: &str| [start, &block.repeat(2), middle, &block.repeat(2)].concat();
        last_change_alone(&file(&block, &block), &file(&first, &second), &file(&block, &second));

        // With one line repeated, even a mistake of a single line shows.
        let file = |start: &str, middle: &str| [start, &letters("aaaaaaaaaa"), middle, &letters("aaaaaaaaaa")].concat();
        last_change_alone(&file("", ""), &file("first\n", "second\n"), &file("", "second\n"));
    });
}

#[test]
fn each_edit_is_a_change_of_its_own() {
    isolated("", &[], |sandbox| {
        // Git makes one hunk of all three, because fewer than seven lines are between them.
        let (old, new) = (letters("abcdefghijklmno"), letters("abcDefghXXijkno"));
        sandbox.commit("file", &old);
        sandbox.write("file", &new);
        let (_, changes) = sandbox.diff("file", Side::Unstaged);
        let lines = |change: &Hunk| change.lines.iter().map(|line| line.text.as_str()).collect::<String>();
        let shown: Vec<_> = changes.iter().map(|change| (change.old_start, change.new_start, lines(change))).collect();
        // What is between two edits is shown below the upper one.
        assert_eq!(shown, [(0, 0, "abcdDefgh".into()), (8, 8, "XXijk".into()), (11, 13, "lmno".into())]);

        sandbox.apply_hunks("file", Side::Unstaged, &[1]);
        assert_eq!(sandbox.staged("file"), letters("abcdefghXXijklmno").as_bytes());
        sandbox.apply_file("file", Side::Unstaged);
        sandbox.apply_hunks("file", Side::Staged, &[0, 2]);
        assert_eq!(sandbox.staged("file"), letters("abcdefghXXijklmno").as_bytes());
    });
}

/// The window does not show such a diff, and more parts would only make the answer larger.
#[test]
fn a_diff_that_is_too_long_to_show_is_not_cut() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "same\n");
        for (lines, changes) in [(MOST_SHOWN_LINES, 2), (MOST_SHOWN_LINES + 1, 1)] {
            // Git's remark about the last one is no line.
            sandbox.write("file", format!("new\nsame\n{}end", "new\n".repeat(lines - 3)));
            assert_eq!(sandbox.diff("file", Side::Unstaged).1.len(), changes);
        }
        sandbox.apply_hunks("file", Side::Unstaged, &[0]);
        assert_eq!(sandbox.diff("file", Side::Unstaged).1, []);
        // With all of these lines, the answer would be too large to send.
        let same = letters("abcdefghijklmno");
        sandbox.commit("two hunks", &same);
        for (name, start) in [("file", String::new()), ("new", String::new()), ("two hunks", format!("new\n{same}"))] {
            sandbox.write(name, start + &"\n".repeat(3_000_000));
            let lines: usize = sandbox.diff(name, Side::Unstaged).1.iter().map(|hunk| hunk.lines.len()).sum();
            assert!((MOST_SHOWN_LINES + 1..MOST_SHOWN_LINES + 10).contains(&lines), "{lines}");
        }
        sandbox.apply_file("file", Side::Unstaged);
        assert_eq!(sandbox.staged("file").len(), 3_000_000);
    });
}

#[test]
fn unstaging_works_when_git_divides_the_way_back_differently() {
    isolated("", &[], |sandbox| {
        // Git finds other lines that are the same on the way back.
        let (old, new) = (letters("cacabcccbbbb"), letters("cbcaabcccbba"));
        sandbox.commit("file", &old);
        sandbox.write("file", &new);
        let (_, forward) = sandbox.diff("file", Side::Unstaged);
        sandbox.apply_file("file", Side::Unstaged);
        assert_ne!(sandbox.diff("file", Side::Staged).1, forward);

        sandbox.apply_hunks("file", Side::Staged, &[1]);
        assert_eq!(sandbox.staged("file"), letters("cbcacabcccbba").as_bytes());
    });
}

#[test]
fn a_diff_shows_removed_lines_before_added_ones_on_both_sides() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "same\r\n-old\nend");
        sandbox.write("file", "same\r\n+new\nend\n");
        let line = |kind, text: &str| HunkLine { kind, text: text.into(), ends: true };
        let expected = vec![Hunk {
            old_start: 0,
            new_start: 0,
            lines: vec![
                line(LineKind::Context, "same\r"),
                line(LineKind::Removed, "-old"),
                HunkLine { ends: false, ..line(LineKind::Removed, "end") },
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

        // Git has no diff for a file that it does not follow yet.
        sandbox.apply_hunks("later", Side::Unstaged, &[0]);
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
        sandbox.apply_file("inner", Side::Unstaged);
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

/// The list can be older than a commit of an agent. Then nobody has chosen what is in the folder by now.
#[test]
fn a_folder_that_was_a_file_in_the_list_is_not_staged_with_all_its_files() {
    isolated("", &[], |sandbox| {
        for name in ["by now a folder/a", "by now a folder/b", "deleted"] {
            sandbox.commit(name, "old\n");
            sandbox.write(name, "new\n");
        }
        std::fs::remove_file(sandbox.root.join("deleted")).unwrap();
        sandbox.write("deleted/child", "new\n");
        // A repository inside this one that was emptied, as `git submodule deinit` does it.
        let head = String::from_utf8(sandbox.git(&["rev-parse", "HEAD"])).unwrap();
        sandbox.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{},emptied", head.trim())]);
        sandbox.git(&["commit", "--quiet", "--message=inner"]);
        std::fs::create_dir(sandbox.root.join("emptied")).unwrap();
        assert_eq!(sandbox.apply_files(&["by now a folder", "deleted", "emptied"], Side::Unstaged), []);
        assert_eq!(sandbox.git(&["diff", "--cached", "--name-status"]), b"D\tdeleted\n");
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
            assert_eq!(sandbox.apply_files(&[name], Side::Unstaged).len(), 1);
            assert_eq!(sandbox.git(&["ls-files", "--stage"]), before);
        };
        // The user can do this in a terminal after the interface listed the file as changed.
        sandbox.commit("file", "content\n");
        sandbox.write("file", "new\n");
        sandbox.git(&["update-index", "--skip-worktree", "file"]);
        refuses("file");
        std::fs::remove_file(sandbox.root.join("file")).unwrap();
        // As a sparse checkout does it.
        refuses("file");
        sandbox.write("file/child", "child\n");
        refuses("file");
        sandbox.git(&["update-index", "--no-skip-worktree", "file"]);
        sandbox.git(&["update-index", "--assume-unchanged", "file"]);
        refuses("file");

        // Files of a repository inside this one belong to that one.
        sandbox.git(&["clone", "--quiet", ".", "inner"]);
        sandbox.git(&["-c", "advice.addEmbeddedRepo=false", "add", "inner"]);
        sandbox.git(&["commit", "--quiet", "--message=inner"]);
        sandbox.write("inner/file", "new\n");
        refuses("inner/file");
        // Git refuses all files because of that one, and does not say either which of them it ignores.
        sandbox.write(".git/info/exclude", "built\n");
        sandbox.write("built", "new\n");
        let left = sandbox.apply_files(&["built", "inner/file"], Side::Unstaged);
        assert_eq!(names_of(&left), ["built", "inner/file"]);
    });
}

/// Agents delete files at any moment. Every kind of file is among the others here.
#[test]
fn a_file_that_vanishes_does_not_stop_the_others() {
    isolated("[core]\nautocrlf = true\nsafecrlf = false", &[], |sandbox| {
        for name in ["changed", "deleted", "became a folder", "ignored later"] {
            sandbox.commit(name, "content\n");
        }
        sandbox.write("changed", "new\r\n");
        for name in ["deleted", "became a folder"] {
            std::fs::remove_file(sandbox.root.join(name)).unwrap();
        }
        sandbox.write("became a folder/inside", "content\n");
        sandbox.write("ignored later", "new\n");
        sandbox.write(".gitignore", "ignored*\n");
        for name in ["new", "* [new]", "vanished", "\u{e9}/deep"] {
            sandbox.write(name.trim_start_matches(if cfg!(windows) { "* " } else { "" }), "content\n");
        }
        sandbox.git(&["clone", "--quiet", ".", "repository"]);
        std::fs::remove_file(sandbox.root.join("vanished")).unwrap();
        let special = if cfg!(windows) { "[new]" } else { "* [new]" };
        let names = [
            "changed",
            "deleted",
            "became a folder",
            "ignored later",
            "new",
            "vanished",
            special,
            "\u{e9}/deep",
            "repository",
        ];
        // Of the one that has vanished, nothing is left to be staged.
        assert_eq!(sandbox.apply_files(&names, Side::Unstaged), []);
        let staged = String::from_utf8(sandbox.git(&[
            "-c",
            "core.quotePath=false",
            "diff",
            "--cached",
            "--no-renames",
            "--name-status",
        ]));
        let mut expected: Vec<_> = names.iter().filter(|name| **name != "vanished").collect();
        expected.sort();
        let staged = staged.unwrap();
        assert_eq!(
            staged.lines().map(|line| &line[2..]).collect::<Vec<_>>(),
            expected.iter().map(|name| **name).collect::<Vec<_>>()
        );
        assert_eq!(sandbox.staged("changed"), b"new\n");
        let folder = sandbox.path("became a folder/inside");
        assert!(sandbox.status().contains(&(folder, None, Some(ChangeKind::Untracked))));

        // On the way back it does not matter what is in the folder.
        assert_eq!(sandbox.apply_files(&names, Side::Staged), []);
        assert_eq!(sandbox.git(&["diff", "--cached", "--name-only"]), b"");
    });
}

#[test]
fn many_files_are_staged_before_the_first_commit() {
    isolated("", &[], |sandbox| {
        let names: Vec<_> = (0..300).map(|number| format!("folder/file{number:03}")).collect();
        names.iter().for_each(|name| sandbox.write(name, "content\n"));
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let staged = || String::from_utf8(sandbox.git(&["diff", "--cached", "--name-only"])).unwrap();
        for name in ["folder/file000", "folder/file123", "folder/file299"] {
            std::fs::remove_file(sandbox.root.join(name)).unwrap();
        }
        assert_eq!(sandbox.apply_files(&names, Side::Unstaged), []);
        assert_eq!(staged().lines().count(), 297);
        assert_eq!(sandbox.apply_files(&names, Side::Staged), []);
        assert_eq!(staged(), "");

        // If it is not about the files, all of them are left out, and Git is not asked about each.
        sandbox.write(".git/index.lock", "");
        let left = sandbox.apply_files(&names[1..123], Side::Unstaged);
        assert_eq!(left.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), names[1..123]);
        assert!(left.iter().all(|(_, reason)| reason.contains("index.lock")), "{left:?}");
    });
}

fn names_of(left: &[(String, String)]) -> Vec<&str> {
    left.iter().map(|(name, _)| name.as_str()).collect()
}

/// Git stages the others and still fails if one file is ignored or cannot be read. The window must not say that they were left out.
#[test]
fn only_what_git_has_not_staged_is_left_out() {
    isolated("", &[], |sandbox| {
        for name in ["deleted one", "deleted two", "changed"] {
            sandbox.commit(name, "content\n");
        }
        for name in ["deleted one", "deleted two"] {
            std::fs::remove_file(sandbox.root.join(name)).unwrap();
        }
        for name in ["changed", "built/one", "built/two", "built/gone", "agent's", "new"] {
            sandbox.write(name, "new\n");
        }
        sandbox.git(&["init", "--quiet", "empty repository"]);
        // The list was made, and then an agent tells Git to ignore some, and deletes others.
        sandbox.write(".git/info/exclude", "built\n");
        for name in ["agent's", "built/gone"] {
            std::fs::remove_file(sandbox.root.join(name)).unwrap();
        }
        let names = [
            "deleted one",
            "empty repository",
            "built/one",
            "built/gone",
            "agent's",
            "changed",
            "built/two",
            "deleted two",
            "new",
        ];
        let left = sandbox.apply_files(&names, Side::Unstaged);
        let staged = sandbox.git(&["diff", "--cached", "--name-only"]);
        assert_eq!(staged, b"changed\ndeleted one\ndeleted two\nnew\n");
        assert_eq!(names_of(&left), ["built/one", "built/two", "empty repository"]);
        assert_eq!(left[0].1, "Git ignores it");
        assert!(left[2].1.contains("does not have a commit checked out"), "{left:?}");
    });
}

/// The path still leads to a file, but for Git that one is elsewhere, and it would refuse all files because of it.
#[cfg(unix)]
#[test]
fn a_file_whose_folder_became_a_link_is_staged_as_deleted() {
    isolated("", &[], |sandbox| {
        sandbox.commit("folder/file", "content\n");
        sandbox.write("new", "new\n");
        std::fs::rename(sandbox.root.join("folder"), sandbox.root.join("moved")).unwrap();
        std::os::unix::fs::symlink("moved", sandbox.root.join("folder")).unwrap();
        assert_eq!(sandbox.apply_files(&["folder/file", "new"], Side::Unstaged), []);
        assert_eq!(sandbox.git(&["diff", "--cached", "--name-status"]), b"D\tfolder/file\nA\tnew\n");
    });
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_does_not_stop_the_others() {
    use std::os::unix::fs::PermissionsExt;
    isolated("", &[], |sandbox| {
        let names: Vec<_> = (0..40).map(|number| format!("file{number}")).collect();
        for name in &names {
            sandbox.write(name, "content\n");
        }
        for name in &names[..20] {
            std::fs::set_permissions(sandbox.root.join(name), std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let left = sandbox.apply_files(&names, Side::Unstaged);
        assert_eq!(names_of(&left), names[..20]);
        assert_eq!(sandbox.git(&["ls-files"]).split(|byte| *byte == b'\n').count(), 21);
        // One reason is enough, or there could be millions of lines.
        assert!(left[0].1.contains("Permission denied") && left[0].1.lines().count() == 3, "{left:?}");
    });
}

/// Then Git says nothing that can be read, and a file that was already staged must not be called left out.
#[test]
fn at_a_lock_everything_that_is_not_staged_is_left_out() {
    isolated("", &[], |sandbox| {
        for name in ["done", "file", "gone"] {
            sandbox.commit(name, "content\n");
            sandbox.write(name, "new\n");
        }
        sandbox.apply_file("done", Side::Unstaged);
        std::fs::remove_file(sandbox.root.join("gone")).unwrap();
        sandbox.write(".git/index.lock", "");
        for (side, left_out) in [(Side::Unstaged, &["file", "gone"][..]), (Side::Staged, &["done"])] {
            let left = sandbox.apply_files(&["done", "file", "gone"], side);
            assert_eq!(names_of(&left), left_out);
            assert!(left.iter().all(|(_, reason)| reason.contains("index.lock")), "{left:?}");
        }
    });
}

/// An agent starts a merge after the window has listed the files. Staging one would tell Git that its conflict is solved.
#[test]
fn a_file_that_came_into_conflict_is_not_moved_by_accident() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "old\n");
        sandbox.write("another", "new\n");
        sandbox.git(&["switch", "--quiet", "--create", "other"]);
        sandbox.commit("file", "theirs\n");
        sandbox.git(&["switch", "--quiet", "main"]);
        sandbox.commit("file", "ours\n");
        sandbox.git(&["read-tree", "-m", "other~1", "main", "other"]);
        let before = sandbox.status();
        assert!(before.contains(&(sandbox.path("file"), None, Some(ChangeKind::Conflicted))));
        for side in [Side::Unstaged, Side::Staged] {
            let paths = vec![sandbox.path("another"), sandbox.path("file")];
            let reason = sandbox.failure(GitRequest::ApplyFiles { paths, side, solved: false });
            assert_eq!(reason, "file is in conflict by now");
            // The view may show it already, but it has no lines there that could say so.
            let (diff, _) = sandbox.diff("file", side);
            sandbox.failure(GitRequest::ApplyFile { path: sandbox.path("file"), side, diff });
            assert_eq!(sandbox.status(), before);
        }
        // What is in conflict elsewhere is no reason.
        let request =
            GitRequest::ApplyFiles { paths: vec![sandbox.path("another")], side: Side::Unstaged, solved: false };
        assert_eq!(sandbox.run(request), Ok(Response::LeftOut(vec![])));
    });
}

/// Git takes the name of the file for the folder that took its place. What is staged in there may be nowhere else.
#[test]
fn unstaging_a_file_does_not_unstage_the_folder_in_its_place() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "old\n");
        std::fs::remove_file(sandbox.root.join("file")).unwrap();
        sandbox.write("file/child", "staged\n");
        sandbox.write("file.txt", "beside it\n");
        sandbox.git(&["add", "--all"]);
        sandbox.write("file/child", "later\n");
        let before = sandbox.status();
        let left = sandbox.apply_files(&["file.txt", "file"], Side::Staged);
        let child = Path::new("file").join("child");
        let reason = format!("what is staged of {} would be lost. Unstage that first", child.display());
        assert_eq!(left, [("file".into(), reason)]);
        assert_eq!(sandbox.staged("file/child"), b"staged\n");
        // Together the user has chosen both.
        sandbox.git(&["add", "file.txt"]);
        assert_eq!(sandbox.status().len(), before.len());
        assert_eq!(sandbox.apply_files(&["file", "file/child"], Side::Staged), []);
        assert_eq!(sandbox.git(&["ls-files"]), b"file\nfile.txt\n");
    });
}

/// Git cannot keep a file and a folder of the same name, so staging or unstaging one of them drops the other.
#[test]
fn a_staged_version_is_not_lost_with_a_folder_that_became_a_file() {
    isolated("", &[], |sandbox| {
        let become_file = |text: &str| {
            let _ = std::fs::remove_dir_all(sandbox.root.join("folder"));
            sandbox.write("folder", text);
        };
        let become_folder = || {
            std::fs::remove_file(sandbox.root.join("folder")).unwrap();
            sandbox.write("folder/deep/one", "new\n");
        };
        const GONE: &str = "That file is gone, so commit it first, or stage that it is gone";
        let refused = |name: &str, side: Side, other: &str, advice: &str| {
            let before = sandbox.git(&["ls-files", "--stage"]);
            let other = Path::new(other).components().collect::<std::path::PathBuf>();
            let reason = format!("what is staged of {} would be lost. {advice}", other.display());
            assert_eq!(sandbox.apply_files(&[name], side), [(name.into(), reason)]);
            assert_eq!(sandbox.git(&["ls-files", "--stage"]), before);
        };
        sandbox.commit("folder/deep/one", "old\n");
        sandbox.commit("folder/two", "old\n");

        // Nothing is staged that could be lost.
        become_file("mine\n");
        sandbox.apply_file("folder", Side::Unstaged);
        assert_eq!(sandbox.git(&["ls-files"]), b"folder\n");

        // The way back would put the folder in the place of the file.
        become_file("later\n");
        refused("folder/deep/one", Side::Staged, "folder", "Unstage that first");
        assert_eq!(sandbox.staged("folder"), b"mine\n");
        // The same with a new file in a folder that is back.
        become_folder();
        refused("folder/deep/one", Side::Unstaged, "folder", GONE);
        sandbox.apply_file("folder", Side::Unstaged);
        sandbox.apply_file("folder/deep/one", Side::Unstaged);
        assert_eq!(sandbox.staged("folder/deep/one"), b"new\n");

        // And a file in the place of a folder with something staged in it.
        become_file("mine\n");
        refused("folder", Side::Unstaged, "folder/deep/one", GONE);
        sandbox.git(&["commit", "--quiet", "--message=folder"]);
        sandbox.apply_file("folder", Side::Unstaged);
        assert_eq!(sandbox.git(&["ls-files"]), b"folder\n");

        // Whoever chooses both, means both.
        let all = ["folder", "folder/deep/one", "folder/two"];
        assert_eq!(sandbox.apply_files(&all, Side::Staged), []);
        assert_eq!(sandbox.git(&["diff", "--cached", "--name-only"]), b"");
        become_folder();
        assert_eq!(sandbox.apply_files(&["folder/deep/one", "folder/two"], Side::Unstaged), []);
        become_file("mine\n");
        assert_eq!(sandbox.apply_files(&all, Side::Unstaged), []);
        assert_eq!(sandbox.git(&["ls-files"]), b"folder\n");
    });
}

/// A file that cannot be reached is not gone. What is staged of it can be the only good copy.
#[cfg(unix)]
#[test]
fn a_file_in_a_locked_folder_is_not_staged_as_deleted() {
    use std::os::unix::fs::PermissionsExt;
    isolated("", &[], |sandbox| {
        sandbox.commit("folder/file", "old\n");
        sandbox.write("folder/file", "staged\n");
        sandbox.apply_file("folder/file", Side::Unstaged);
        sandbox.write("folder/file", "later\n");
        sandbox.write("new", "new\n");
        let permit = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(sandbox.root.join("folder"), mode).unwrap();
        };
        permit(0o000);
        let left = sandbox.apply_files(&["folder/file", "new"], Side::Unstaged);
        let staged = ["folder/file", "new"].map(|name| sandbox.staged(name));
        // To unstage it, nobody has to look at the file.
        let left_staged = sandbox.apply_files(&["folder/file"], Side::Staged);
        permit(0o755); // First, or the folder could not be deleted after a failure.
        assert_eq!(names_of(&left), ["folder/file"]);
        assert!(left[0].1.contains("Permission denied"), "{left:?}");
        assert_eq!(staged, [b"staged\n".to_vec(), b"new\n".to_vec()]);
        assert_eq!(left_staged, []);
        assert_eq!(sandbox.staged("folder/file"), b"old\n");
    });
}

/// The conflict comes while Git stages the files, and that fails. The next try must not tell Git that it is solved.
#[test]
fn a_file_that_comes_into_conflict_between_two_tries_is_not_staged() {
    isolated("", &[], |sandbox| {
        let script = "if [ -e conflict ]; then mv conflict .git/index; exit 1; fi; cat";
        sandbox.script("filter.sh", script);
        sandbox.git(&["config", "filter.agent.clean", "sh filter.sh"]);
        sandbox.git(&["config", "filter.agent.required", "true"]);
        sandbox.commit("file", "old\n");
        sandbox.git(&["switch", "--quiet", "--create", "other"]);
        sandbox.commit("file", "theirs\n");
        sandbox.git(&["switch", "--quiet", "main"]);
        sandbox.commit("file", "ours\n");
        std::fs::copy(sandbox.root.join(".git/index"), sandbox.home.join("before")).unwrap();
        sandbox.git(&["read-tree", "-m", "other~1", "main", "other"]);
        std::fs::rename(sandbox.root.join(".git/index"), sandbox.root.join("conflict")).unwrap();
        std::fs::rename(sandbox.home.join("before"), sandbox.root.join(".git/index")).unwrap();
        sandbox.write("file", "a merge with marks\n");
        sandbox.write("filtered", "new\n");
        sandbox.write(".git/info/attributes", "filtered filter=agent\n");
        let paths = ["file", "filtered"].map(|name| sandbox.path(name)).to_vec();
        let left = sandbox.run(GitRequest::ApplyFiles { paths, side: Side::Unstaged, solved: false });
        assert_eq!(left, Ok(Response::LeftOut(vec![(sandbox.path("file"), "it is in conflict by now".into())])));
        assert_eq!(sandbox.staged("filtered"), b"new\n");
        assert!(sandbox.status().contains(&(sandbox.path("file"), None, Some(ChangeKind::Conflicted))));
    });
}

/// The file comes while Git stages what is in the folder of the same name, and that fails. The next try must not drop it.
#[test]
fn a_file_that_is_staged_between_two_tries_is_not_lost() {
    isolated("", &[], |sandbox| {
        let script = "if [ -e other ]; then mv other .git/index; exit 1; fi; cat";
        sandbox.script("filter.sh", script);
        sandbox.git(&["config", "filter.agent.clean", "sh filter.sh"]);
        sandbox.git(&["config", "filter.agent.required", "true"]);
        sandbox.commit("file", "content\n");
        std::fs::copy(sandbox.root.join(".git/index"), sandbox.home.join("before")).unwrap();
        sandbox.write("name", "staged\n");
        sandbox.git(&["add", "name"]);
        std::fs::rename(sandbox.root.join(".git/index"), sandbox.root.join("other")).unwrap();
        std::fs::rename(sandbox.home.join("before"), sandbox.root.join(".git/index")).unwrap();
        std::fs::remove_file(sandbox.root.join("name")).unwrap();
        sandbox.write("name/child", "new\n");
        sandbox.write(".git/info/attributes", "child filter=agent\n");
        let left = sandbox.apply_files(&["name/child"], Side::Unstaged);
        assert_eq!(
            left,
            [(
                "name/child".into(),
                "what is staged of name would be lost. That file is gone, so commit it first, or stage that it is gone"
                    .into()
            )]
        );
        assert_eq!(sandbox.staged("name"), b"staged\n");
    });
}

/// The list still has them on the other side, as staged, and that is no answer.
#[test]
fn an_ignored_file_is_named_although_its_deletion_is_staged() {
    isolated("", &[], |sandbox| {
        for name in ["local", "became a folder"] {
            sandbox.commit(name, "content\n");
        }
        sandbox.git(&["rm", "--quiet", "--cached", "local"]);
        std::fs::remove_file(sandbox.root.join("became a folder")).unwrap();
        sandbox.write("became a folder/inside", "content\n");
        sandbox.write(".git/info/exclude", "local\nbecame a folder\n");
        let left = sandbox.apply_files(&["local", "became a folder"], Side::Unstaged);
        assert_eq!(left, [("local".into(), "Git ignores it".into())]);
        assert_eq!(sandbox.git(&["ls-files"]), b"");
    });
}

/// Git would stage what the file has by then.
#[test]
fn a_whole_file_moves_only_as_it_was_seen() {
    isolated("", &[], |sandbox| {
        sandbox.commit("old", "old\n");
        // With a zero byte, it is a picture or the like, and has no lines to show.
        for (name, end) in [("old", ""), ("new", ""), ("old", "\0"), ("new", "\0")] {
            for side in [Side::Unstaged, Side::Staged] {
                let write = |text: &str| {
                    sandbox.write(name, format!("{text}{end}"));
                    if side == Side::Staged {
                        sandbox.apply_file(name, Side::Unstaged);
                    }
                };
                write("seen by the user\n");
                let (diff, _) = sandbox.diff(name, side);
                write("changed since\n");
                let before = sandbox.status();
                let request = GitRequest::ApplyFile { path: sandbox.path(name), side, diff };
                assert_eq!(sandbox.run(request.clone()), Err(Failure::Stale), "{name}{end:?} {side:?}");
                assert_eq!(sandbox.status(), before);
                write("seen by the user\n");
                assert_eq!(sandbox.run(request), Ok(Response::Done));
                assert_ne!(sandbox.status(), before);
            }
        }
    });
}

/// The same bytes can be the text of a file, a program, or the place that a link leads to.
#[cfg(unix)]
#[test]
fn a_new_file_that_becomes_a_link_or_a_program_was_not_seen() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    isolated("", &[], |sandbox| {
        let file = sandbox.root.join("new");
        for content in ["target", "tar\0get", ""] {
            sandbox.write("new", content);
            let (diff, _) = sandbox.diff("new", Side::Unstaged);
            let refuses = || {
                let request = GitRequest::ApplyFile { path: sandbox.path("new"), side: Side::Unstaged, diff };
                assert_eq!(sandbox.run(request), Err(Failure::Stale), "{content:?}");
            };
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            refuses();
            std::fs::remove_file(&file).unwrap();
            if content == "target" {
                symlink(content, &file).unwrap();
                refuses();
                std::fs::remove_file(&file).unwrap();
            }
        }
    });
}

#[test]
fn a_new_file_is_one_change() {
    isolated("", &[], |sandbox| {
        let line = |text: &str, ends| HunkLine { kind: LineKind::Added, text: text.into(), ends };
        for (text, lines) in [
            (
                "one\r\n\\ No newline at end of file\nend",
                vec![line("one\r", true), line("\\ No newline at end of file", true), line("end", false)],
            ),
            ("\n", vec![line("", true)]),
        ] {
            sandbox.write("new", text);
            let expected = vec![Hunk { old_start: 0, new_start: 0, lines }];
            assert_eq!(sandbox.diff("new", Side::Unstaged).1, expected);
            sandbox.apply_hunks("new", Side::Unstaged, &[0]);
            assert_eq!(sandbox.staged("new"), text.as_bytes());
            // It is what Git says as soon as it follows the file.
            assert_eq!(sandbox.diff("new", Side::Staged).1, expected);
            sandbox.apply_file("new", Side::Staged);
        }
        sandbox.write("empty", "");
        sandbox.write("binary", "a\0b\n");
        sandbox.write("large", "a".repeat(text::MAX_BYTES + 1));
        sandbox.git(&["init", "--quiet", "repository"]);
        for name in ["empty", "binary", "large", "repository", "gone"] {
            assert_eq!(sandbox.diff(name, Side::Unstaged).1, [], "{name}");
        }
    });
}

#[test]
fn lines_chosen_from_an_older_diff_are_refused() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "old\n");
        for side in [Side::Unstaged, Side::Staged] {
            sandbox.write("file", "seen by the user\n");
            sandbox.git(&["add", "--intent-to-add", "file"]);
            if side == Side::Staged {
                sandbox.git(&["add", "file"]);
            }
            let request = sandbox.lines_request("file", side, &[(Added, 0)]);
            sandbox.write("file", "changed since\n");
            if side == Side::Staged {
                sandbox.git(&["add", "file"]);
            }
            let before = sandbox.staged("file");
            assert_eq!(sandbox.run(request), Err(Failure::Stale));
            assert_eq!(sandbox.staged("file"), before);
        }
    });
}
