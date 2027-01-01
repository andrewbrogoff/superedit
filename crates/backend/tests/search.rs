//! Searching the text of all files of a folder, compared with `git grep`.

mod support;

use proptest::prelude::*;
use protocol::{Event, Failure, FileMatches, Request, Response, ToUi};
use std::collections::BTreeMap;
use std::path::Path;
use std::{fs, process};
use support::{Interface, text_of};
use tempfile::tempdir;
use text::Query;

fn plain(text: &str) -> Query {
    Query { text: text.into(), case: true, ..Query::default() }
}

fn request(folder: &Path, query: Query, only: &str) -> Request {
    Request::Search { path: text_of(folder), query, only: only.into(), unsaved: Vec::new() }
}

/// What each message of one search brings, and its answer.
fn search(interface: &mut Interface, body: Request) -> (Vec<Vec<FileMatches>>, Result<Response, Failure>) {
    let id = interface.request(body);
    let answer = interface.answer(id);
    let mut messages = Vec::new();
    interface.news.retain(|event| match event {
        Event::Found { id: of, files } if *of == id => {
            messages.push(files.clone());
            false
        }
        _ => true,
    });
    (messages, answer)
}

/// Each line with its file and its number from 1, as `git grep -n` prints it.
fn places(messages: &[Vec<FileMatches>]) -> Vec<String> {
    let lines = |file: &FileMatches| {
        let place = |line: &text::Match| format!("{}:{}", file.path, line.start.line + 1);
        file.lines.iter().map(place).collect::<Vec<_>>()
    };
    messages.concat().iter().flat_map(lines).collect()
}

/// The paths with a line, each once and in the order in which they came.
fn paths(messages: &[Vec<FileMatches>]) -> Vec<String> {
    sizes(messages, |_| 1).into_iter().map(|(path, _)| path).collect()
}

/// The files in the order in which they came, each with the sum of something over its lines. The lines of one file can come in
/// several messages.
fn sizes(messages: &[Vec<FileMatches>], size: impl Fn(&text::Match) -> usize) -> Vec<(String, usize)> {
    let mut files: Vec<(String, usize)> = Vec::new();
    for file in messages.concat() {
        if files.last().is_none_or(|(path, _)| *path != file.path) {
            files.push((file.path, 0));
        }
        files.last_mut().unwrap().1 += file.lines.iter().map(&size).sum::<usize>();
    }
    files
}

/// Makes these files with the same text, and searches for a word of it.
fn found_in(folder: &Path, names: &[&str], only: &str) -> (Vec<String>, Result<Response, Failure>) {
    for name in names {
        fs::create_dir_all(folder.join(name).parent().unwrap()).unwrap();
        fs::write(folder.join(name), "a needle\n").unwrap();
    }
    let (mut interface, end) = Interface::with_backend();
    let (messages, answer) = search(&mut interface, request(folder, plain("needle"), only));
    interface.end(end);
    (paths(&messages), answer)
}

