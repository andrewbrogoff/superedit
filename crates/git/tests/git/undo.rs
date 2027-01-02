//! What Git has of a file, for taking its changes back.

use crate::sandbox::{HOSTILE, Sandbox, isolated};
use git::{Repo, ToUndo};
use protocol::{Failure, GitRequest, Response, Side};
use std::fs;

fn to_undo(sandbox: &Sandbox, name: &str) -> Result<ToUndo, Failure> {
    Repo::find(&sandbox.opened).unwrap().unwrap().to_undo(&sandbox.path(name))
}

fn refusal(sandbox: &Sandbox, name: &str) -> String {
    match to_undo(sandbox, name).map(|_| ()) {
        Err(Failure::Unsupported(reason)) => reason,
        other => panic!("{name}: {other:?}"),
    }
}

fn last_commit(sandbox: &Sandbox, name: &str) -> Result<String, Failure> {
    match sandbox.run(GitRequest::LastCommit { path: sandbox.path(name) })? {
        Response::File { text, .. } => Ok(text),
        other => panic!("{other:?}"),
    }
}

/// Each time, `git restore` has the last word on which bytes are right.
#[test]
fn what_is_written_is_what_git_restore_writes() {
    let filter = [("filter.caesar.clean", "tr a-y b-z"), ("filter.caesar.smudge", "tr b-z a-y")];
    isolated(HOSTILE, &[], |sandbox| {
        filter.iter().for_each(|(name, program)| drop(sandbox.git(&["config", name, program])));
        let text = "one\n$Id$\n\nlast without an ending";
        let utf_16: Vec<u8> = "\u{feff}é\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let cases: [(&str, &str, &[u8]); 9] = [
            ("", "false", text.as_bytes()),
            ("", "true", text.as_bytes()),
            ("", "false", b"mixed\r\nendings\n\r\n"),
            ("* eol=crlf", "false", b"a\r\nb\r\n"),
            ("* text eol=lf", "true", b"a\nb\n"),
            ("* ident", "false", text.as_bytes()),
            ("* filter=caesar", "false", b"text\n"),
            ("* text working-tree-encoding=UTF-16", "false", &utf_16),
            ("", "true", b"\0binary\n\xff"),
        ];
        for (attributes, autocrlf, content) in cases {
            for name in ["file", "a folder/[é]", "gone/file"] {
                sandbox.git(&["config", "core.autocrlf", "false"]);
                sandbox.write(".gitattributes", "");
                sandbox.commit(name, "older\n");
                sandbox.write(".gitattributes", attributes);
                sandbox.git(&["config", "core.autocrlf", autocrlf]);
                // What is staged counts, and not the last commit.
                sandbox.write(name, content);
                sandbox.git(&["--literal-pathspecs", "add", "--", name]);
                sandbox.write(name, "newer, and not staged\n");
                if name.starts_with("gone") {
                    fs::remove_dir_all(sandbox.root.join("gone")).unwrap();
                }
                let undo = to_undo(&sandbox, name).unwrap();
                assert!(undo.is_staged);
                sandbox.git(&["--literal-pathspecs", "restore", "--", name]);
                let restored = fs::read(sandbox.root.join(name)).unwrap();
                assert_eq!(undo.content, restored, "{attributes} {autocrlf} {name}");
                // Nothing is left to undo.
                assert!(matches!(to_undo(&sandbox, name), Err(Failure::Stale)));
            }
        }
    });
}

/// The user agrees to lose what they were told of. Each of these would be something else.
#[test]
fn another_change_or_another_staged_text_gives_another_stamp() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "a\nb\nc\n");
        let mut stamps = vec![];
        let mut are_staged = vec![];
        for (staged, text) in [("a\nb\nc\n", "A\nb\nc\n"), ("a\nb\nc\n", "A\nb\nC\n"), ("a\nB\nc\n", "A\nb\nC\n")] {
            sandbox.write("file", staged);
            sandbox.git(&["add", "file"]);
            sandbox.write("file", text);
            let undo = to_undo(&sandbox, "file").unwrap();
            stamps.push(undo.changes);
            are_staged.push(undo.is_staged);
        }
        assert_eq!(are_staged, [false, false, true]);
        assert!(stamps[0] != stamps[1] && stamps[1] != stamps[2], "{stamps:?}");
        assert_eq!(to_undo(&sandbox, "file").unwrap().changes, stamps[2]);
    });
}

