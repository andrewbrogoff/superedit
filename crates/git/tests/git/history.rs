//! Local history: what is recorded and what is not, who can read it, and that every version comes back as it was.

use crate::sandbox::{Sandbox, isolated};
use git::History;
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use protocol::{Failure, Version};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, thread};

impl Sandbox {
    fn state(&self) -> PathBuf {
        self.home.join("state")
    }

    fn history(&self) -> History {
        History::open(&self.state(), &self.opened).unwrap()
    }

    fn record(&self) {
        self.history().record().unwrap();
    }

    /// The only store that there is.
    fn store(&self) -> PathBuf {
        let all = fs::read_dir(self.state().join("history")).unwrap().map(|entry| entry.unwrap().path());
        let stores: Vec<_> = all.filter(|path| path.is_dir()).collect();
        assert_eq!(stores.len(), 1);
        stores[0].clone()
    }

    fn store_git(&self, arguments: &[&str]) -> String {
        let store = self.store();
        let printed = self.git(&[&["--git-dir", store.to_str().unwrap()], arguments].concat());
        String::from_utf8_lossy(&printed).into_owned()
    }

    /// Everything in the store: all contents, names and recordings, also those that nothing leads to.
    fn everything(&self) -> String {
        self.store_git(&["cat-file", "--batch-all-objects", "--batch"])
    }

    /// The names in the last recording.
    fn recorded(&self) -> Vec<String> {
        let listing = self.store_git(&["ls-tree", "-r", "-z", "--name-only", "HEAD"]);
        listing.split_terminator('\0').map(String::from).collect()
    }

    /// The contents of a file over time, the newest first.
    fn contents(&self, name: &str) -> Vec<Vec<u8>> {
        self.contents_in(&self.history(), name)
    }

    fn contents_in(&self, history: &History, name: &str) -> Vec<Vec<u8>> {
        let versions = history.versions(&self.path(name), None).unwrap();
        versions.iter().map(|version| history.read(&version.at, &version.path).unwrap()).collect()
    }

    fn deleted(&self) -> Vec<String> {
        self.history().deleted().unwrap().into_iter().map(|file| file.path).collect()
    }
}

#[test]
fn earlier_versions_and_deleted_files_come_back() {
    isolated("", &[], |sandbox| {
        let history = sandbox.history();
        assert_eq!((history.versions(&sandbox.path("a"), None), history.deleted()), (Ok(vec![]), Ok(vec![])));
        sandbox.commit("a", "first\n");
        sandbox.commit("folder/b", "b\n");
        sandbox.record();
        sandbox.write("a", "other\n");
        sandbox.record();
        sandbox.record();
        assert_eq!(sandbox.contents("a"), [b"other\n", b"first\n"]);
        assert_eq!(sandbox.store_git(&["rev-list", "--count", "HEAD"]), "2\n", "nothing had changed the third time");

        // The project's Git still lists both, because their deletion is not committed.
        fs::remove_file(sandbox.root.join("folder/b")).unwrap();
        sandbox.record();
        fs::remove_file(sandbox.root.join("a")).unwrap();
        sandbox.record();
        let deleted = history.deleted().unwrap();
        let paths: Vec<_> = deleted.iter().map(|file| &file.path).collect();
        assert_eq!(paths, [&sandbox.path("a"), &sandbox.path("folder/b")], "the last one first");
        let Version { at, time, path } = &deleted[0];
        assert_eq!(history.read(at, path).unwrap(), b"other\n");
        assert_eq!(format!("{time}\n"), sandbox.store_git(&["log", "-1", "--format=%ct"]));

        // It is back, but not recorded yet.
        sandbox.write("a", "again\n");
        assert_eq!(sandbox.deleted(), [sandbox.path("folder/b")]);
        // It comes back and goes again. Its last version counts, and it is listed once.
        sandbox.record();
        fs::remove_file(sandbox.root.join("a")).unwrap();
        sandbox.record();
        assert_eq!(sandbox.deleted(), [sandbox.path("a"), sandbox.path("folder/b")]);
        assert_eq!(history.read(&history.deleted().unwrap()[0].at, path).unwrap(), b"again\n");

        // A folder takes the place of one file, and a file that of the other one's folder.
        sandbox.write("a/inside", "not a version of the file\n");
        fs::remove_dir(sandbox.root.join("folder")).unwrap();
        sandbox.write("folder", "a file\n");
        sandbox.record();
        assert_eq!(sandbox.recorded(), ["a/inside", "folder"]);
        assert_eq!(sandbox.deleted(), [sandbox.path("a"), sandbox.path("folder/b")]);
        assert_eq!(sandbox.contents("a"), [&b"again\n"[..], b"other\n", b"first\n"]);
    });
}

#[test]
fn a_name_after_a_rename_is_read_as_part_of_its_own_change() {
    isolated("", &[], |sandbox| {
        let name = if cfg!(windows) { "z old file" } else { "z\told\n:100644 100755 a a R100" };
        sandbox.write("a source", "moves");
        sandbox.write(name, "gone");
        sandbox.record();
        let history = sandbox.history();
        let path = sandbox.path(name);
        let before = history.versions(&path, None).unwrap();
        fs::rename(sandbox.root.join("a source"), sandbox.root.join("b destination")).unwrap();
        fs::remove_file(&path).unwrap();
        sandbox.record();
        let deleted = history.deleted().unwrap();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].at, before[0].at);
        assert_eq!(deleted[0].path, path);
        assert_eq!(history.read(&deleted[0].at, &path).unwrap(), b"gone");
    });
}

#[test]
fn a_file_that_got_another_name_and_a_link_are_not_listed_as_deleted() {
    isolated("", &[], |sandbox| {
        sandbox.write("old", "text\n");
        sandbox.write("changed", "one\n");
        sandbox.write("package/__init__.py", "");
        #[cfg(unix)]
        std::os::unix::fs::symlink("old", sandbox.root.join("link")).unwrap();
        sandbox.record();
        fs::rename(sandbox.root.join("old"), sandbox.root.join("new")).unwrap();
        // With another text, nobody knows that it is the same file.
        fs::remove_file(sandbox.root.join("changed")).unwrap();
        sandbox.write("renamed and changed", "two\n");
        // Empty files are all the same, so one that comes says nothing about one that goes.
        fs::remove_dir_all(sandbox.root.join("package")).unwrap();
        sandbox.write("other/__init__.py", "");
        let _ = fs::remove_file(sandbox.root.join("link"));
        sandbox.record();
        let gone = [sandbox.path("changed"), sandbox.path("package/__init__.py")];
        assert_eq!(sandbox.deleted(), gone);
        // Under its new name it can go.
        fs::remove_file(sandbox.root.join("new")).unwrap();
        sandbox.record();
        assert_eq!(sandbox.deleted(), [&[sandbox.path("new")], &gone[..]].concat());
        // The last time that a name went counts. Then it only got another name, so the time before says nothing any more.
        sandbox.write("new", "again\n");
        sandbox.record();
        fs::rename(sandbox.root.join("new"), sandbox.root.join("newer")).unwrap();
        sandbox.record();
        assert_eq!(sandbox.deleted(), gone);
    });
}

/// At the top of a disk the user's private trash counts, but a shared one needs the sticky bit.
#[cfg(target_os = "linux")]
#[test]
fn only_the_trash_is_left_out_of_the_recording() {
    isolated("", &[], |sandbox| {
        if sandbox.root.join(".Trash").is_dir() {
            return sandbox.record();
        }
        sandbox.write(".Trash-0/files/gone", "deleted");
        sandbox.write(".Trash/0/files/example", "kept");
        // Run this same test in a private mount namespace where the project is a disk and our user is 0.
        let mount = r#"mount --bind "$0" "$0" && exec setpriv --bounding-set=-all --inh-caps=-all "$@""#;
        let status = std::process::Command::new("unshare")
            .args(["--user", "--map-root-user", "--mount", "sh", "-c", mount])
            .arg(&sandbox.root)
            .args(std::env::args_os())
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(sandbox.recorded(), [".Trash/0/files/example"]);
    });
}