fn all_searched() -> Result<Response, Failure> {
    Ok(Response::Searched { left_out: Vec::new(), unread: 0, more: false })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 50, failure_persistence: None, ..ProptestConfig::default() })]

    /// Git counts only LF as the end of a line. The folders have other letters than the files, also for a system that takes `A` for `a`.
    #[test]
    fn the_lines_are_those_that_git_finds(
        files in prop::collection::btree_map("([XY.]{1,2}/){0,2}[.]?[abé_]{1,2}", "([aAb_1$#!. ]{0,6}(\n|\r\n)?){0,8}", 1..8),
        wanted in "[aAb_1$#!. ]{1,3}",
        case: bool,
        words: bool,
    ) {
        let files: BTreeMap<_, _> = files.into_iter().filter(|(name, _)| !name.contains("./")).collect();
        let directory = tempdir().unwrap();
        let folder = directory.path();
        // From the last to the first, because some systems list a folder in the order in which its files were made.
        for (name, text) in files.iter().rev() {
            fs::create_dir_all(folder.join(name).parent().unwrap()).unwrap();
            fs::write(folder.join(name), text).unwrap();
        }
        let query = Query { text: wanted, case, words, regex: false };
        let mut git = process::Command::new("git");
        git.args(["-c", "core.quotePath=false", "grep", "--no-index", "--exclude-standard", "--no-color", "-n", "-a", "-F"]);
        git.args(query.words.then_some("-w")).args((!query.case).then_some("-i")).current_dir(folder);
        let output = git.args(["-e", &query.text]).output().unwrap();
        prop_assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
        let printed = String::from_utf8(output.stdout).unwrap();
        let place = |line: &str| line.splitn(3, ':').take(2).collect::<Vec<_>>().join(":");
        let mut expected: Vec<_> = printed.split_terminator('\n').map(place).collect();
        expected.sort();

        let (mut interface, end) = Interface::with_backend();
        let (messages, answer) = search(&mut interface, request(folder, query, ""));
        interface.end(end);
        prop_assert_eq!(answer, all_searched());
        // Each folder by its names, so the list in the window only grows at its end.
        let found = paths(&messages);
        prop_assert!(found.is_sorted_by_key(|path| path.split('/').collect::<Vec<_>>()), "{:?}", found);
        let mut places = places(&messages);
        places.sort();
        prop_assert_eq!(places, expected);
    }
}

#[test]
fn only_in_names_the_files_and_folders_to_search() {
    let names = [
        "crates/text/lib.rs",
        "crates/ui/notes.md",
        "crates/ui/src/lib.rs",
        "docs/crates/ui/more.md",
        "docs/target/old.md",
        "lit.rs/docs.md",
        "main.rs",
        "target/out.rs",
    ];
    let directory = tempdir().unwrap();
    let folder = directory.path();
    for (only, expected) in [
        ("", &names[..]),
        (" , ,", &names),
        // As `rg -g` reads it: a `*` in the last part names files, and a `/` at the end names folders.
        ("*.rs", &[names[0], names[2], names[6], names[7]]),
        ("*.rs/", &[names[5]]),
        ("lit.*", &[]),
        // What is left out goes with all that is in it.
        ("!lit.*", &[names[0], names[1], names[2], names[3], names[4], names[6], names[7]]),
        ("!crates/*", &names[3..]),
        ("crates/ui", &[names[1], names[2]]),
        // As it is typed on Windows, and as a shell completes it.
        (r"crates\ui", &[names[1], names[2]]),
        ("crates/ui/", &[names[1], names[2]]),
        ("./crates/ui", &[names[1], names[2]]),
        ("/crates/ui/", &[names[1], names[2]]),
        // A comma between `{` and `}` is part of the pattern.
        ("*.{rs,txt}, !crates", &[names[6], names[7]]),
        ("docs/{target,crates}", &[names[3], names[4]]),
        ("ui", &[names[1], names[2], names[3]]),
        ("!target", &[names[0], names[1], names[2], names[3], names[5], names[6]]),
        ("*.rs, !target", &[names[0], names[2], names[6]]),
        ("!target,*.rs", &[names[0], names[2], names[6]]),
        ("notes.md,docs/target, main.*", &[names[1], names[4], names[6]]),
        ("!crates/ui/src, !*.md", &[names[0], names[6], names[7]]),
        // With a `/`, a path counts from the searched folder on.
        ("ui/src", &[]),
        ("nothing", &[]),
    ] {
        assert_eq!(
            found_in(folder, &names, only),
            (expected.iter().map(|name| name.to_string()).collect(), all_searched()),
            "{only}"
        );
    }
    let (found, answer) = found_in(folder, &names, "*.rs, [");
    assert!(found.is_empty(), "{found:?}");
    let reason =
        "\u{201c}Only in\u{201d} cannot be read: error parsing glob '[': unclosed character class; missing ']'";
    assert_eq!(answer, Err(Failure::Unsupported(reason.into())));
}