/// Git runs the filter on what was staged at first. By the end, the diff is that of the question again.
#[test]
fn what_is_staged_while_a_filter_is_at_work_gives_another_stamp() {
    isolated("", &[], |sandbox| {
        sandbox.write(".gitattributes", "file filter=slow");
        let hash = |text: &str| {
            let hash = sandbox.git_with_input(&["hash-object", "-w", "--stdin"], text.as_bytes());
            String::from_utf8(hash).unwrap().trim().to_string()
        };
        let stage = |hash: &str| format!("git update-index --cacheinfo 100644,{hash},file");
        let (seen, other) = (hash("seen\n"), hash("other\n"));
        sandbox.commit("file", "seen\n");
        sandbox.write("file", "mine\n");
        let question = to_undo(&sandbox, "file").unwrap();
        sandbox.git(&stage(&other).split(' ').skip(1).collect::<Vec<_>>());
        sandbox.git(&["config", "filter.slow.smudge", &format!("{} && cat", stage(&seen))]);
        let answer = to_undo(&sandbox, "file").unwrap();
        assert_eq!((&*question.content, &*answer.content), (&b"seen\n"[..], &b"other\n"[..]));
        assert!(answer.changes != question.changes);
    });
}

#[cfg(unix)]
#[test]
fn the_right_to_run_a_file_comes_back_only_if_it_changed() {
    use std::os::unix::fs::PermissionsExt;
    isolated("", &[], |sandbox| {
        let set =
            |name: &str, mode| fs::set_permissions(sandbox.root.join(name), PermissionsExt::from_mode(mode)).unwrap();
        for name in ["program", "gone program", "text", "changed text"] {
            sandbox.write(name, "content\n");
        }
        ["program", "gone program"].iter().for_each(|name| set(name, 0o755));
        sandbox.git(&["add", "."]);
        set("program", 0o644);
        set("text", 0o755);
        sandbox.write("changed text", "changed\n");
        fs::remove_file(sandbox.root.join("gone program")).unwrap();
        let may_run = |name| to_undo(&sandbox, name).unwrap().may_run;
        assert_eq!(
            ["program", "gone program", "text", "changed text"].map(may_run),
            [Some(true), Some(true), Some(false), None]
        );
    });
}

#[test]
fn what_cannot_be_undone_is_refused_with_the_reason() {
    isolated("", &[], |sandbox| {
        sandbox.commit("file", "text\n");
        sandbox.write("new", "only here\n");
        assert!(refusal(&sandbox, "new").contains("does not follow"));
        // An empty file would take its place.
        sandbox.git(&["add", "--intent-to-add", "new"]);
        assert!(refusal(&sandbox, "new").contains("nothing of it is staged or committed"));
        assert!(refusal(&sandbox, "\u{fffd}").contains("Unicode"));
        sandbox.commit("large", vec![b'a'; text::MAX_BYTES + 1]);
        sandbox.write("large", "small now\n");
        assert!(matches!(to_undo(&sandbox, "large"), Err(Failure::TooLarge)));
        assert_eq!(last_commit(&sandbox, "large"), Err(Failure::TooLarge));
        sandbox.commit("large", vec![b'a'; text::MAX_BYTES]);
        sandbox.write("large", "small now\n");
        assert_eq!(to_undo(&sandbox, "large").unwrap().content.len(), text::MAX_BYTES);

        let blob = String::from_utf8(sandbox.git(&["rev-parse", ":file"])).unwrap();
        let entries = format!("120000 {0} 0\tlink\n100644 {0} 2\tclash\n100644 {0} 3\tclash\n", blob.trim());
        sandbox.git_with_input(&["update-index", "--index-info"], entries.as_bytes());
        assert!(refusal(&sandbox, "link").contains("a link"));
        assert!(refusal(&sandbox, "clash").contains("in conflict"));
        let clash = last_commit(&sandbox, "clash");
        assert!(matches!(&clash, Err(Failure::Unsupported(reason)) if reason.contains("in conflict")), "{clash:?}");
    });
}