/// The backend writes it. A link is not made again as a file.
#[test]
fn a_file_that_is_gone_is_known_with_its_place_its_content_and_its_right_to_run() {
    isolated("", &[], |sandbox| {
        sandbox.write("deep/in/script", "#!/bin/sh\n");
        sandbox.write("picture", [0, 159, 146, 150]);
        #[cfg(unix)]
        {
            let script = sandbox.root.join("deep/in/script");
            fs::set_permissions(script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink("picture", sandbox.root.join("link")).unwrap();
        }
        sandbox.record();
        let history = sandbox.history();
        #[cfg(unix)]
        let link = history.versions(&sandbox.path("link"), None).unwrap().remove(0);
        for name in ["deep", "picture", "link"] {
            let path = sandbox.root.join(name);
            let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
        }
        sandbox.record();
        let deleted = history.deleted().unwrap();
        let gone = |name: &str| {
            let Version { at, path, .. } = deleted.iter().find(|file| file.path.ends_with(name)).unwrap();
            history.gone(at, path).unwrap()
        };
        let root = fs::canonicalize(&sandbox.root).unwrap();
        assert_eq!(fs::canonicalize(history.root()).unwrap(), root);
        assert_eq!(gone("script"), (history.root().join("deep/in/script"), b"#!/bin/sh\n".to_vec(), cfg!(unix)));
        assert_eq!(gone("picture"), (history.root().join("picture"), vec![0, 159, 146, 150], false));
        #[cfg(unix)]
        assert_eq!(history.gone(&link.at, &link.path), Err(Failure::Unsupported("it was a link".into())));
    });
}

/// A recording can run while a save is on its way, and that can take a while on a slow disk.
#[test]
fn what_a_save_of_ours_writes_on_its_way_is_not_recorded() {
    isolated("", &[], |sandbox| {
        let mine = [".area.py.superedit-", ".area.py.superedit-01", ".area.py.superedit-x", "area.py.superedit-0"];
        for name in [".area.py.superedit-0", "deep/.area.py.superedit-12"].into_iter().chain(mine) {
            sandbox.write(name, "text\n");
        }
        sandbox.record();
        assert_eq!(sandbox.recorded(), mine, "names that only look similar are the user's own");
    });
}

/// Then the first entry of the list always shows something.
#[test]
fn versions_that_hold_the_text_in_the_window_are_left_out() {
    isolated("", &[], |sandbox| {
        for text in ["one\n", "two\n", "one\n", "three\r\n"] {
            sandbox.write("a", text);
            sandbox.record();
        }
        let history = sandbox.history();
        let texts = |text| {
            let versions = history.versions(&sandbox.path("a"), text).unwrap();
            let read =
                |version: &Version| String::from_utf8(history.read(&version.at, &version.path).unwrap()).unwrap();
            versions.iter().map(read).collect::<Vec<_>>()
        };
        assert_eq!(texts(None), ["three\r\n", "one\n", "two\n", "one\n"]);
        assert_eq!(texts(Some("one\n")), ["three\r\n", "two\n"]);
        assert_eq!(texts(Some("three\r\n")), ["one\n", "two\n", "one\n"]);
        assert_eq!(texts(Some("three\n")).len(), 4, "another line ending is another text");
        assert_eq!(texts(Some("")).len(), 4);
    });
}

/// It is recorded, so that the right comes back with the file. But the list would show the same text twice.
#[cfg(unix)]
#[test]
fn a_change_of_only_the_right_to_run_a_file_is_no_version() {
    use std::os::unix::fs::PermissionsExt;
    isolated("", &[], |sandbox| {
        sandbox.write("script", "echo\n");
        sandbox.record();
        fs::set_permissions(sandbox.root.join("script"), fs::Permissions::from_mode(0o755)).unwrap();
        sandbox.record();
        assert_eq!(sandbox.store_git(&["rev-list", "--count", "HEAD"]), "2\n");
        assert_eq!(sandbox.contents("script"), [b"echo\n"]);
        sandbox.write("script", "echo more\n");
        sandbox.record();
        assert_eq!(sandbox.contents("script"), [&b"echo more\n"[..], b"echo\n"]);
    });
}

/// The window shows the text behind a link. With all of such a version put back and saved, that file would hold the name of itself.
#[cfg(unix)]
#[test]
fn where_a_link_led_is_no_version_to_compare_with_a_text() {
    isolated("", &[], |sandbox| {
        let shortcut = sandbox.path("shortcut.txt");
        let link = || {
            fs::remove_file(&shortcut).unwrap();
            std::os::unix::fs::symlink("actual.txt", &shortcut).unwrap();
            sandbox.record();
        };
        sandbox.write("actual.txt", "the text\n");
        // A file that becomes a link is another version, even if it held the very bytes that say where the link leads.
        sandbox.write("shortcut.txt", "actual.txt");
        sandbox.record();
        link();
        let history = sandbox.history();
        let count = |text| history.versions(&shortcut, text).unwrap().len();
        assert_eq!((count(None), count(Some("the text\n"))), (2, 0), "all is recorded, but not for comparing");
        let why = "This is a link to actual.txt. Open that file to see its earlier versions.";
        assert_eq!(history.why_not(&shortcut).unwrap(), why);

        // Later it is a file of its own again.
        fs::remove_file(&shortcut).unwrap();
        for text in ["own text\n", "newer\n"] {
            sandbox.write("shortcut.txt", text);
            sandbox.record();
        }
        let versions = history.versions(&shortcut, Some("newer\n")).unwrap();
        let texts: Vec<_> = versions.iter().map(|version| history.read(&version.at, &shortcut).unwrap()).collect();
        assert_eq!(texts, [&b"own text\n"[..], b"actual.txt"]);

        // And then a link once more. Its own earlier texts are not those of the file behind it either.
        link();
        assert_eq!((count(None), count(Some("the text\n"))), (5, 0));

        // A folder that gives way to a link: the file of that name behind the link is another one.
        sandbox.write("folder/a", "in the folder\n");
        sandbox.write("elsewhere/a", "unrelated\n");
        sandbox.record();
        fs::rename(sandbox.root.join("folder"), sandbox.root.join("moved")).unwrap();
        std::os::unix::fs::symlink("elsewhere", sandbox.root.join("folder")).unwrap();
        let inside = sandbox.path("folder/a");
        assert_eq!(history.versions(&inside, Some("unrelated\n")), Ok(vec![]));
        assert!(history.why_not(&inside).unwrap().contains("or a link, so nothing in it is recorded here"));
    });
}

#[test]
fn it_says_why_nothing_of_a_file_is_recorded() {
    isolated("[core]\n    excludesFile = ~/ignored-everywhere\n", &[], |sandbox| {
        fs::write(sandbox.home.join("ignored-everywhere"), "*.log\n").unwrap();
        sandbox.write("web/.gitignore", "*.key\n!public.key\n");
        sandbox.write("web/page", "page\n");
        sandbox.write("web/large", vec![b'a'; text::MAX_BYTES + 1]);
        sandbox.git(&["init", "--quiet", "web/inner"]);
        let web = Sandbox { opened: sandbox.root.join("web"), ..sandbox };
        web.record();
        let history = web.history();
        let why = |name: &str| history.why_not(&web.path(name)).unwrap_or_default();
        // A rule that takes a file back in is no reason.
        assert_eq!([why("web/page"), why("web/not there"), why("web/public.key")], [const { String::new() }; 3]);
        let ignored = "Git ignores this file, so nothing of it is recorded";
        assert_eq!(why("web/my.key"), format!("{ignored} (rule `*.key` in .gitignore, line 1)."));
        let outside =
            "This file is not in the open folder, so nothing of it is recorded. Open its folder to see its history.";
        assert_eq!(why("beside"), outside);
        let everywhere = "ignored-everywhere, line 1).";
        assert!(why("web/my.log").starts_with(&format!("{ignored} (rule `*.log` in ")), "{}", why("web/my.log"));
        assert!(why("web/my.log").ends_with(everywhere), "{}", why("web/my.log"));
        assert!(why("web/large").contains("larger than 8 MiB"), "{}", why("web/large"));
        let inner = format!("{} is a repository of its own", web.path("web/inner"));
        assert!(why("web/inner/deep/file").starts_with(&inner), "{}", why("web/inner/deep/file"));

        // A folder below a repository that ignores everything has no history at all.
        web.write(".gitignore", "*\n");
        // That rule is above the opened folder, so the whole path leads to it.
        let above = format!("work{}.gitignore, line 1).", std::path::MAIN_SEPARATOR);
        assert!(why("web/page").contains("(rule `*` in ") && why("web/page").ends_with(&above), "{}", why("web/page"));
        // Without a repository of the project, the user's own rules still count.
        let plain = web.home.join("plain-folder");
        fs::create_dir(&plain).unwrap();
        let history = History::open(&web.state(), &plain).unwrap();
        let why = |name: &str| history.why_not(plain.join(name).to_str().unwrap()).unwrap_or_default();
        assert_eq!(why("page"), "");
        assert!(why("my.log").ends_with(everywhere), "{}", why("my.log"));
    });
}

/// The settings, the variables and the project's own attributes all ask Git to change what is in the files.
#[test]
fn no_byte_is_changed_whatever_the_settings_say() {
    let settings = "
[core]
    autocrlf = true
    attributesFile = ~/attributes
[filter \"shout\"]
    clean = tr a-z A-Z
    required = true
[diff]
    orderFile = /missing
";
    let variables = [
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "core.autocrlf"),
        ("GIT_CONFIG_VALUE_0", "input"),
        ("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z"),
        ("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z"),
        ("GIT_DIR", "/elsewhere"),
    ];
    isolated(settings, &variables, |sandbox| {
        let attributes = "* text=auto\n*.id ident\n*.loud filter=shout\n*.wide text working-tree-encoding=UTF-16\n";
        let files: [(&str, &[u8]); 5] = [
            (".gitattributes", attributes.as_bytes()),
            ("windows.txt", b"one\r\ntwo\r\n"),
            ("version.id", b"$Id: something $\n"),
            ("text.loud", b"quiet\n"),
            ("text.wide", b"\xff\xfeh\0i\0\r\0\n\0"),
        ];
        files.iter().for_each(|(name, content)| sandbox.write(name, content));
        sandbox.record();
        for (name, content) in files {
            assert_eq!(sandbox.contents(name), [content], "{name}");
        }
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let time = sandbox.history().versions(&sandbox.path("text.loud"), None).unwrap()[0].time;
        assert!(now.abs_diff(time) < 600, "{time}");
    });
}

/// Other people on the computer must not read the copies. Here new files are open to all, and Git does not know who the user is.
#[test]
fn only_this_user_can_read_it_and_git_needs_no_name() {
    isolated("", &[("GIT_CONFIG_GLOBAL", "/missing")], |sandbox| {
        #[cfg(unix)]
        rustix::process::umask(rustix::fs::Mode::empty());
        sandbox.write("a", "content\n");
        sandbox.record();
        let both = "superedit <superedit@localhost>";
        assert_eq!(sandbox.store_git(&["log", "--format=%an <%ae>, %cn <%ce>"]), format!("{both}, {both}\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let is_private = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o077 == 0;
            assert!(is_private(&sandbox.state().join("history")));
            // All of Git's own files, in case someone moves the folder.
            let mut folders = vec![sandbox.store()];
            while let Some(folder) = folders.pop() {
                assert!(is_private(&folder), "{folder:?}");
                for entry in fs::read_dir(folder).unwrap().map(Result::unwrap) {
                    match entry.path() {
                        info if info.ends_with("info") => {} // It says nothing of the project.
                        path if path.is_dir() => folders.push(path),
                        path => assert!(is_private(&path), "{path:?}"),
                    }
                }
            }
        }
    });
}

#[test]
fn only_the_opened_folder_is_recorded_and_never_what_git_ignores() {
    isolated("", &[], |sandbox| {
        sandbox.write(".gitignore", "*.key\n");
        sandbox.commit("api/neighbour", "the neighbour's text\n");
        sandbox.write("web/page", "page\n");
        sandbox.write("web/my.key", "my secret\n");
        sandbox.write("web/.note.superedit-01", "the user's own file\n");
        sandbox.write("web/.my.key.superedit-0", "an interrupted save of the same secret\n");
        let sandbox = Sandbox { opened: sandbox.root.join("web"), ..sandbox };
        sandbox.record();
        assert_eq!(sandbox.recorded(), [".note.superedit-01", "page"]);
        let all = sandbox.everything();
        assert!(!all.contains("neighbour") && !all.contains("secret"), "{all}");
        assert_eq!(sandbox.contents("web/page"), [b"page\n"]);
    });
}

#[test]
fn what_is_ignored_later_is_not_read_again() {
    isolated("[core]\n    excludesFile = ~/ignored-everywhere\n", &[], |sandbox| {
        fs::write(sandbox.home.join("ignored-everywhere"), "*.log\n").unwrap();
        sandbox.commit("settings", "harmless\n");
        let plain = sandbox.home.join("plain-folder");
        for opened in [sandbox.root.clone(), plain] {
            let sandbox = Sandbox { opened: opened.clone(), root: opened, home: sandbox.home.join("of") };
            fs::create_dir_all(&sandbox.home).unwrap();
            let _ = fs::remove_dir_all(sandbox.state());
            fs::write(sandbox.home.join("plain"), "").unwrap();
            sandbox.write("settings", "harmless\n");
            sandbox.write("my.log", "a secret\n");
            sandbox.record();
            assert_eq!(sandbox.contents("settings"), [b"harmless\n"]);
            if sandbox.root.join(".git").exists() {
                sandbox.git(&["rm", "--quiet", "--cached", "settings"]);
            }
            sandbox.write(".gitignore", "settings\n");
            sandbox.write("settings", "a secret\n");
            sandbox.record();
            assert_eq!(sandbox.recorded(), [".gitignore"]);
            assert!(!sandbox.everything().contains("secret"));
            assert_eq!(sandbox.deleted(), [""; 0], "it is still there");
        }
    });
}

#[test]
fn one_file_that_cannot_be_recorded_does_not_stop_the_others() {
    isolated("", &[], |sandbox| {
        sandbox.write("inner/file", "of the inner repository\n");
        sandbox.git(&["-C", "inner", "init", "--quiet"]);
        sandbox.git(&["-C", "inner", "add", "file"]);
        sandbox.git(&["-C", "inner", "-c", "user.name=a", "commit", "--quiet", "--message=inner"]);
        // Git follows this one as a submodule.
        sandbox.git(&["-c", "advice.addEmbeddedRepo=false", "add", "inner"]);

        sandbox.write("just-fits", vec![b'x'; text::MAX_BYTES]);
        sandbox.write("too-large", vec![b'x'; text::MAX_BYTES + 1]);
        sandbox.write("closed", "before\n");
        sandbox.commit("shut/file", "content\n");
        sandbox.write("shut/secret", "content\n");
        sandbox.record();
        assert_eq!(sandbox.recorded(), ["closed", "just-fits", "shut/file", "shut/secret"]);
        // This one goes all the same.
        sandbox.history().leave_out(&sandbox.path("shut/secret"), true).unwrap();
        assert_eq!(sandbox.history().why_not(&sandbox.path("just-fits")), None);

        sandbox.write("closed", "after\n");
        sandbox.write("closed-from-the-start", "content\n");
        sandbox.write("new", "new\n");
        #[cfg(unix)]
        let set_rights = |rights| {
            use std::os::unix::fs::PermissionsExt;
            for name in ["closed", "closed-from-the-start", "shut"] {
                fs::set_permissions(sandbox.root.join(name), fs::Permissions::from_mode(rights)).unwrap();
            }
        };
        #[cfg(unix)]
        set_rights(0);
        // On Windows, a program can keep others from opening its file.
        #[cfg(windows)]
        let _open = ["closed", "closed-from-the-start"].map(|name| {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new().read(true).share_mode(0).open(sandbox.root.join(name)).unwrap()
        });
        let result = sandbox.history().record();
        let deleted = sandbox.deleted();
        // Before anything can fail, or the next run could not delete the folder.
        #[cfg(unix)]
        set_rights(0o700);
        assert_eq!(result, Ok(()));
        assert_eq!(deleted, [""; 0]);
        assert_eq!(sandbox.recorded(), ["closed", "just-fits", "new", "shut/file"]);
        assert_eq!(sandbox.contents("closed"), [b"before\n"]);
    });
}

/// Git can keep listing a file whose folder is now a link to somewhere else.
#[cfg(unix)]
#[test]
fn what_is_behind_a_link_is_not_recorded() {
    isolated("", &[], |sandbox| {
        sandbox.commit("folder/file", "inside\n");
        sandbox.commit("loop/file", "inside\n");
        sandbox.record();
        fs::remove_dir_all(sandbox.root.join("loop")).unwrap();
        std::os::unix::fs::symlink("loop", sandbox.root.join("loop")).unwrap();
        fs::create_dir(sandbox.home.join("outside")).unwrap();
        fs::write(sandbox.home.join("outside/file"), "elsewhere\n").unwrap();
        fs::remove_dir_all(sandbox.root.join("folder")).unwrap();
        std::os::unix::fs::symlink(sandbox.home.join("outside"), sandbox.root.join("folder")).unwrap();
        // Reading a pipe would wait for ever.
        sandbox.commit("pipe", "file\n");
        fs::remove_file(sandbox.root.join("pipe")).unwrap();
        rustix::fs::mknodat(
            rustix::fs::CWD,
            sandbox.root.join("pipe"),
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR,
            0,
        )
        .unwrap();
        sandbox.record();
        assert_eq!(sandbox.recorded(), ["folder", "loop"]);
        assert!(!sandbox.everything().contains("elsewhere\n"));
        assert_eq!(sandbox.contents("folder"), [sandbox.home.join("outside").as_os_str().as_encoded_bytes()]);
        assert_eq!(sandbox.contents("folder/file"), [b"inside\n"]);
        assert_eq!(sandbox.deleted(), [sandbox.path("folder/file"), sandbox.path("loop/file")]);
    });
}

/// Without such a file, Git only warns, and lists what it would have ignored.
#[test]
fn nothing_is_recorded_while_an_ignore_file_cannot_be_read() {
    // In a German environment, Git may warn in German.
    let german = [("LC_ALL", "en_US.UTF-8"), ("LANGUAGE", "de")];
    isolated("[core]\n    excludesFile = ~/ignored-everywhere\n", &german, |sandbox| {
        let plain = sandbox.home.join("plain-folder");
        for root in [sandbox.root.clone(), plain] {
            let sandbox = Sandbox { opened: root.join("opened"), root, home: sandbox.home.clone() };
            sandbox.write("opened/page", "page\n");
            // The second one ignores itself, so Git does not list it either.
            let mut files = vec!["opened/.gitignore", "opened/deep/.gitignore", "../ignored-everywhere"];
            if sandbox.root.join(".git").exists() {
                files.extend([".gitignore", ".git/info/exclude"]);
            }
            for (number, name) in files.iter().enumerate() {
                sandbox.write(name, format!("*.secret{number}\n.gitignore\n"));
                sandbox.write(&format!("opened/deep/my.secret{number}"), "a secret\n");
            }
            let history = sandbox.history();
            history.record().unwrap();
            sandbox.write("opened/page", "changed\n");
            for name in files {
                let result = while_closed(&sandbox.root.join(name), || history.record());
                let file = Path::new(name).file_name().unwrap().to_str().unwrap();
                // On Windows, Git itself stops at the user's own file and at `.git/info/exclude`, and says it cannot use them.
                let is_about_ignoring = |reason: &str| {
                    reason.contains("which files to ignore") || cfg!(windows) && reason.contains("as an exclude file")
                };
                let says_why = |reason: &str| is_about_ignoring(reason) && reason.contains(file);
                assert!(matches!(&result, Err(Failure::Failed(reason)) if says_why(reason)), "{name}: {result:?}");
            }
            assert_eq!(sandbox.contents_in(&history, "opened/page"), [b"page\n"]);
            history.record().unwrap();
            assert_eq!(sandbox.contents_in(&history, "opened/page"), [&b"changed\n"[..], b"page\n"]);
            for name in ["opened/deep/my.secret0", "opened/deep/my.secret1", "opened/deep/my.secret2"] {
                assert_eq!(history.versions(&sandbox.path(name), None), Ok(vec![]));
            }
            // Git never follows a link there, so this is no reason to stop.
            #[cfg(unix)]
            {
                fs::remove_file(sandbox.root.join("opened/.gitignore")).unwrap();
                std::os::unix::fs::symlink("page", sandbox.root.join("opened/.gitignore")).unwrap();
                history.record().unwrap();
            }
        }
    });
}

/// Git follows a link to these two, so one that leads nowhere hides what they say. The user's own may be called `.gitignore` too.
#[cfg(unix)]
#[test]
fn nothing_is_recorded_while_a_link_to_an_ignore_file_goes_in_circles() {
    isolated("", &[], |sandbox| {
        sandbox.write("local.txt", "a secret\n");
        let history = sandbox.history();
        for (name, setting) in [
            ("../.gitignore", "~/.gitignore"),
            ("../.gitignore", "../.gitignore"),
            (".gitignore", ".gitignore"),
            (".git/info/exclude", "~/none"),
        ] {
            sandbox.git(&["config", "core.excludesFile", setting]);
            let place = sandbox.root.join(name);
            sandbox.write(name, "local.txt\n");
            history.record().unwrap();
            fs::remove_file(&place).unwrap();
            std::os::unix::fs::symlink(place.file_name().unwrap(), &place).unwrap();
            assert!(matches!(history.record(), Err(Failure::Failed(_))), "{setting}");
            fs::remove_file(&place).unwrap();
            assert_eq!(history.versions(&sandbox.path("local.txt"), None), Ok(vec![]), "{setting}");
        }
    });
}

/// Does something while nobody can read a file.
fn while_closed<Answer>(path: &Path, action: impl FnOnce() -> Answer) -> Answer {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        let answer = action();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        answer
    }
    // On Windows, a program can keep others from opening its file.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _open = fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap();
        action()
    }
}