/// The tree gives the folder that was chosen, and that folder is meant, whatever its name is.
#[test]
fn a_path_that_is_there_is_meant_letter_for_letter() {
    let names = [
        "!top/a",
        "#other.bak",
        "#x",
        "a, b/a",
        "ab/a",
        "app/[...slug]/a",
        "app/[id]/a",
        "app/a/a",
        "app/a,b/a",
        "app/d/a",
        "app/i/a",
        "app/x/a",
        "app/{x}/a",
        "a}/a",
        "b{/a",
        "packages/web/src/a",
        "src/a",
    ];
    let directory = tempdir().unwrap();
    let folder = directory.path();
    let but = |left_out: &str| names.iter().copied().filter(|name| *name != left_out).collect::<Vec<_>>();
    for (only, expected) in [
        ("/src/", vec!["src/a"]),
        ("/a}/, /b{/", vec!["a}/a", "b{/a"]),
        ("/b{/, /a}/", vec!["a}/a", "b{/a"]),
        ("/app/[id]/", vec!["app/[id]/a"]),
        (" /app/[id]", vec!["app/[id]/a"]),
        ("/app/[id]/a", vec!["app/[id]/a"]),
        ("/app/[...slug]/", vec!["app/[...slug]/a"]),
        ("/app/{x}/", vec!["app/{x}/a"]),
        ("/app/a,b/", vec!["app/a,b/a"]),
        ("/a, b/", vec!["a, b/a"]),
        ("!/a, b/", but("a, b/a")),
        ("/#x", vec!["#x"]),
        ("#x", vec!["#x"]),
        ("#*.bak", vec!["#other.bak"]),
        ("!#x", but("#x")),
        ("/!top/", vec!["!top/a"]),
        ("!/!top/", but("!top/a")),
        ("!/app/[id]/", but("app/[id]/a")),
        ("/app/[id]/, /src", vec!["app/[id]/a", "src/a"]),
        // Without the `/` at its start, it is a pattern as before.
        ("app/[id]", vec!["app/d/a", "app/i/a"]),
        ("src", vec!["packages/web/src/a", "src/a"]),
        ("/app/[a-z]", vec!["app/a/a", "app/d/a", "app/i/a", "app/x/a"]),
    ] {
        let expected: Vec<_> = expected.iter().map(|name| name.to_string()).collect();
        assert_eq!(found_in(folder, &names, only), (expected, all_searched()), "{only}");
    }
}

/// Windows allows none of these signs in a name.
#[cfg(unix)]
#[test]
fn a_path_with_any_sign_of_a_pattern_is_meant_letter_for_letter() {
    let names = ["a/b/a", r"a\b/a", "end /a", "end/a", "st*r/a", "star/a", "wh?t/a", "what/a"];
    let directory = tempdir().unwrap();
    let folder = directory.path();
    for (only, expected) in [
        ("/st*r/", "st*r/a"),
        // A `*` in a name that is there is no pattern for files.
        ("/st*r", "st*r/a"),
        ("/wh?t/", "wh?t/a"),
        (r"/a\b/", r"a\b/a"),
        ("/end /", "end /a"),
        // Typed as on Windows, it is the folder in the folder.
        (r"a\b", "a/b/a"),
    ] {
        assert_eq!(found_in(folder, &names, only), (vec![expected.to_string()], all_searched()), "{only}");
    }
}

/// A working copy that `git worktree add` has made below the folder holds every line once more.
#[test]
fn ignored_files_and_other_copies_of_the_code_are_not_searched() {
    let directory = tempdir().unwrap();
    let folder = directory.path();
    fs::write(folder.join(".gitignore"), "/build\n").unwrap();
    let names = ["build/copy/file", "build/out", "copy/file", "copy/rest/commondir", "src/build"];
    for copy in ["build/copy", "copy"] {
        fs::create_dir_all(folder.join(copy)).unwrap();
        fs::write(folder.join(copy).join(".git"), "gitdir: rest\n").unwrap();
    }
    assert_eq!(found_in(folder, &names, ""), (vec!["src/build".into()], all_searched()));
    // Naming it does not bring it back.
    assert_eq!(found_in(folder, &names, "build/out, copy"), (Vec::new(), all_searched()));
}