#[cfg(unix)]
#[test]
fn a_file_behind_a_link_is_not_the_one_that_git_knows() {
    isolated("", &[], |sandbox| {
        sandbox.commit("folder/file", "text\n");
        sandbox.write("elsewhere/file", "another\n");
        fs::remove_dir_all(sandbox.root.join("folder")).unwrap();
        std::os::unix::fs::symlink("elsewhere", sandbox.root.join("folder")).unwrap();
        assert!(refusal(&sandbox, "folder/file").contains("behind the link"));
        assert!(last_commit(&sandbox, "folder/file").is_err());
    });
}

#[test]
fn the_text_of_the_last_commit_is_there_whatever_is_staged() {
    isolated(HOSTILE, &[], |sandbox| {
        sandbox.write("new", "text\n");
        let reason = |name: &str| match last_commit(&sandbox, name) {
            Err(Failure::Unsupported(reason)) => reason,
            other => panic!("{other:?}"),
        };
        assert!(reason("new").contains("not in the last commit")); // There is no commit at all yet.
        sandbox.commit("a folder/[é]", "committed");
        sandbox.write("a folder/[é]", "staged\n");
        sandbox.apply_file("a folder/[é]", Side::Unstaged);
        fs::remove_file(sandbox.root.join("a folder/[é]")).unwrap();
        assert_eq!(last_commit(&sandbox, "a folder/[é]"), Ok("committed".into()));
        assert!(reason("a folder").contains("not in the last commit"));
        for data in [&b"\0"[..], b"\xff"] {
            sandbox.commit("data", data);
            assert!(reason("data").contains("no text"));
        }
    });
}

/// On Windows, Git is told to take both kinds of line endings for the same.
#[test]
fn line_endings_that_git_takes_for_the_same_are_no_difference() {
    isolated("", &[], |sandbox| {
        let (lf, crlf) = ("a\nb\n", "a\r\nb\r\n");
        for (setting, committed, now, expected) in [
            ("true", lf, lf, lf),
            ("true", lf, crlf, crlf),
            ("input", lf, crlf, crlf),
            ("input", lf, lf, lf),
            // Here Git calls every line changed, and so does the comparison.
            ("false", lf, crlf, lf),
            ("false", crlf, lf, crlf),
            // Both kinds in one file. What Git calls changed comes as it is in the commit.
            ("input", "a\nb\nc\nd\ne", "A\nb\r\nC\nnew\r\ne", "a\nb\r\nc\nd\ne"),
            ("input", "a\nb\nc\n", "b\r\nc\n", "a\r\nb\r\nc\n"),
            ("input", "a\nb\n", "0\na\r\nb\n", "a\r\nb\n"),
            ("input", "a\nb\nc\n", "a\nnew\nb\r\nC\n", "a\nb\r\nc\n"),
            ("false", "a\nb\n", "a\r\nb\n", "a\nb\n"),
            // Git compares no lines here, or says of none that it has changed. But the file is another one.
            ("input", "a\nb\nc\n", "a\nb\r\r\nc\n", "a\nb\nc\n"),
            ("false", "a\nb\nc\n", "a\nb\r\r\nc\n", "a\nb\nc\n"),
            ("input", "a\nb\n", "a\r\nb\nc", "a\r\nb\n"),
        ] {
            sandbox.git(&["config", "core.autocrlf", "false"]);
            sandbox.commit("file", committed);
            sandbox.git(&["config", "core.autocrlf", setting]);
            sandbox.write("file", now);
            assert_eq!(last_commit(&sandbox, "file"), Ok(expected.into()), "{setting} {now:?}");
        }
        sandbox.write(".gitattributes", "file -diff\n");
        sandbox.commit("file", "a\nb\n");
        sandbox.write("file", "a\r\nb");
        assert_eq!(last_commit(&sandbox, "file"), Ok("a\r\nb\r\n".into()));
    });
}