/// The outer repository follows files in there, and so it lists all others too. It does not know what the inner one ignores.
#[test]
fn a_repository_that_begins_in_a_followed_folder_is_left_out() {
    isolated("", &[], |sandbox| {
        sandbox.commit("inner/readme", "followed\n");
        sandbox.commit("inner-with-a-file/deep/readme", "followed\n");
        sandbox.commit("page", "page\n");
        sandbox.git(&["init", "--quiet", "inner"]);
        sandbox.write("inner/.git/info/exclude", "local.txt\n");
        // Worktrees and submodules have a file named `.git`, which says where their repository is.
        sandbox.git(&["init", "--quiet", "--separate-git-dir=../separate", "inner-with-a-file"]);
        sandbox.write("../separate/info/exclude", "local.txt\n");
        sandbox.write("inner/local.txt", "a secret\n");
        sandbox.write("inner-with-a-file/deep/local.txt", "a secret\n");
        sandbox.record();
        assert_eq!(sandbox.recorded(), ["page"]);
        assert!(!sandbox.everything().contains("secret"));
    });
}

/// Some people keep a link `current` that leads to the project they work on.
#[cfg(unix)]
#[test]
fn a_link_that_leads_to_another_project_by_now_does_not_mix_the_two() {
    use std::os::unix::fs::symlink;
    isolated("", &[], |sandbox| {
        let current = sandbox.home.join("current");
        symlink("work", &current).unwrap();
        let sandbox = Sandbox { root: current.clone(), opened: current.clone(), ..sandbox };
        sandbox.write("a", "of the first\n");
        let history = sandbox.history();
        history.record().unwrap();
        assert_eq!(sandbox.contents("a"), [b"of the first\n"]);
        for name in ["gone", "back"] {
            sandbox.write(name, "content\n");
            history.record().unwrap();
            fs::remove_file(current.join(name)).unwrap();
            history.record().unwrap();
        }
        sandbox.write("back", "content\n");
        assert_eq!(sandbox.deleted(), [sandbox.path("gone")], "the other one is back");
        fs::create_dir(sandbox.home.join("other")).unwrap();
        fs::write(sandbox.home.join("other/b"), "of the second\n").unwrap();
        fs::remove_file(&current).unwrap();
        symlink("other", &current).unwrap();
        assert!(matches!(history.record(), Err(Failure::Failed(reason)) if reason.contains("another folder")));
        assert!(!sandbox.everything().contains("second"));
        // The paths of these answers would lead into the second project.
        let is_refused = |failure| matches!(failure, Failure::Failed(reason) if reason.contains("another folder"));
        assert!(is_refused(history.versions(&sandbox.path("a"), None).unwrap_err()));
        assert!(is_refused(history.deleted().unwrap_err()));
        assert!(is_refused(history.read("HEAD", &sandbox.path("a")).unwrap_err()));
        assert!(is_refused(history.leave_out(&sandbox.path("a"), true).unwrap_err()));
        assert!(is_refused(history.clear().unwrap_err()));
        sandbox.record();
        assert_eq!((sandbox.contents("a").len(), sandbox.contents("b").len()), (0, 1));
    });
}