#[test]
fn files_that_are_no_text_or_too_large_are_counted_and_not_searched() {
    let directory = tempdir().unwrap();
    let folder = directory.path();
    // A single line.
    let large = format!("{}needle ", " ".repeat(text::MAX_BYTES - 6));
    fs::write(folder.join("full"), &large[..text::MAX_BYTES]).unwrap();
    fs::write(folder.join("large"), &large).unwrap();
    // A zero near the start stops the read before the size limit.
    fs::File::create(folder.join("data")).unwrap().set_len(large.len() as u64).unwrap();
    fs::write(folder.join("data at the end"), format!("needle{}\0", " ".repeat(10_000))).unwrap();
    fs::write(folder.join("latin"), b"needle \xff").unwrap();
    let utf_16: Vec<u8> = "\u{feff}needle".encode_utf16().flat_map(u16::to_le_bytes).collect();
    fs::write(folder.join("utf-16"), utf_16).unwrap();
    let (found, answer) = found_in(folder, &["text"], "");
    assert_eq!(found, ["full", "text"]);
    let left_out = vec![("larger than 8 MiB".into(), 1), ("not text in UTF-8".into(), 4)];
    assert_eq!(answer, Ok(Response::Searched { left_out, unread: 0, more: false }));
}

/// As the window has it: the mark is the first sign of the text, and the first line begins behind it.
#[test]
fn a_file_with_the_mark_of_utf_8_is_searched_from_behind_it() {
    let directory = tempdir().unwrap();
    let folder = directory.path();
    fs::write(folder.join("marked"), "\u{feff}needle\n").unwrap();
    let (mut interface, end) = Interface::with_backend();
    let query = Query { text: "^needle".into(), regex: true, ..Query::default() };
    let (messages, _) = search(&mut interface, request(folder, query, ""));
    let starts = |file: &FileMatches| file.lines.iter().map(|line| line.start.utf16).collect::<Vec<_>>();
    assert_eq!(messages.concat().iter().flat_map(starts).collect::<Vec<_>>(), [1]);
    interface.end(end);
}

/// Opening a pipe that nobody writes to waits for ever, and a device never ends.
#[cfg(unix)]
#[test]
fn only_files_that_can_be_opened_are_searched() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let directory = tempdir().unwrap();
    let folder = directory.path();
    let _open_again = support::OpenAgain(folder);
    assert!(process::Command::new("mkfifo").arg(folder.join("pipe")).status().unwrap().success());
    for (target, link) in [("text", "link"), ("pipe", "link to pipe"), ("/dev/zero", "zero"), (".", "endless")] {
        symlink(target, folder.join(link)).unwrap();
    }
    fs::write(folder.join("closed"), "needle").unwrap();
    fs::set_permissions(folder.join("closed"), fs::Permissions::from_mode(0o000)).unwrap();
    // A folder that the walk cannot read is counted by itself.
    fs::create_dir(folder.join("shut")).unwrap();
    fs::set_permissions(folder.join("shut"), fs::Permissions::from_mode(0o000)).unwrap();
    let (found, answer) = found_in(folder, &["text"], "");
    assert_eq!(found, ["link", "text"]);
    let left_out = vec![("could not be read".into(), 1)];
    assert_eq!(answer, Ok(Response::Searched { left_out, unread: 1, more: false }));
    // Nothing is found behind a link to a folder, such as one that was chosen in the tree. The answer says why.
    for only in ["/endless/", "/endless/text, /text"] {
        let (found, answer) = found_in(folder, &["text"], only);
        let reason =
            "\u{201c}Only in\u{201d} names a link to a folder, and what is behind such a link is not searched.";
        assert_eq!((found, answer), (Vec::new(), Err(Failure::Unsupported(reason.into()))), "{only}");
    }
    // A link to a file is searched, and what is left out can be anything.
    assert_eq!(found_in(folder, &["text"], "/link, !/endless/").0, ["link"]);
}