#[cfg(target_os = "linux")]
#[test]
fn a_project_opened_inside_the_trash_keeps_its_own_history() {
    isolated("", &[("XDG_DATA_HOME", "")], |sandbox| {
        let data = sandbox.home.join(".local/share");
        let root = data.join("Trash/files/project");
        let project = Sandbox { opened: root.clone(), root, home: sandbox.home.clone() };
        project.write("src/files/example", "kept");
        project.write("src/info/example", "also kept");
        project.record();
        assert_eq!(project.recorded(), ["src/files/example", "src/info/example"]);

        // Opening the bin itself must not change which files count according to their depth.
        let root = data.join("Trash");
        let bin = Sandbox { opened: root.clone(), root, home: sandbox.home.clone() };
        bin.write("files/project/note", "top");
        bin.record();
        let history = bin.history();
        assert_eq!(bin.contents_in(&history, "files/project/note"), [b"top"]);
        assert_eq!(bin.contents_in(&history, "files/project/src/files/example"), [b"kept"]);

        // Seen from outside, the same files belong to the trash.
        let outside = Sandbox { opened: data.clone(), root: data, ..sandbox };
        outside.write("note", "kept");
        outside.write("Trash/info/project.trashinfo", "ignored");
        outside.record();
        let history = outside.history();
        assert_eq!(outside.contents_in(&history, "note"), [b"kept"]);
        assert!(outside.contents_in(&history, "Trash/files/project/src/files/example").is_empty());
        assert!(outside.contents_in(&history, "Trash/info/project.trashinfo").is_empty());
    });
}

/// Git leaves out what is in such a folder, and says nothing about it in its answer.
#[cfg(unix)]
#[test]
fn a_folder_that_is_closed_for_a_moment_loses_nothing() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    isolated("", &[], |sandbox| {
        let root = sandbox.home.join("plain-folder");
        let sandbox = Sandbox { root: root.clone(), opened: root.clone(), ..sandbox };
        let set_rights = |path: &Path, rights| fs::set_permissions(path, fs::Permissions::from_mode(rights)).unwrap();
        sandbox.write("temp/deep/file", "content\n");
        sandbox.write("gone/file", "content\n");
        sandbox.record();
        fs::remove_dir_all(root.join("gone")).unwrap();
        // With the right 1 alone, a folder can be entered, but nobody learns what is in it.
        for (folder, rights) in [("temp", 0), ("temp", 0o100), ("temp/deep", 0), ("", 0o100)] {
            set_rights(&root.join(folder), rights);
            let result = sandbox.history().record();
            // Before anything can fail, or the next run could not delete the folder.
            set_rights(&root.join(folder), 0o700);
            assert_eq!(
                (result, &sandbox.recorded()[..]),
                (Ok(()), &["temp/deep/file".into()][..]),
                "{folder} {rights}"
            );
            sandbox.record();
            assert_eq!(sandbox.contents("temp/deep/file"), [b"content\n"]);
        }
        assert_eq!(sandbox.deleted(), [sandbox.path("gone/file")]);
        // What is behind a link is gone all the same.
        let closed = sandbox.home.join("closed");
        fs::create_dir_all(&closed).unwrap();
        fs::remove_dir_all(root.join("temp")).unwrap();
        symlink(&closed, root.join("temp")).unwrap();
        set_rights(&closed, 0);
        let result = sandbox.history().record();
        set_rights(&closed, 0o700);
        assert_eq!((result, sandbox.recorded()), (Ok(()), vec!["temp".into()]));
    });
}

/// Someone may open their home folder, or look into the state folder itself.
#[test]
fn our_own_state_folder_is_never_recorded() {
    isolated("", &[], |sandbox| {
        sandbox.write("state/journals/0", "unsaved\n");
        sandbox.write("statement", "content\n");
        let sandbox = Sandbox { home: sandbox.root.clone(), ..sandbox };
        fs::write(sandbox.home.join("plain"), "").unwrap();
        for _ in 0..2 {
            sandbox.record();
            assert_eq!(sandbox.recorded(), ["plain", "statement"]);
        }
        let inside = History::open(&sandbox.state(), &sandbox.root.join("state/journals")).unwrap();
        inside.record().unwrap();
        assert_eq!(inside.versions(&sandbox.path("state/journals/0"), None), Ok(vec![]));
    });
}

#[test]
fn the_projects_git_is_not_touched_and_none_of_its_programs_run() {
    isolated("", &[], |sandbox| {
        sandbox.commit("a", "a\n");
        let marker = sandbox.path("../marker").replace('\\', "/");
        let mark = format!("echo ran >> '{marker}'");
        for name in ["post-index-change", "pre-commit", "post-commit", "reference-transaction"] {
            sandbox.hook(name, &mark);
        }
        sandbox.script(".git/monitor", &mark);
        sandbox.git(&["config", "core.fsmonitor", ".git/monitor"]);
        let all_files = || {
            let mut files = BTreeMap::new();
            collect(&sandbox.root.join(".git"), "", &mut files);
            files
        };
        sandbox.write("a", "changed\n");
        let _ = fs::remove_file(sandbox.home.join("marker"));
        let before = all_files();
        sandbox.record();
        assert_eq!(sandbox.contents("a"), [b"changed\n"]);
        assert!(all_files() == before);
        assert!(!sandbox.home.join("marker").exists());
        assert!(!sandbox.store().join("hooks").exists());
    });
}

#[test]
fn a_killed_git_does_not_block_the_next_recording() {
    isolated("", &[], |sandbox| {
        sandbox.write("a", "a\n");
        sandbox.record();
        sandbox.write("a", "b\n");
        let locks = ["index.lock", "config.lock", "HEAD.lock", "refs/heads/history.lock"];
        locks.iter().for_each(|name| fs::write(sandbox.store().join(name), "").unwrap());
        let unfinished = sandbox.store().join("objects/tmp_objdir-bulk-fsync-abcdef");
        fs::create_dir(&unfinished).unwrap();
        fs::write(unfinished.join("tmp_obj_abcdef"), "half of it").unwrap();
        let packs =
            ["tmp_pack_abcdef", ".tmp-1-pack-abcdef.pack"].map(|name| sandbox.store().join("objects/pack").join(name));
        packs.iter().for_each(|pack| fs::write(pack, "half of it").unwrap());
        sandbox.record();
        assert_eq!(sandbox.contents("a"), [b"b\n", b"a\n"]);
        assert!(!unfinished.exists() && !packs.iter().any(|pack| pack.exists()));
    });
}

/// Git 3 makes repositories in other formats, and also changes one that is there if it is told to make it again.
#[cfg(unix)]
#[test]
fn a_newer_git_still_finds_the_earlier_versions() {
    let newer =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("history-a_newer_git_still_finds_the_earlier_versions/work/bin");
    let path = format!("{}:{}", newer.display(), std::env::var("PATH").unwrap());
    isolated("", &[("PATH", &path)], |sandbox| {
        sandbox.write(".gitignore", "bin\n");
        sandbox.write("a", "a\n");
        sandbox.record();
        // Only now it is there, and is found before the other one.
        let prefers = "-c init.defaultRefFormat=reftable -c init.defaultObjectFormat=sha256";
        sandbox.script("bin/git", &format!("PATH=${{PATH#*:}}\nexec git {prefers} \"$@\""));
        sandbox.write("a", "b\n");
        sandbox.record();
        assert_eq!(sandbox.contents("a"), [b"b\n", b"a\n"]);
    });
}