/// The panel says how many folders were not read. Those in which nothing was looked for are none of its business.
#[cfg(unix)]
#[test]
fn a_folder_that_is_not_read_counts_only_where_files_are_wanted() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempdir().unwrap();
    let folder = directory.path();
    let _open_again = support::OpenAgain(folder);
    for shut in ["src/shut", "other/shut"] {
        fs::create_dir_all(folder.join(shut)).unwrap();
        fs::set_permissions(folder.join(shut), fs::Permissions::from_mode(0o000)).unwrap();
    }
    // Its rules are too long to be read, so nothing in it is.
    fs::create_dir_all(folder.join("long/deep")).unwrap();
    fs::write(folder.join("long/.gitignore"), "#".repeat((256 << 10) + 1)).unwrap();
    for (only, unread) in [
        ("", 3),
        ("/src/", 1),
        ("/src/shut/", 1),
        ("/src/a", 0),
        ("/src/a, /other", 1),
        // The folder that is wanted is in one that is not read.
        ("/long/deep/", 1),
        ("/src2", 0),
        ("!other", 2),
        ("!src/*", 2),
        ("!shut/", 1),
        // What is left out are other names, and none of them is one of these folders.
        ("!_*", 3),
        ("!long/_*", 3),
        ("*.rs, !_*", 3),
        ("!other, !src/shut, !long", 0),
        ("/src/, !/src/shut", 0),
        // Such a file can be anywhere.
        ("*.rs", 3),
        ("/src/, *.rs", 3),
        ("shut", 3),
    ] {
        let answer = found_in(folder, &["src/a", "src2/a"], only).1;
        assert_eq!(answer, Ok(Response::Searched { left_out: Vec::new(), unread, more: false }), "{only}");
    }
}

/// Found by the fuzz target `only_in`. What could not be read in the searched folder itself would not have been counted.
#[test]
fn leaving_out_all_folders_does_not_leave_out_the_searched_one() {
    let folder = tempdir().unwrap();
    let only = backend::only_in(folder.path().to_str().unwrap(), "!*/").unwrap();
    assert!(only.takes("file") && only.may_take_below(Path::new("")) && !only.may_take_below(Path::new("sub")));
}

#[test]
fn a_search_ends_at_10_000_lines() {
    let directory = tempdir().unwrap();
    let folder = directory.path();
    fs::write(folder.join("a"), "x\n".repeat(10_000 - 1)).unwrap();
    fs::write(folder.join("b"), "x\ny\n").unwrap();
    fs::write(folder.join("d"), "y\n").unwrap();
    let (mut interface, end) = Interface::with_backend();
    let mut found = |folder| {
        let (messages, answer) = search(&mut interface, request(folder, plain("x"), ""));
        (sizes(&messages, |_| 1), answer)
    };
    let all = vec![("a".into(), 10_000 - 1), ("b".into(), 1)];
    assert_eq!(found(folder), (all.clone(), all_searched()));
    // One line more is left out, and files without any come after it.
    fs::write(folder.join("c"), "x\n").unwrap();
    assert_eq!(found(folder), (all, Ok(Response::Searched { left_out: Vec::new(), unread: 0, more: true })));
    fs::write(folder.join("b"), "x\n".repeat(10_000 + 1)).unwrap();
    assert_eq!(found(folder).0[1], ("b".into(), 1));
    // The one line more is all that tells.
    ["a", "c"].iter().for_each(|name| fs::remove_file(folder.join(name)).unwrap());
    let most = vec![("b".into(), 10_000)];
    assert_eq!(found(folder), (most, Ok(Response::Searched { left_out: Vec::new(), unread: 0, more: true })));
    interface.end(end);
}

/// Lines of 250 letters, two bytes each, fill the memory of the window before there are 10,000 of them.
#[test]
fn a_search_ends_at_4_mib_of_lines() {
    let directory = tempdir().unwrap();
    let folder = directory.path();
    let line = format!("{}\n", "é".repeat(300));
    // The names of the files with lines count too: without the 304 bytes of the first two, another long line would fit. And with the
    // two bytes of the third, its short lines fit exactly.
    let (first, second, third) = ("l".repeat(200), "m".repeat(104), "nn".to_string());
    let long = (4 << 20) - 200 - 5000 * 500 - 104 - 500;
    assert_eq!(long % 500, 0);
    fs::write(folder.join(&first), line.repeat(5000)).unwrap();
    fs::write(folder.join(&second), line.repeat(long / 500)).unwrap();
    fs::write(folder.join(&third), "é\n".repeat(1000)).unwrap();
    fs::write(folder.join("a".repeat(200)), "nothing").unwrap();
    let (mut interface, end) = Interface::with_backend();
    let (messages, answer) = search(&mut interface, request(folder, plain("é"), ""));
    assert_eq!(answer, Ok(Response::Searched { left_out: Vec::new(), unread: 0, more: true }));
    assert_eq!(sizes(&messages, |line| line.text.len()), [(first, 5000 * 500), (second, long), (third, 498)]);
    interface.end(end);
}