/// To start all over would hide every earlier version.
#[test]
fn a_damaged_history_is_a_failure_and_not_a_new_one() {
    isolated("", &[], |sandbox| {
        sandbox.write("a", "a\n");
        sandbox.record();
        fs::write(sandbox.store().join("refs/heads/history"), "").unwrap();
        assert!(matches!(sandbox.history().record(), Err(Failure::Failed(_))));
    });
}

#[test]
fn two_windows_record_at_the_same_time() {
    isolated("", &[], |sandbox| {
        const ROUNDS: usize = 12;
        thread::scope(|scope| {
            for window in ["one", "two"] {
                let sandbox = &sandbox;
                scope.spawn(move || {
                    for round in 0..ROUNDS {
                        sandbox.write(window, format!("{window} {round}\n"));
                        sandbox.record();
                    }
                });
            }
        });
        for window in ["one", "two"] {
            // Each round was recorded by its own window, if the other one was not faster.
            let all: Vec<_> = (0..ROUNDS).rev().map(|round| format!("{window} {round}\n").into_bytes()).collect();
            assert_eq!(sandbox.contents(window), all);
        }
    });
}

impl Sandbox {
    /// Records versions of a file, a megabyte each. Then makes it look as if that was so many hours ago.
    fn record_versions(&self, ages: &[u64]) {
        for number in 0..ages.len() {
            self.write("a", noise(number as u64));
            self.record();
        }
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let store = self.store();
        let write = ["--git-dir", store.to_str().unwrap(), "hash-object", "-t", "commit", "-w", "--stdin"];
        let (mut old_parent, mut parent) = (String::new(), String::new());
        for (name, age) in self.store_git(&["rev-list", "--reverse", "HEAD"]).lines().zip(ages) {
            let time = self.store_git(&["log", "-1", "--format=%ct", name]);
            let recording = self.store_git(&["cat-file", "commit", name]);
            let earlier = format!(" {} ", now - age * 60 * 60);
            let recording = recording.replace(&format!(" {} ", time.trim()), &earlier).replace(&old_parent, &parent);
            let new = String::from_utf8(self.git_with_input(&write, recording.as_bytes())).unwrap();
            (old_parent, parent) = (name.into(), new.trim().into());
        }
        // Git would note the change in a log, which keeps the old recordings.
        fs::write(store.join("refs/heads/history"), format!("{parent}\n")).unwrap();
    }

    /// The next recording deletes old ones, as if there was none today.
    fn begin_a_day(&self) {
        set_age(&self.store().join("info/looked"), 2);
    }

    /// With `nonsense`, `gc` stops before it does anything, as if it had been killed or the disk was full. Without, it works again.
    fn set_gc(&self, nonsense: bool) {
        let how: &[&str] = if nonsense { &["gc.reflogExpire", "nonsense"] } else { &["--unset", "gc.reflogExpire"] };
        self.store_git(&[&["config"], how].concat());
    }

    /// How many contents are in the store, also those that nothing leads to.
    fn size(&self) -> usize {
        let kinds = self.store_git(&["cat-file", "--batch-all-objects", "--batch-check=%(objecttype)"]);
        kinds.matches("blob").count()
    }

    /// Fails to record, and returns why.
    fn refusal(&self) -> String {
        match self.history().record() {
            Err(Failure::Unsupported(why)) => why,
            other => panic!("{other:?}"),
        }
    }

    /// Makes Git list so many files, although they are not there.
    fn list_files(&self, count: usize) {
        let names: String = (0..count).map(|number| format!("100644 {:040} 0\t{number}\n", 1)).collect();
        self.git_with_input(&["update-index", "--index-info"], names.as_bytes());
    }

    /// Which versions of [`Self::record_versions`] can still be read, the newest first.
    fn numbers(&self) -> Vec<u64> {
        let contents = self.contents("a");
        contents.iter().map(|content| (0..20).find(|number| noise(*number) == *content).unwrap()).collect()
    }
}

/// A megabyte that Git cannot make smaller.
fn noise(seed: u64) -> Vec<u8> {
    let mut state = seed + 1;
    let next = |_| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 56) as u8
    };
    (0..1 << 20).map(next).collect()
}

/// What goes is really gone, and everything else can be read.
#[test]
fn versions_that_were_replaced_more_than_thirty_days_ago_are_deleted() {
    isolated("", &[], |sandbox| {
        sandbox.write("b", "from the start\n");
        sandbox.record_versions(&[40, 32, 24, 16, 8, 0].map(|days| days * 24));
        fs::remove_file(sandbox.root.join("b")).unwrap();
        sandbox.record();
        assert_eq!((sandbox.numbers().len(), sandbox.size()), (6, 7), "it was looked for old ones today");
        sandbox.begin_a_day();
        sandbox.record();
        // Thirty days ago, the version that was 32 days old by now was still the current one.
        assert_eq!(sandbox.numbers(), [5, 4, 3, 2, 1]);
        assert_eq!(sandbox.size(), 6);
        assert_eq!(sandbox.contents("b"), [b"from the start\n"]);
        assert_eq!(sandbox.deleted(), [sandbox.path("b")]);
        assert_eq!(sandbox.store_git(&["fsck"]), "");
    });
}

/// A window can still list a version that another one has deleted since.
#[test]
fn a_version_that_went_since_it_was_listed_is_said_to_be_gone() {
    isolated("", &[], |sandbox| {
        sandbox.record_versions(&[40, 32, 0].map(|days| days * 24));
        let history = sandbox.history();
        let listed = history.versions(&sandbox.path("a"), None).unwrap();
        sandbox.begin_a_day();
        sandbox.record();
        let read = |version: &Version| history.read(&version.at, &version.path);
        assert!(matches!(read(&listed[2]), Err(Failure::Unsupported(reason)) if reason.contains("no longer kept")));
        assert!(read(&listed[0]).is_ok() && read(&listed[1]).is_ok());
        let missing = Version { path: sandbox.path("missing"), ..listed[0].clone() };
        assert!(matches!(read(&missing), Err(Failure::Failed(_))), "the recording is there, and never had this file");
    });
}

#[test]
fn what_is_kept_for_thirty_days_does_not_depend_on_the_order_of_the_dates() {
    isolated("", &[], |sandbox| {
        const MONTH: u64 = 30 * 24;
        let cases: [(&[u64], &[u64]); 5] = [
            // Nothing has changed for a long time, until today.
            (&[2 * MONTH, 0], &[1, 0]),
            (&[3 * MONTH, 2 * MONTH], &[1]),
            // The clock was put back by two hours.
            (&[2 * MONTH, MONTH + 2, MONTH - 1, MONTH + 1, 0], &[4, 3, 2, 1]),
            // It was years behind for a while.
            (&[20, 50 * MONTH, 50 * MONTH, 10, 0], &[4, 3, 2, 1, 0]),
            (&[3 * MONTH, 2 * MONTH, 20, 50 * MONTH], &[3, 2, 1]),
        ];
        for (ages, kept) in cases {
            sandbox.record_versions(ages);
            sandbox.begin_a_day();
            sandbox.record();
            assert_eq!(sandbox.numbers(), kept, "{ages:?}");
            fs::remove_dir_all(sandbox.state()).unwrap();
        }
    });
}

/// It must not keep old versions for ever, nor look like one in use.
#[test]
fn a_folder_that_is_refused_still_loses_what_is_too_old() {
    isolated("", &[], |sandbox| {
        let holes = || sandbox.write_holes(LIMIT);
        let files = || sandbox.list_files(100_001);
        let cases: [(&dyn Fn(), _, _); 2] = [(&holes, "1 GB", "100,000"), (&files, "100,000 files", "1 GB")];
        for (exceed, limit, other) in cases {
            sandbox.record_versions(&[50, 40, 20, 0].map(|days| days * 24));
            exceed();
            sandbox.begin_a_day();
            let lock = set_age(&sandbox.store().with_extension("lock"), 5);
            let time = || lock.metadata().unwrap().modified().unwrap();
            let before = time();
            let why = sandbox.refusal();
            assert!(why.contains(limit) && !why.contains(other), "{why}");
            assert_eq!(sandbox.numbers(), [3, 2, 1]);
            assert_eq!(time(), before);
            fs::remove_dir_all(sandbox.state()).unwrap();
            let _ = fs::remove_dir_all(sandbox.root.join("holes"));
        }
    });
}

impl Sandbox {
    /// Makes new files with this many bytes in all. They take no room on the disk, because they have nothing but holes.
    fn write_holes(&self, bytes: u64) {
        let _ = fs::remove_dir_all(self.root.join("holes"));
        fs::create_dir(self.root.join("holes")).unwrap();
        let largest = text::MAX_BYTES as u64;
        for number in 0..bytes.div_ceil(largest) {
            let file = fs::File::create(self.root.join(format!("holes/{number}"))).unwrap();
            file.set_len(largest.min(bytes - number * largest)).unwrap();
        }
    }
}

/// So many bytes the history of one folder may take.
const LIMIT: u64 = 1_000_000_000;

#[test]
fn the_oldest_versions_make_room_for_new_files() {
    isolated("", &[], |sandbox| {
        sandbox.record_versions(&[0; 8]);
        // They would not even fit alone.
        sandbox.write_holes(LIMIT);
        assert!(sandbox.refusal().contains("the last and the new ones"));
        assert_eq!(sandbox.numbers(), [7, 6, 5, 4, 3, 2, 1, 0]);
        // There is room for them and two versions, but not for four.
        sandbox.write_holes(LIMIT - (3 << 20));
        sandbox.record();
        assert_eq!(sandbox.numbers(), [7, 6]);
        assert_eq!(sandbox.recorded().len(), 120);
        // There is not even room beside the last one, which always stays. So no other is given up for them.
        fs::remove_dir_all(sandbox.root.join("holes")).unwrap();
        sandbox.record();
        sandbox.write("a", noise(8));
        sandbox.write_holes(LIMIT - (3 << 19));
        sandbox.refusal();
        assert_eq!(sandbox.numbers(), [7, 6]);
        fs::remove_dir_all(sandbox.root.join("holes")).unwrap();
        sandbox.record();
        assert_eq!(sandbox.numbers(), [8, 7, 6]);
    });
}

/// A window can be closed while Git deletes old versions. Then nothing leads to them any more, but they still take room.
#[test]
fn an_interrupted_git_does_not_cost_more_versions() {
    isolated("", &[], |sandbox| {
        sandbox.record_versions(&[0; 8]);
        sandbox.store_git(&["gc", "--quiet", "--prune=now"]);
        // There is room for four versions.
        sandbox.write_holes(LIMIT - (9 << 19));
        sandbox.set_gc(true);
        for _ in 0..2 {
            assert!(matches!(sandbox.history().record(), Err(Failure::Failed(_))));
            assert_eq!(sandbox.numbers(), [7, 6, 5, 4]);
        }
        sandbox.set_gc(false);
        sandbox.record();
        assert_eq!(sandbox.numbers(), [7, 6, 5, 4]);
        assert_eq!(sandbox.recorded().len(), 120);
    });
}

/// To pack, Git needs as much room on the disk again. New versions may need very little.
#[test]
fn recording_goes_on_if_old_versions_cannot_be_deleted() {
    isolated("", &[], |sandbox| {
        sandbox.record_versions(&[50, 40, 20, 0].map(|days| days * 24));
        sandbox.set_gc(true);
        sandbox.begin_a_day();
        for number in [4, 5] {
            sandbox.write("a", noise(number));
            sandbox.record();
        }
        assert_eq!((sandbox.numbers(), sandbox.size()), (vec![5, 4, 3, 2, 1], 6));
        // Another day it works.
        sandbox.set_gc(false);
        sandbox.begin_a_day();
        sandbox.record();
        assert_eq!((sandbox.numbers(), sandbox.size()), (vec![5, 4, 3, 2, 1], 5));
    });
}

/// They could fill the disk, and then there is no room for the new versions either.
#[cfg(unix)]
#[test]
fn a_git_that_fails_leaves_no_unfinished_files() {
    let broken =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("history-a_git_that_fails_leaves_no_unfinished_files/work/bin");
    let path = format!("{}:{}", broken.display(), std::env::var("PATH").unwrap());
    isolated("", &[("PATH", &path)], |sandbox| {
        sandbox.write(".gitignore", "bin\n");
        sandbox.record_versions(&[90, 60, 0].map(|days| days * 24));
        let script = "PATH=${PATH#*:}
            case \"$*\" in *' gc '*) touch \"$0-has-failed\" \"$GIT_DIR/objects/pack/tmp_pack_abcdef\"; exit 1 ;; esac
            exec git \"$@\"";
        sandbox.script("bin/git", script);
        sandbox.begin_a_day();
        sandbox.record();
        assert!(sandbox.root.join("bin/git-has-failed").exists());
        assert!(!sandbox.store().join("objects/pack/tmp_pack_abcdef").exists());
    });
}

/// Before it is packed, each version takes as much room as if it had nothing in common with the others.
#[test]
fn packing_makes_room_before_any_version_is_deleted() {
    isolated("", &[], |sandbox| {
        for number in 0..5 {
            sandbox.write("a", [noise(0), vec![number]].concat());
            sandbox.record();
        }
        let before = sandbox.history().size().unwrap();
        sandbox.write_holes(LIMIT - (3 << 20));
        sandbox.record();
        assert_eq!(sandbox.contents("a").len(), 5);
        assert!(sandbox.history().size().unwrap() < before);
    });
}

#[test]
fn a_folder_with_too_many_files_is_not_recorded() {
    isolated("", &[], |sandbox| {
        sandbox.write("a", "a\n");
        sandbox.list_files(99_999);
        sandbox.record();
        assert_eq!(sandbox.contents("a"), [b"a\n"]);
        sandbox.list_files(100_000);
        sandbox.refusal();
        // What is left out does not count.
        sandbox.history().leave_out(&sandbox.path("0"), true).unwrap();
        sandbox.record();
    });
}

#[test]
fn a_folder_that_is_too_large_from_the_start_is_not_recorded() {
    isolated("", &[], |sandbox| {
        sandbox.write_holes(LIMIT);
        let why = sandbox.refusal();
        assert!(why.contains("its files take more than 1 GB"), "{why}");
    });
}

/// Git needs a file for each object at first.
#[test]
fn many_small_files_are_packed() {
    isolated("", &[], |sandbox| {
        (0..10_001).for_each(|number| sandbox.write(&format!("{}/{number}", number % 100), number.to_string()));
        let loose = || {
            let count = sandbox.store_git(&["count-objects"]);
            count.split(' ').next().unwrap().parse::<usize>().unwrap()
        };
        sandbox.record();
        assert!(loose() > 10_000);
        sandbox.set_gc(true);
        sandbox.write("small", "small\n");
        sandbox.record();
        assert_eq!(sandbox.contents("small"), [b"small\n"]);
        sandbox.set_gc(false);
        sandbox.record();
        assert!(loose() > 10_000, "each try can fill the disk for a moment, so there is one a day");
        sandbox.begin_a_day();
        sandbox.record();
        assert_eq!(loose(), 0);
        assert_eq!(sandbox.contents("1/9901"), [b"9901"]);
        sandbox.write("new", "new\n");
        sandbox.record();
        let few = loose();
        sandbox.write("large", vec![0; 1 << 20]);
        sandbox.record();
        assert!(loose() > few, "packing takes time, and is not worth it for so few");
    });
}

/// Makes a file look as if it was written so many days ago.
fn set_age(path: &Path, days: u64) -> fs::File {
    let file = fs::File::options().write(true).open(path).unwrap();
    let age = std::time::Duration::from_secs(days * 24 * 60 * 60);
    file.set_modified(std::time::SystemTime::now() - age).unwrap();
    file
}

/// Such as that of a folder that is gone.
#[test]
fn a_history_that_nobody_uses_is_deleted() {
    isolated("", &[], |sandbox| {
        sandbox.write("a", "a\n");
        let history = sandbox.history();
        history.record().unwrap();
        let store = sandbox.store();
        let lock = store.with_extension("lock");
        let open_another = || drop(History::open(&sandbox.state(), &sandbox.home).unwrap());
        // A window has the folder open all the time, and nothing changes there.
        set_age(&lock, 31);
        open_another();
        sandbox.write("a", "other\n");
        history.record().unwrap();
        assert_eq!(sandbox.contents_in(&history, "a"), [&b"other\n"[..], b"a\n"]);
        history.leave_out(&sandbox.path("secret"), true).unwrap();
        drop(history);
        // What a clearing left that was killed in the middle.
        let cleared = store.with_extension("cleared");
        fs::create_dir(&cleared).unwrap();
        set_age(&lock, 29);
        open_another();
        assert!(store.exists());
        set_age(&lock, 31);
        open_another();
        assert!(!store.exists() && !cleared.exists());
        sandbox.record();
        assert_eq!(sandbox.contents("a"), [b"other\n"]);
        // Or a secret would be recorded when its owner comes back after a month.
        assert_eq!(sandbox.history().left_out().unwrap(), [sandbox.path("secret")]);
        open_another();
        assert!(store.exists(), "it was used just now");
    });
}

/// Files by their names with `/`: whether it is a link, and its content. Of a link, that is where it leads.
type Files = BTreeMap<String, (bool, Vec<u8>)>;

/// Reads a folder as the history should have it.
fn collect(folder: &Path, prefix: &str, files: &mut Files) {
    for entry in fs::read_dir(folder).unwrap().map(Result::unwrap) {
        let (path, name) = (entry.path(), format!("{prefix}{}", entry.file_name().to_str().unwrap()));
        if path.is_symlink() {
            files.insert(name, (true, fs::read_link(path).unwrap().into_os_string().into_encoded_bytes()));
        } else if path.is_dir() {
            collect(&path, &format!("{name}/"), files);
        } else {
            files.insert(name, (false, fs::read(path).unwrap()));
        }
    }
}

/// Puts something at a place, whatever is there or on the way.
fn make_room(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    for folder in path.ancestors().take_while(|folder| *folder != root) {
        if folder.is_symlink() || folder.is_file() {
            fs::remove_file(folder).unwrap();
        }
    }
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    path
}