/// A sign like this needs six bytes in a message, so 250 of them make a line of 1.5 KiB.
#[test]
fn many_lines_come_in_messages_of_at_most_256_kib() {
    let directory = tempdir().unwrap();
    let folder = directory.path();
    let line = "\u{1}".repeat(250);
    let place = text::Point { line: 1000, utf16: 0 };
    let found = text::Match { start: place, end: text::Point { utf16: 1, ..place }, text: line.clone(), cut: 0 };
    // After the file, quotes and comma, the lines and name together fill exactly 255 KiB.
    let room = (255 << 10) - 21 - 3;
    let bytes = serde_json::to_string(&found).unwrap().len() + 1;
    let (fit, name) = (room / bytes, "b".repeat(room % bytes));
    fs::write(folder.join("a"), "\u{1}").unwrap();
    // The numbers of all its lines are as long.
    fs::write(folder.join(&name), "\n".repeat(1000) + &format!("{line}\n").repeat(2 * fit)).unwrap();
    fs::write(folder.join("c"), "\u{1}\n\u{1}").unwrap();
    let (mut interface, end) = Interface::with_backend();
    let (messages, answer) = search(&mut interface, request(folder, plain("\u{1}"), ""));
    assert_eq!(answer, all_searched());
    let size = |files: &Vec<FileMatches>| {
        serde_json::to_vec(&ToUi::Event(Event::Found { id: u64::MAX, files: files.clone() })).unwrap().len()
    };
    // The first file is sent at once, so that the window shows something. After it, a message waits until it is full.
    let lines: Vec<_> = messages.iter().map(|files| (sizes(std::slice::from_ref(files), |_| 1), size(files))).collect();
    let part = |path: &str, lines| vec![(path.to_string(), lines)];
    assert_eq!(lines[0].0, part("a", 1));
    for (files, size) in &lines[1..3] {
        assert_eq!((files, (254 << 10..=256 << 10).contains(size)), (&part(&name, fit), true), "{size}");
    }
    // The first line of the last file does not fit, and a file without lines would be one with unsaved text.
    assert_eq!(lines[3..].iter().map(|(files, _)| files).collect::<Vec<_>>(), [&part("c", 2)]);
    interface.end(end);
}

/// The interface searches those itself, and learns here whether they are among the files to search and where their lines belong.
#[test]
fn a_file_with_unsaved_text_comes_without_lines() {
    let directory = tempdir().unwrap();
    let folder = directory.path();
    let unsaved = ["b", "c", "out/e", "gone"].map(String::from).to_vec();
    for name in ["a", "b", "out/e"] {
        fs::create_dir_all(folder.join(name).parent().unwrap()).unwrap();
        fs::write(folder.join(name), "needle").unwrap();
    }
    fs::write(folder.join("c"), "nothing").unwrap();
    let mut expected = vec![("a".to_owned(), 1), ("b".to_owned(), 0), ("c".to_owned(), 0)];
    // Enough small files to notice a message per file even on a slow machine.
    for name in ('d'..='z').map(|letter| letter.to_string()) {
        fs::write(folder.join(&name), "needle").unwrap();
        expected.push((name, 1));
    }
    let (mut interface, end) = Interface::with_backend();
    let body = Request::Search { path: text_of(folder), query: plain("needle"), only: "!out".into(), unsaved };
    let start = std::time::Instant::now();
    let (messages, answer) = search(&mut interface, body);
    // Only the first and last small messages can go at once. In between, at most one goes every 100 ms.
    assert!(messages.len() as u128 <= 2 + start.elapsed().as_millis() / 100);
    assert_eq!(sizes(&messages, |_| 1), expected);
    assert_eq!(answer, all_searched());
    interface.end(end);
}