#[derive(Clone, Debug)]
enum Step {
    Write(&'static str, &'static str),
    Rename(&'static str, &'static str),
    Delete(&'static str),
    #[cfg_attr(not(unix), allow(dead_code))]
    Link(&'static str, &'static str),
    Record,
}

fn any_step() -> impl Strategy<Value = Step> {
    // `a` is a file at one time and a folder at another.
    let mut names = vec!["a", "a/b", "a/b/c", "d.txt", "-m", "[x] é", "#"];
    // Windows does not allow these.
    if cfg!(unix) {
        names.extend(["*", ":(top)d.txt", "\nD", "D", "\"q\"\\", "a:b"]);
    }
    let name = prop::sample::select(names);
    // Some are equally long, so that only a look into the file shows the change.
    let content = prop::sample::select(vec!["", "x\n", "y\n", "z\r\n", "d.txt", "\0\0"]);
    prop_oneof![
        4 => (name.clone(), content).prop_map(|(name, content)| Step::Write(name, content)),
        1 => (name.clone(), name.clone()).prop_map(|(from, to)| Step::Rename(from, to)),
        1 => name.clone().prop_map(Step::Delete),
        1 => (name.clone(), name).prop_map(|(name, target)| Step::Link(name, target)),
        3 => Just(Step::Record),
    ]
}

fn take(root: &Path, step: &Step) {
    match step {
        Step::Write(name, content) => fs::write(make_room(root, name), content).unwrap(),
        // A folder cannot go into itself.
        Step::Rename(from, to) if !to.starts_with(from) && !from.starts_with(to) && root.join(from).exists() => {
            let aside = root.with_file_name("aside");
            fs::rename(root.join(from), &aside).unwrap();
            fs::rename(aside, make_room(root, to)).unwrap();
        }
        Step::Delete(name) => drop(make_room(root, name)),
        #[cfg(unix)]
        Step::Link(name, target) => std::os::unix::fs::symlink(target, make_room(root, name)).unwrap(),
        _ => {}
    }
}

#[test]
fn a_replacement_of_the_same_size_and_time_is_recorded() {
    isolated("", &[], |sandbox| {
        let history = sandbox.history();
        // Reproduce a disk on which Git only distinguishes whole seconds and sizes.
        sandbox.store_git(&["config", "core.checkStat", "minimal"]);
        sandbox.store_git(&["config", "core.trustctime", "false"]);
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
        let write = |path: &str, text: &str| {
            sandbox.write(path, text);
            fs::File::options().write(true).open(sandbox.path(path)).unwrap().set_modified(time).unwrap();
        };
        write("a/b", "x\n");
        write("other", "y\n");
        history.record().unwrap();
        fs::rename(sandbox.path("other"), sandbox.path("a/b")).unwrap();
        history.record_changes(&[sandbox.root.join("other"), sandbox.root.join("a/b")], &|| true).unwrap();
        assert_eq!(sandbox.contents("a/b"), [b"y\n", b"x\n"]);
        write("a/b", "z\n");
        history.record().unwrap();
        assert_eq!(sandbox.contents("a/b"), [b"z\n", b"y\n", b"x\n"]);
        // Each unknown ASCII path costs 64 bytes including the literal,icase prefix and a separator.
        let mut paths: Vec<_> = (0..128).map(|number| sandbox.root.join(format!("{number:047}"))).collect();
        write("a/b", "w\n");
        history.record_changes(&paths, &|| true).unwrap();
        assert_eq!(sandbox.contents("a/b")[0], b"z\n", "8192 bytes still leave unreported files alone");
        paths[127].as_mut_os_string().push("x");
        history.record_changes(&paths, &|| true).unwrap();
        assert_eq!(sandbox.contents("a/b"), [b"w\n", b"z\n", b"y\n", b"x\n"]);
        // Git keeps the indexed spelling on a case-insensitive disk. A hard link gives us the same alias elsewhere.
        sandbox.git(&["config", "core.ignorecase", "true"]);
        sandbox.git(&["add", "a/b"]);
        if !sandbox.root.join("a/B").exists() {
            fs::hard_link(sandbox.path("a/b"), sandbox.path("a/B")).unwrap();
        }
        write("a/B", "v\n");
        history.record_changes(&[sandbox.root.join("a/B")], &|| true).unwrap();
        assert_eq!(sandbox.contents("a/b")[0], b"v\n");
        write("δ", "s\n");
        write("unreported", "x\n");
        history.record().unwrap();
        write("δ", "t\n");
        write("unreported", "y\n");
        history.record_changes(&[sandbox.root.join("δ")], &|| true).unwrap();
        assert_eq!(sandbox.contents("δ"), [b"t\n", b"s\n"]);
        assert_eq!(sandbox.contents("unreported"), [b"x\n"]);
        // A watcher may report an alias that Git's own case folding does not recognise.
        write("δ", "u\n");
        history.record_changes(&[sandbox.root.join("Δ")], &|| true).unwrap();
        assert_eq!(sandbox.contents("δ"), [b"u\n", b"t\n", b"s\n"]);
        assert_eq!(sandbox.contents("unreported"), [b"y\n", b"x\n"]);
    });
}

#[test]
fn every_recorded_state_comes_back() {
    isolated("", &[], |sandbox| {
        let sandbox = Sandbox { root: sandbox.home.join("random"), opened: sandbox.home.join("random"), ..sandbox };
        let mut runner = TestRunner::new(Config {
            cases: 16,
            max_shrink_iters: 200,
            failure_persistence: None,
            ..Config::default()
        });
        let steps = prop::collection::vec(any_step(), 1..25);
        let result = runner.run(&steps, |steps| {
            let _ = fs::remove_dir_all(&sandbox.root);
            let _ = fs::remove_dir_all(sandbox.state());
            fs::create_dir(&sandbox.root).unwrap();
            let history = sandbox.history();
            let mut states = vec![BTreeMap::new()];
            for step in steps.iter().chain([&Step::Record]) {
                take(&sandbox.root, step);
                if matches!(step, Step::Record) {
                    history.record().unwrap();
                    let mut state = BTreeMap::new();
                    collect(&sandbox.root, "", &mut state);
                    states.push(state);
                }
            }
            let found = history.deleted().unwrap().into_iter();
            let found: BTreeMap<_, _> =
                found.map(|file| (file.path.clone(), history.read(&file.at, &file.path).unwrap())).collect();
            for name in states.iter().flat_map(BTreeMap::keys).collect::<std::collections::BTreeSet<_>>() {
                // A file that becomes a link is a change, even if it holds the same bytes.
                let changes = states.windows(2).filter(|pair| pair[0].get(name) != pair[1].get(name));
                let mut versions: Vec<_> = changes.filter_map(|pair| Some(pair[1].get(name)?.1.clone())).collect();
                versions.reverse();
                prop_assert_eq!(&sandbox.contents_in(&history, name), &versions, "{:?}", name);
                // What is gone is listed with its last content, unless it was a link. If the same content came under a new name in
                // the recording in which it went, Git may take that for the file.
                let is_gone = !states[states.len() - 1].contains_key(name);
                let went = states.windows(2).rev().find(|pair| is_gone && pair[0].contains_key(name));
                let last = went.map(|pair| (&pair[0][name], pair));
                let listed = found.get(&sandbox.path(name));
                match last {
                    Some(((false, content), pair)) => {
                        let has_new_name =
                            pair[1].iter().any(|(new, file)| !pair[0].contains_key(new) && file.1 == *content);
                        prop_assert!(listed == Some(content) || has_new_name && listed.is_none(), "{:?}", name);
                    }
                    _ => prop_assert_eq!(listed, None, "{:?}", name),
                }
            }
            Ok(())
        });
        result.unwrap();
    });
}

/// A secret that is left out must be in nothing that is recorded later, whatever signs its name has. What was recorded before
/// goes only with the whole history, and then nothing of it is left in our folder.
#[test]
fn what_is_left_out_is_in_no_later_recording_and_clearing_leaves_nothing() {
    isolated("", &[], |sandbox| {
        // Windows allows no `*` in a name.
        let star = if cfg!(unix) { "*" } else { "star" };
        let names = ["secret.env", "keys/deep/one", star, "!not", "plain", "keys.txt"];
        let write = |round: &str| names.iter().for_each(|name| sandbox.write(name, format!("{round} of {name}\n")));
        write("first");
        sandbox.record();
        let history = sandbox.history();
        for out in ["secret.env", "keys", star, "!not"] {
            history.leave_out(&sandbox.path(out), true).unwrap();
        }
        let mut left_out = ["!not", star, "keys", "secret.env"].map(|name| sandbox.path(name));
        left_out.sort_unstable();
        let mut left_out = left_out.to_vec();
        assert_eq!(history.left_out().unwrap(), left_out);
        for outside in ["../beside", ""] {
            let refused = history.leave_out(&sandbox.path(outside), true);
            assert!(matches!(refused, Err(Failure::Unsupported(_))), "{outside:?}: {refused:?}");
        }
        write("second");
        sandbox.write("keys/new", "second of keys/new\n");
        sandbox.record();
        let why = |name| history.why_not(&sandbox.path(name));
        assert!(why("keys/new").is_some_and(|why| why.contains("left out")));
        assert_eq!(why("keys.txt"), None);
        let everything = sandbox.everything();
        for name in names {
            let is_recorded = ["plain", "keys.txt"].contains(&name);
            assert_eq!(everything.contains(&format!("second of {name}\n")), is_recorded, "{name}");
            assert!(everything.contains(&format!("first of {name}\n")), "the past still holds {name}");
        }
        assert!(!everything.contains("second of keys/new"));
        assert_eq!((sandbox.recorded(), sandbox.deleted()), (vec!["keys.txt".to_owned(), "plain".into()], vec![]));

        // The rule is the name. A folder that got another one is recorded, and so is what was taken in again.
        fs::rename(sandbox.root.join("keys"), sandbox.root.join("locks")).unwrap();
        history.leave_out(&sandbox.path("secret.env"), false).unwrap();
        sandbox.record();
        assert_eq!(sandbox.recorded(), ["keys.txt", "locks/deep/one", "locks/new", "plain", "secret.env"]);

        history.clear().unwrap();
        assert_eq!(sandbox.everything(), "");
        let mut kept = Vec::new();
        let mut folders = vec![sandbox.store()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
                if entry.is_dir() { folders.push(entry) } else { kept.push(entry) }
            }
        }
        // No pack, no index, no list of what the branch was: only what a new store starts with.
        let is_new = |file: &PathBuf| ["HEAD", "config", "attributes"].iter().any(|name| file.ends_with(name));
        assert!(kept.iter().all(is_new), "{kept:?}");
        assert_eq!(sandbox.contents("plain"), [b""; 0]);
        left_out.retain(|name| *name != sandbox.path("secret.env"));
        assert_eq!(history.left_out().unwrap(), left_out, "what is left out stays so");
        sandbox.record();
        assert_eq!(sandbox.recorded(), ["keys.txt", "locks/deep/one", "locks/new", "plain", "secret.env"]);
    });
}

/// Half a store would fail in every later recording, and two windows must not undo each other's work.
#[test]
fn a_clearing_that_was_interrupted_is_finished_and_two_windows_agree() {
    isolated("", &[], |sandbox| {
        sandbox.write("a", "one\n");
        sandbox.record();
        let (first, second) = (sandbox.history(), sandbox.history());
        // As a clearing leaves it that was killed after its first step.
        let store = sandbox.store();
        fs::rename(&store, store.with_extension("cleared")).unwrap();
        sandbox.write("a", "two\n");
        second.record().unwrap();
        assert!(!store.with_extension("cleared").exists());
        let everything = sandbox.everything();
        assert!(everything.contains("two\n") && !everything.contains("one\n"), "{everything}");

        first.leave_out(&sandbox.path("a"), true).unwrap();
        second.leave_out(&sandbox.path("b"), true).unwrap();
        sandbox.write("a", "three\n");
        sandbox.write("b", "three too\n");
        second.record().unwrap();
        assert_eq!(
            (first.left_out().unwrap(), sandbox.everything().contains("three")),
            (vec![sandbox.path("a"), sandbox.path("b")], false)
        );
        first.clear().unwrap();
        assert_eq!((sandbox.everything(), second.versions(&sandbox.path("a"), None).unwrap()), (String::new(), vec![]));
        for name in ["a", "b"] {
            second.leave_out(&sandbox.path(name), false).unwrap();
        }
        assert_eq!(first.left_out().unwrap(), [""; 0]);
    });
}

/// The user must not take a secret for gone while it is still there.
#[cfg(unix)]
#[test]
fn clearing_fails_as_long_as_the_rest_of_an_interrupted_one_cannot_be_deleted() {
    use std::os::unix::fs::PermissionsExt;
    isolated("", &[], |sandbox| {
        sandbox.write("a", "secret\n");
        sandbox.record();
        let history = sandbox.history();
        let (store, cleared) = (sandbox.store(), sandbox.store().with_extension("cleared"));
        fs::rename(&store, &cleared).unwrap();
        let allow = |rights| fs::set_permissions(&cleared, fs::Permissions::from_mode(rights)).unwrap();
        allow(0o500);
        // Root may delete it all the same.
        if fs::write(cleared.join("new"), "").is_err() {
            let refused = history.clear();
            allow(0o700); // First, or a failure here would leave a folder that no later run can delete.
            assert!(matches!(refused, Err(Failure::Failed(_))));
        }
        history.clear().unwrap();
        assert!(!cleared.exists());

        // Something else can have its place, and then the store could not go there.
        sandbox.record();
        fs::write(&cleared, "").unwrap();
        assert!(matches!(history.clear(), Err(Failure::Failed(_))));
        fs::remove_file(&cleared).unwrap();
        history.clear().unwrap();
        assert!(!sandbox.everything().contains("secret"));
    });
}

/// If nobody can tell what is left out, a secret could be in any file.
#[test]
fn nothing_is_recorded_while_the_list_of_what_is_left_out_cannot_be_read() {
    isolated("", &[], |sandbox| {
        sandbox.write("a", "secret\n");
        let history = sandbox.history();
        let list = sandbox.store().with_extension("left-out");
        let is_refused = || {
            // The user hears which file to repair.
            let names_it = |failure| matches!(failure, Failure::Failed(why) if why.contains(list.to_str().unwrap()));
            assert!(names_it(history.record().unwrap_err()));
            assert!(history.leave_out(&sandbox.path("b"), true).is_err() && history.left_out().is_err());
        };
        fs::create_dir(&list).unwrap();
        is_refused();
        fs::remove_dir(&list).unwrap();
        history.leave_out(&sandbox.path("a"), true).unwrap();
        // It counts only as a whole, or one wrong byte would take a secret in again.
        let whole = fs::read(&list).unwrap();
        for length in 0..whole.len() {
            fs::write(&list, &whole[..length]).unwrap();
            is_refused();
        }
        fs::write(&list, whole.iter().map(|byte| if *byte == b'a' { 0xff } else { *byte }).collect::<Vec<_>>())
            .unwrap();
        is_refused();
        fs::write(&list, whole).unwrap();
        // A list that cannot be written, as on a full disk, leaves the old one.
        let new = list.with_extension("left-out.new");
        fs::create_dir(&new).unwrap();
        assert!(history.leave_out(&sandbox.path("b"), true).is_err());
        fs::remove_dir(&new).unwrap();
        assert_eq!(history.left_out().unwrap(), [sandbox.path("a")]);
        history.record().unwrap();
        assert!(!sandbox.everything().contains("secret"));
        history.leave_out(&sandbox.path("a"), false).unwrap();
        history.record().unwrap();
        assert_eq!(sandbox.recorded(), ["a"]);
    });
}

/// A tool can write a name in other letters. Where the system takes both for one file, it must stay left out.
#[test]
fn a_name_in_other_letters_counts_as_the_system_counts_it() {
    isolated("", &[], |sandbox| {
        sandbox.write("Keys ΟΣ/Ärger", "");
        sandbox.write("a", "");
        sandbox.history().leave_out(&sandbox.path("Keys ΟΣ"), true).unwrap();
        fs::rename(sandbox.root.join("Keys ΟΣ"), sandbox.root.join("other")).unwrap();
        fs::rename(sandbox.root.join("other"), sandbox.root.join("KEYS οσ")).unwrap();
        sandbox.record();
        let is_one_file = cfg!(any(windows, target_os = "macos"));
        assert_eq!(sandbox.recorded(), if is_one_file { vec!["a"] } else { vec!["KEYS οσ/Ärger", "a"] });
        sandbox.history().leave_out(&sandbox.path("KEYS οσ"), false).unwrap();
        assert_eq!(sandbox.history().left_out().unwrap().is_empty(), is_one_file);
    });
}

/// A language server can send a path like `keys/./secret`, and the window asks with it.
#[test]
fn every_spelling_of_a_path_leaves_out_the_same_file() {
    isolated("", &[], |sandbox| {
        // `é` as one character, and as `e` with an accent. A Mac has both for one file, and Git lists the first.
        let (one, two) = ("caf\u{e9}", "cafe\u{301}");
        sandbox.write("keys/secret", "secret");
        sandbox.write(&format!("{one}/menu"), "secret");
        sandbox.write("a", "");
        let history = sandbox.history();
        history.leave_out(&format!("{}/keys/./secret", sandbox.root.display()), true).unwrap();
        history.leave_out(&sandbox.path(two), true).unwrap();
        history.record().unwrap();
        assert_eq!(sandbox.recorded(), ["a"]);
        let why = history.why_not(&format!("{}/keys/./secret", sandbox.root.display()));
        assert_eq!(why.as_deref(), Some("This file is left out, so nothing new of it is recorded."));
        history.leave_out(&format!("{}/keys//secret", sandbox.root.display()), false).unwrap();
        history.leave_out(&sandbox.path(one), false).unwrap();
        assert_eq!(history.left_out().unwrap(), [""; 0]);

        // A user can write the list too, such as to repair it.
        history.leave_out(&sandbox.path(one), true).unwrap();
        for by_hand in ["keys/", "keys/./secret", "./keys//secret"] {
            let list = serde_json::to_string(&[by_hand, one]).unwrap();
            fs::write(sandbox.store().with_extension("left-out"), list).unwrap();
            sandbox.write("a", by_hand);
            history.record().unwrap();
            assert_eq!(sandbox.recorded(), ["a"], "{by_hand}");
            history.leave_out(&history.left_out().unwrap()[0], false).unwrap();
            assert_eq!(history.left_out().unwrap(), [sandbox.path(one)], "{by_hand}");
        }
        history.record().unwrap();
        for secret in ["keys/secret", "keys/./secret"] {
            let secret = format!("{}/{secret}", sandbox.root.display());
            let versions = history.versions(&secret, None).unwrap();
            assert_eq!(versions.into_iter().map(|version| version.path).collect::<Vec<_>>(), [secret]);
        }
    });
}

/// The file behind the link would be recorded under its own name, and the user would take the secret for safe.
#[cfg(unix)]
#[test]
fn a_link_is_not_left_out_but_the_user_hears_where_it_leads() {
    use std::os::unix::fs::symlink;
    isolated("", &[], |sandbox| {
        sandbox.write("config/secret", "secret");
        sandbox.write("elsewhere", "");
        for (target, link) in [("config/secret", "env"), ("config", "linked"), ("nothing", "broken"), ("/", "outside")]
        {
            symlink(target, sandbox.root.join(link)).unwrap();
        }
        let history = sandbox.history();
        for (path, reason) in [
            ("env", "a link leads from there to config/secret. Leave that out instead"),
            ("linked", "a link leads from there to config. Leave that out instead"),
            ("linked/secret", "a link leads from there to config/secret. Leave that out instead"),
            ("broken", "it is behind a link that leads nowhere"),
            ("outside", "a link leads from there to /, of which nothing is recorded here"),
        ] {
            let refused = history.leave_out(&sandbox.path(path), true);
            assert!(matches!(&refused, Err(Failure::Unsupported(why)) if why == reason), "{path}: {refused:?}");
        }
        assert_eq!(history.left_out().unwrap(), [""; 0]);
        // A file can become a link after it was left out. Then it must still be possible to take it in.
        history.leave_out(&sandbox.path("elsewhere"), true).unwrap();
        fs::remove_file(sandbox.root.join("elsewhere")).unwrap();
        symlink("config", sandbox.root.join("elsewhere")).unwrap();
        history.leave_out(&sandbox.path("elsewhere"), false).unwrap();
        assert_eq!(history.left_out().unwrap(), [""; 0]);
    });
}

/// On a full disk, Git cannot even prepare the store, and clearing is what makes room. Here Git fails for another reason.
#[test]
fn a_store_that_git_cannot_use_can_still_be_cleared() {
    isolated("", &[], |sandbox| {
        sandbox.write("a", "one\n");
        sandbox.record();
        fs::write(sandbox.store().join("config"), "[broken").unwrap();
        let history = sandbox.history();
        assert!(history.record().is_err());
        history.clear().unwrap();
        history.record().unwrap();
        assert_eq!(sandbox.contents("a"), [b"one\n"]);
        fs::remove_dir_all(sandbox.store()).unwrap();
        history.clear().unwrap();
    });
}

/// Or one window would take in again what the other has just left out.
#[test]
fn two_windows_that_leave_something_out_at_once_lose_nothing() {
    isolated("", &[], |sandbox| {
        let (windows, sandbox) = ([sandbox.history(), sandbox.history()], &sandbox);
        std::thread::scope(|scope| {
            for (window, history) in windows.iter().enumerate() {
                scope.spawn(move || {
                    for file in 0..50 {
                        history.leave_out(&sandbox.path(&format!("{window}-{file}")), true).unwrap();
                    }
                });
            }
        });
        assert_eq!(windows[0].left_out().unwrap().len(), 100);
    });
}