#[test]
fn what_cannot_be_searched_for_says_why() {
    let directory = tempdir().unwrap();
    let folder = directory.path();
    fs::write(folder.join("file"), "a").unwrap();
    let (mut interface, end) = Interface::with_backend();
    let mut answer = |folder: &Path, query| search(&mut interface, request(folder, query, ""));
    let regex = |text| Query { regex: true, ..plain(text) };
    let wrong = "This is not a valid regular expression: unclosed group";
    assert_eq!(answer(folder, regex("(a")), (Vec::new(), Err(Failure::Unsupported(wrong.into()))));
    let large = Err(Failure::Unsupported("This is too large to search for".into()));
    assert_eq!(answer(folder, regex(r"\w{1000}")), (Vec::new(), large));
    let gone = folder.join("gone");
    let (found, reason) = answer(&gone, plain("a"));
    assert!(found.is_empty(), "{found:?}");
    assert!(matches!(&reason, Err(Failure::Failed(reason)) if reason.starts_with(&text_of(&gone))), "{reason:?}");
    // An empty field searches nothing, which is how the interface ends a search.
    assert_eq!(answer(&gone, plain("")), (Vec::new(), all_searched()));
    assert_eq!(answer(folder, regex("a|b")).0.len(), 1);
    interface.end(end);
}

/// The searched folder is another copy of a repository, and the file that says where the rest is can only be read once somebody
/// writes it.
#[cfg(unix)]
fn blocked_search(interface: &mut Interface, folder: &Path) -> (u64, fs::File) {
    fs::write(folder.join(".git"), format!("gitdir: {}", text_of(folder))).unwrap();
    fs::write(folder.join("file"), "needle").unwrap();
    let rest = folder.join("commondir");
    assert!(process::Command::new("mkfifo").arg(&rest).status().unwrap().success());
    let id = interface.request(request(folder, plain("needle"), ""));
    // This returns when the search begins to read, so it is not over.
    (id, fs::OpenOptions::new().write(true).open(&rest).unwrap())
}

#[cfg(unix)]
#[test]
fn only_opening_a_different_folder_ends_the_search() {
    let other = tempdir().unwrap();
    for same in [true, false] {
        let folder = tempdir().unwrap();
        let (mut interface, end) = Interface::with_backend();
        interface.open(folder.path(), false);
        let (id, writer) = blocked_search(&mut interface, folder.path());
        // Trust can also start Git. Only the search should wait for this pipe.
        fs::remove_file(folder.path().join("commondir")).unwrap();
        interface.open(if same { folder.path() } else { other.path() }, true);
        drop(writer);
        if same {
            assert_eq!(interface.answer(id), all_searched());
            assert!(interface.news.iter().any(|event| {
                matches!(event, Event::Found { id: of, files } if *of == id && files.iter().any(|file| file.path == "file"))
            }));
        } else {
            assert_eq!(interface.answer(id), Err(Failure::Stale));
            assert!(!interface.news.iter().any(|event| matches!(event, Event::Found { .. })));
        }
        interface.end(end);
    }
}

#[cfg(unix)]
#[test]
fn a_long_search_holds_up_no_other_request_and_a_new_one_ends_it() {
    let folder = tempdir().unwrap();
    let other = tempdir().unwrap();
    let (mut interface, end) = Interface::with_backend();
    let (first, writer) = blocked_search(&mut interface, folder.path());
    // No save here: it waits for the disk, which can take a minute on a busy computer.
    fs::write(other.path().join("new"), "needle").unwrap();
    let (messages, answer) = search(&mut interface, request(other.path(), plain("needle"), ""));
    assert_eq!((places(&messages), answer), (vec!["new:1".into()], all_searched()));
    assert!(!interface.is_answered(first));
    drop(writer);
    assert_eq!(interface.answer(first), Err(Failure::Stale));
    assert!(!interface.has_news());
    interface.end(end);
}
