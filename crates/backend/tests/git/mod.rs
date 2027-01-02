//! What the interface can rely on with Git, tried with the real program. The backend runs in a process of its own, so that it and Git
//! neither see nor touch the settings of the person who runs the tests.

use crate::support::{Interface, empty_folder, names_in, save_request, saved, stamp, text_of};
use crate::{end, history, start, this_program};
use protocol::{
    ChangeKind, Event, Failure, FileState, FileStatus, GitRequest, HistoryRequest, LineChange, NewEnvironment, Outcome,
    ProjectKind, PushTo, Request, Response, Side, SwitchTo, Version,
};
use std::hash::{BuildHasher, RandomState};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;
use std::{env, fs, process, thread};

pub const TESTS: &[(&str, fn())] = &[
    ("git_answers_for_the_open_folder_and_for_the_repository_of_each_file", places),
    ("the_interface_hears_what_git_does_elsewhere", news_of_every_kind_of_repository),
    ("a_folder_can_become_a_repository_while_it_is_open", new_repository),
    ("a_repository_that_git_makes_slowly_is_noticed", slowly_made_repository),
    ("git_does_not_run_in_a_folder_that_is_not_trusted", untrusted_repository),
    ("a_slow_hook_holds_up_only_git", slow_hook),
    ("a_commit_can_be_stopped_while_git_is_busy_with_it", stopped_commit),
    ("git_begins_with_nothing_more_once_the_trust_is_gone", waiting_without_trust),
    ("a_switch_can_be_stopped_while_git_is_busy_with_it", stopped_switch),
    ("a_switch_and_what_writes_files_take_turns", turns),
    ("a_save_that_waits_for_a_switch_is_finished_when_the_backend_ends", end_during_switch),
    ("a_server_that_hangs_holds_up_only_the_network", silent_server),
    ("only_the_half_of_a_pull_that_writes_files_holds_up_a_save", pull),
    ("a_fetch_ends_with_the_trust", fetch_without_trust),
    ("a_push_ends_with_the_trust", push_without_trust),
    ("a_missing_git_is_explained", missing_git),
    ("all_changes_of_a_file_are_undone_if_they_are_still_those_that_the_user_has_seen", undone_file),
    ("a_deleted_file_comes_back_as_git_has_it_and_never_over_something", undone_deletion),
    #[cfg(unix)]
    ("a_repository_behind_a_link_is_not_trusted", link_to_a_stranger),
    #[cfg(unix)]
    ("the_marks_of_a_file_behind_a_link_have_the_stamp_of_that_file", opened_through_a_link),
];

const SETTINGS: &str = "
[user]
    name = Test
    email = test@example.invalid
[init]
    defaultBranch = main
[maintenance]
    auto = false
[protocol \"file\"]
    allow = always
[core]
    excludesFile = ~/ignored
";

/// A folder for one test, with settings for Git.
pub struct Home(pub PathBuf);

pub struct TemporaryHome {
    home: Home,
    _folder: tempfile::TempDir,
}

impl std::ops::Deref for TemporaryHome {
    type Target = Home;

    fn deref(&self) -> &Self::Target {
        &self.home
    }
}

impl Drop for TemporaryHome {
    fn drop(&mut self) {
        #[cfg(unix)]
        drop(crate::support::OpenAgain(&self.home.0));
    }
}

impl Home {
    pub fn new(name: &str, settings: &str) -> Self {
        Self::at(empty_folder(name), settings)
    }

    pub fn isolated(name: &str) -> TemporaryHome {
        let folder = tempfile::Builder::new().prefix(name).tempdir().unwrap();
        let path = text_of(&folder.path().canonicalize().unwrap()).trim_start_matches(r"\\?\").into();
        TemporaryHome { home: Self::at(path, ""), _folder: folder }
    }

    /// Outside superedit's own repository, even when Cargo puts its tests inside it.
    pub fn outside() -> Self {
        Self::at(temporary_folder(), "")
    }

    fn at(home: PathBuf, settings: &str) -> Self {
        fs::write(home.join("ignored"), "note\n").unwrap();
        fs::write(home.join("settings"), format!("{SETTINGS}{settings}")).unwrap();
        Self(home)
    }

    /// Lets a program see only this folder's settings. The tests are inside superedit's own repository, which must not be found.
    pub fn isolate<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        // Git sets some for its hooks. If the tests are started by one, these would lead them into the user's repository. Those for pip
        // are the user's own settings.
        for (name, _) in env::vars_os() {
            if ["GIT_", "PIP_"].iter().any(|start| name.to_string_lossy().starts_with(start)) {
                command.env_remove(name);
            }
        }
        command
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("XDG_CONFIG_HOME", &self.0)
            .env("GIT_CONFIG_GLOBAL", self.0.join("settings"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", &self.0)
            .env("LC_ALL", "C")
    }

    /// Writes the user's `tools.json`.
    pub fn set_tools(&self, tools: &serde_json::Value) {
        let folder = self.0.join(".config/superedit");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("tools.json"), tools.to_string()).unwrap();
    }

    /// A backend that is not started yet.
    pub fn command(&self) -> Command {
        let mut command = this_program();
        self.isolate(command.arg("--backend"));
        command
    }

    pub fn backend(&self) -> (Child, Interface) {
        start(&mut self.command())
    }

    /// Runs Git as the user would in a terminal.
    pub fn git(&self, folder: &Path, arguments: &[&str]) {
        let status = self.isolate(Command::new("git").current_dir(folder).args(arguments)).status().unwrap();
        assert!(status.success(), "git {arguments:?} failed");
    }

    /// What Git says to a question.
    pub fn output(&self, folder: &Path, arguments: &[&str]) -> String {
        let output = self.isolate(Command::new("git").current_dir(folder).args(arguments)).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    /// Makes a repository with one commit, in which `file` has the lines a, b and c.
    pub fn repository(&self, name: &str) -> PathBuf {
        let folder = self.0.join(name);
        fs::create_dir_all(&folder).unwrap();
        self.git(&folder, &["init", "--quiet"]);
        fs::write(folder.join("file"), "a\nb\nc\n").unwrap();
        self.git(&folder, &["add", "."]);
        self.git(&folder, &["commit", "--quiet", "--message=first"]);
        folder
    }
}

pub fn status(interface: &mut Interface) -> (String, Vec<FileStatus>) {
    match interface.ask(Request::Git(GitRequest::Status)) {
        Ok(Response::Status { branch, files, .. }) => (branch, files),
        other => panic!("{other:?}"),
    }
}

fn changed_lines(interface: &mut Interface, file: &Path) -> Result<Vec<LineChange>, Failure> {
    lines_of(interface.ask(Request::Git(GitRequest::ChangedLines { path: text_of(file) })))
}

fn lines_of(answer: Result<Response, Failure>) -> Result<Vec<LineChange>, Failure> {
    match answer? {
        Response::ChangedLines { changes, .. } => Ok(changes),
        other => panic!("{other:?}"),
    }
}

fn marks(changes: &[(u32, u32, u32)]) -> Result<Vec<LineChange>, Failure> {
    let change = |&(start, added, removed): &(u32, u32, u32)| LineChange { start, added, removed };
    Ok(changes.iter().map(change).collect())
}

/// Stages all of a file.
pub fn stage(interface: &mut Interface, file: &Path) {
    let request = GitRequest::ApplyFiles { paths: vec![text_of(file)], side: Side::Unstaged, solved: false };
    assert_eq!(interface.ask(Request::Git(request)), Ok(Response::LeftOut(vec![])));
}

/// The request to commit what is staged now.
pub fn commit_request(interface: &mut Interface) -> Request {
    match interface.ask(Request::Git(GitRequest::Status)) {
        Ok(Response::Status { stamp, .. }) => Request::Git(GitRequest::Commit { message: "slow".into(), seen: stamp }),
        other => panic!("{other:?}"),
    }
}

fn modified(file: &Path) -> FileStatus {
    FileStatus { path: text_of(file), staged: None, unstaged: Some(ChangeKind::Modified) }
}

fn places() {
    let home = Home::new("git-places", "");
    let project = home.repository("projects/one");
    let library = home.repository("library");
    home.git(&project, &["submodule", "--quiet", "add", &text_of(&library), "library"]);
    home.git(&project, &["commit", "--quiet", "--message=submodule"]);
    home.git(&project, &["worktree", "add", "--quiet", "../linked"]);
    fs::create_dir(project.join("deep")).unwrap();
    let linked = home.0.join("projects/linked");
    let submodule = project.join("library");
    for folder in [&project, &submodule, &linked] {
        fs::write(folder.join("file"), "a\nB\nc\nd\n").unwrap();
    }
    let changed = marks(&[(1, 1, 1), (3, 1, 0)]);
    let (child, mut interface) = home.backend();

    // The projects are in a folder that is no repository itself.
    interface.open(&home.0.join("projects"), true);
    let answer = interface.ask(Request::Git(GitRequest::Status));
    assert!(matches!(&answer, Err(Failure::Unsupported(why)) if why.contains("not in a Git repository")), "{answer:?}");
    for file in [project.join("file"), submodule.join("file"), linked.join("file")] {
        assert_eq!(changed_lines(&mut interface, &file), changed, "{}", file.display());
        let committed = interface.ask(Request::Git(GitRequest::LastCommit { path: text_of(&file) }));
        assert!(matches!(&committed, Ok(Response::File { text, .. }) if text == "a\nb\nc\n"), "{committed:?}");
    }
    fs::write(home.0.join("projects/note"), "text\n").unwrap();
    assert_eq!(changed_lines(&mut interface, &home.0.join("projects/note")), marks(&[]));

    interface.open(&project, true);
    let (branch, files) = status(&mut interface);
    assert_eq!((branch.as_str(), files), ("main", vec![modified(&project.join("file")), modified(&submodule)]));
    assert_eq!(changed_lines(&mut interface, &submodule.join("file")), changed);

    // The whole repository counts, not only the part that is open.
    interface.open(&project.join("deep"), true);
    assert_eq!(status(&mut interface).0, "main");
    assert_eq!(changed_lines(&mut interface, &project.join("file")), changed);

    interface.open(&linked, true);
    assert_eq!(status(&mut interface), ("linked".into(), vec![modified(&linked.join("file"))]));
    interface.open(&submodule, true);
    assert_eq!(status(&mut interface), ("main".into(), vec![modified(&submodule.join("file"))]));
    end(child, interface);
}

/// Waits until everything that happened before is told, because news keeps its order. Returns whether some of it was about Git.
fn settle(interface: &mut Interface, folder: &Path, round: &str) -> bool {
    let note = folder.join("note");
    fs::write(&note, round).unwrap();
    let told = Event::FileChanged { path: text_of(&note), stamp: Some(stamp(round)) };
    let mut about_git = false;
    interface.wait_for(|event| {
        if let Event::FileChanged { path, .. } | Event::DirChanged { path } = event {
            assert!(Path::new(path).starts_with(folder), "news from outside the open folder: {path}");
        }
        about_git |= *event == Event::GitChanged;
        *event == told
    });
    about_git
}

/// Changes one thing at a time in a terminal. Each must be heard, and then the status must be the new one.
fn listen(home: &Home, folder: &Path) {
    let (child, mut interface) = home.backend();
    interface.open(folder, true);
    let (first, _) = status(&mut interface);
    let added = || FileStatus { path: text_of(&folder.join("new")), staged: Some(ChangeKind::Added), unstaged: None };
    fs::write(folder.join("new"), "text\n").unwrap();
    let steps: [(&[&str], &str, Vec<FileStatus>); 7] = [
        (&["add", "new"], &first, vec![added()]),
        (&["commit", "--quiet", "--message=second"], &first, vec![]),
        (&["switch", "--quiet", "--create", "other"], "other", vec![]),
        (&["reset", "--quiet", "--soft", "HEAD~"], "other", vec![added()]),
        (&["commit", "--quiet", "--message=third"], "other", vec![]),
        (&["branch", "--move", "renamed"], "renamed", vec![]),
        (&["fetch", "--quiet", "."], "renamed", vec![]),
    ];
    for (command, branch, files) in steps {
        settle(&mut interface, folder, &format!("before {command:?}"));
        // If our own questions caused news, the interface would ask again for ever.
        status(&mut interface);
        changed_lines(&mut interface, &folder.join("new")).unwrap();
        assert!(!settle(&mut interface, folder, &format!("asked before {command:?}")));

        home.git(folder, command);
        let expected = (branch.to_string(), files);
        loop {
            interface.wait_for(|event| *event == Event::GitChanged);
            if status(&mut interface) == expected {
                break;
            }
        }
    }
    end(child, interface);
}

fn temporary_folder() -> PathBuf {
    // An interrupted test can leave a repository behind. In a new PID namespace even the next run can have its number.
    let tag = RandomState::new().hash_one(process::id());
    let folder = env::temp_dir().join(format!("superedit-git-{tag:x}"));
    fs::create_dir(&folder).unwrap();
    // macOS reaches its temporary folder through a link. Windows adds a prefix to paths without links.
    text_of(&folder.canonicalize().unwrap()).trim_start_matches(r"\\?\").into()
}

fn news_of_every_kind_of_repository() {
    let home = Home::new("git-news", "");
    let plain = home.repository("plain");
    let deep = home.repository("above").join("deep");
    fs::create_dir(&deep).unwrap();
    home.git(&home.repository("main"), &["worktree", "add", "--quiet", "../linked"]);
    let outer = home.repository("outer");
    home.git(&outer, &["submodule", "--quiet", "add", &text_of(&plain), "inner"]);
    // Git's folder does not have to be called `.git`. This one is not inside Cargo's `target`, or the watcher would leave it out anyway.
    let elsewhere = Home::outside();
    let apart = elsewhere.repository("apart");
    elsewhere.git(&apart, &["init", "--quiet", "--separate-git-dir=../store"]);
    // Git before 2.45 does not know this setting, and then this is one more plain repository.
    let newer = Home::new("git-news-reftable", "[init]\n    defaultRefFormat = reftable\n");
    let reftable = newer.repository("reftable");
    let linked = home.0.join("linked");
    thread::scope(|scope| {
        for folder in [plain, deep, linked, outer.join("inner")] {
            let home = &home;
            scope.spawn(move || listen(home, &folder));
        }
        scope.spawn(|| listen(&newer, &reftable));
        scope.spawn(|| listen(&elsewhere, &apart));
    });
    // Nothing leads to Git's folder for a while. What happens there meanwhile is no news.
    let (child, mut interface) = elsewhere.backend();
    interface.open(&apart, true);
    let (pointer, kept) = (apart.join(".git"), elsewhere.0.join("pointer"));
    fs::rename(&pointer, &kept).unwrap();
    assert!(settle(&mut interface, &apart, "without a pointer"));
    fs::write(elsewhere.0.join("store/new"), "").unwrap();
    // Twice, because news that comes together is sorted by its path.
    settle(&mut interface, &apart, "after the change");
    settle(&mut interface, &apart, "after its news");
    fs::rename(&kept, &pointer).unwrap();
    assert!(settle(&mut interface, &apart, "with the pointer"));
    let other = elsewhere.repository("other");
    fs::write(&pointer, "gitdir: ../other/.git").unwrap();
    assert!(settle(&mut interface, &apart, "with another store"));
    elsewhere.git(&other, &["commit", "--quiet", "--allow-empty", "--message=there"]);
    // Windows tells the news of each watched folder apart, so what happens in the store can come after what is written here later.
    interface.wait_for(|event| *event == Event::GitChanged);
    settle(&mut interface, &apart, "after a commit there");

    // Without its folder it is no repository any more.
    fs::remove_dir_all(other.join(".git")).unwrap();
    // Windows can give up a watched folder before it has told what was deleted in it. Then everything is looked at again.
    interface.wait_for(|event| matches!(event, Event::GitChanged | Event::ChangesMissed));
    end(child, interface);
    fs::remove_dir_all(elsewhere.0).unwrap();
}

fn new_repository() {
    let home = Home::new("git-new", "");
    let folder = home.0.join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("note"), "").unwrap();
    let (child, mut interface) = home.backend();
    interface.open(&folder, true);
    // Twice, because a repository can also be deleted and made again.
    for round in ["first", "second"] {
        assert!(matches!(interface.ask(Request::Git(GitRequest::Status)), Err(Failure::Unsupported(_))));
        home.git(&folder, &["init", "--quiet"]);
        // The open folder also has a new entry now.
        let mut wanted = vec![Event::GitChanged, Event::DirChanged { path: text_of(&folder) }];
        interface.wait_for(|event| {
            wanted.retain(|still| still != event);
            wanted.is_empty()
        });
        assert_eq!(status(&mut interface), ("main".into(), vec![]));
        home.git(&folder, &["switch", "--quiet", "--create", round]);
        while status(&mut interface).0 != round {
            interface.wait_for(|event| *event == Event::GitChanged);
        }
        // Only the log of `HEAD` changes with such a commit, and there was none before the first one.
        for commit in ["one", "two"] {
            settle(&mut interface, &folder, &format!("{round} before {commit}"));
            home.git(&folder, &["commit", "--quiet", "--allow-empty", "--message", commit]);
            interface.wait_for(|event| *event == Event::GitChanged);
        }
        settle(&mut interface, &folder, &format!("{round} before its end"));
        // Moved away, it is gone at once. Otherwise the news of its files could come before.
        fs::rename(folder.join(".git"), home.0.join(round)).unwrap();
        assert!(
            settle(&mut interface, &folder, &format!("{round} is gone")),
            "nobody told that the repository is gone"
        );
    }
    assert!(matches!(interface.ask(Request::Git(GitRequest::Status)), Err(Failure::Unsupported(_))));
    end(child, interface);
}

/// With many templates, `git init` fills `.git` for a while. Until it is done, Git does not take it for a repository, and may
/// find another one around it.
fn slowly_made_repository() {
    let home = Home::new("git-slow", "");
    let around = home.repository("around");
    for place in [&home.0, &around] {
        let made = home.repository("made");
        home.git(&made, &["switch", "--quiet", "--create", "made"]);
        let folder = place.join("folder");
        fs::create_dir(&folder).unwrap();
        let (child, mut interface) = home.backend();
        interface.open(&folder, true);
        fs::create_dir(folder.join(".git")).unwrap();
        // Now the backend has looked, and did not find this one.
        interface.wait_for(|event| *event == Event::DirChanged { path: text_of(&folder) });
        let mut names = names_in(&made.join(".git"));
        names.sort_by_key(|name| name == "HEAD");
        for name in names {
            fs::rename(made.join(".git").join(&name), folder.join(".git").join(&name)).unwrap();
        }
        loop {
            interface.wait_for(|event| *event == Event::GitChanged);
            let answer = interface.ask(Request::Git(GitRequest::Status));
            if matches!(answer, Ok(Response::Status { branch, .. }) if branch == "made") {
                break;
            }
        }
        // From now on its news is heard.
        settle(&mut interface, &folder, "before the switch");
        home.git(&folder, &["switch", "--quiet", "--create", "other"]);
        interface.wait_for(|event| *event == Event::GitChanged);
        end(child, interface);
        fs::remove_dir_all(&made).unwrap();
    }
}

fn untrusted_repository() {
    let home = Home::new("git-untrusted", "");
    let folder = home.repository("project");
    let (child, mut interface) = home.backend();
    interface.open(&folder, false);
    home.git(&folder, &["commit", "--quiet", "--allow-empty", "--message=second"]);
    assert!(!settle(&mut interface, &folder, "after the commit"));
    for request in [GitRequest::Branches, GitRequest::Switch(SwitchTo::New("other".into())), FETCH] {
        assert_eq!(interface.ask(Request::Git(request)), Err(Failure::Untrusted));
    }
    end(child, interface);
}

/// From now on a commit in this repository tells that it has `started`, and then waits until there is a file `go`.
pub fn make_hook_slow(folder: &Path) {
    make_slow(folder, "pre-commit");
}

fn make_slow(folder: &Path, hook_name: &str) {
    // It waits for the test, but not for ever, so that a failed test leaves nothing running.
    // Without the trap, Bash goes on after Ctrl+C if the program that it waits for ends well at that moment.
    let hook =
        "#!/bin/sh\ntrap 'exit 1' INT\ntouch started\nfor i in $(seq 600); do [ -e go ] && exit; sleep 0.1; done\n";
    fs::create_dir_all(folder.join(".git/hooks")).unwrap();
    let hook_file = folder.join(".git/hooks").join(hook_name);
    fs::write(&hook_file, hook).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&hook_file, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

fn slow_hook() {
    let home = Home::new("git-hook", "");
    let folder = home.repository("project");
    make_hook_slow(&folder);
    fs::write(folder.join("file"), "changed\n").unwrap();

    let (child, mut interface) = home.backend();
    interface.open(&folder, true);
    stage(&mut interface, &folder.join("file"));
    let commit = commit_request(&mut interface);
    let commit = interface.request(commit);
    let lines = interface.request(Request::Git(GitRequest::ChangedLines { path: text_of(&folder.join("file")) }));
    interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if path.ends_with("started")));

    let note = folder.join("saved");
    assert_eq!(interface.ask(save_request(&note, "text", None)), saved("text"));
    interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if *path == text_of(&note)));
    assert!(!interface.is_answered(commit) && !interface.is_answered(lines));

    fs::write(folder.join("go"), "").unwrap();
    let answer = interface.answer(commit);
    assert_eq!(answer, Ok(Response::Done));
    // It was asked before the commit was made, and answered after it.
    assert_eq!(lines_of(interface.answer(lines)), marks(&[]));
    end(child, interface);
}

fn stopped_commit() {
    let home = Home::new("git-stop", "");
    let folder = home.repository("project");
    make_hook_slow(&folder);
    fs::write(folder.join("file"), "changed\n").unwrap();
    let (child, mut interface) = home.backend();
    interface.open(&folder, true);
    stage(&mut interface, &folder.join("file"));
    // It is too early, and must not reach the commit that comes later.
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    let body = commit_request(&mut interface);
    let commit = interface.request(body.clone());
    interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if path.ends_with("started")));
    // Whoever takes back their trust can still stop it.
    interface.open(&folder, false);
    assert!(!interface.is_answered(commit));
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    let answer = interface.answer(commit);
    assert!(matches!(answer, Ok(Response::CommitStopped { made: Some(false), .. })), "{answer:?}");

    interface.open(&folder, true);
    fs::write(folder.join("go"), "").unwrap();
    assert_eq!(interface.ask(body), Ok(Response::Done));
    end(child, interface);
}

/// Here Git is busy with a status until there is a file `go`, because a filter of the user holds it up.
fn slow_status(name: &str) -> (Home, PathBuf) {
    let home = Home::new(name, "");
    let folder = home.repository("project");
    let slow = "touch started; for i in $(seq 600); do [ -e go ] && break; sleep 0.1; done; cat";
    home.git(&folder, &["config", "filter.slow.clean", slow]);
    fs::write(folder.join(".git/info/attributes"), "file filter=slow\n").unwrap();
    fs::write(folder.join("file"), "a\nb\nd\n").unwrap();
    (home, folder)
}

fn ask_slowly(interface: &mut Interface, folder: &Path) -> u64 {
    interface.open(folder, true);
    let status = interface.request(Request::Git(GitRequest::Status));
    interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if path.ends_with("started")));
    status
}

/// What was asked for with trust can still wait behind something else when that is taken back.
fn waiting_without_trust() {
    let (home, folder) = slow_status("git-waiting");
    let (child, mut interface) = home.backend();
    ask_slowly(&mut interface, &folder);
    let paths = vec![text_of(&folder.join("file"))];
    let staging =
        interface.request(Request::Git(GitRequest::ApplyFiles { paths, side: Side::Unstaged, solved: false }));
    let commit = GitRequest::Commit { message: "none".into(), seen: stamp("") };
    let commit = interface.request(Request::Git(commit));
    let switch = interface.request(switch_request(SwitchTo::New("other".into())));
    interface.open(&folder, false);
    fs::write(folder.join("go"), "").unwrap();
    for request in [staging, commit, switch] {
        assert_eq!(interface.answer(request), Err(Failure::Untrusted));
    }
    assert_eq!(home.output(&folder, &["diff", "--cached", "--name-only"]), "");
    interface.open(&folder, true);
    stage(&mut interface, &folder.join("file"));

    // What writes files waits for a switch.
    let folder = home.repository("switching");
    make_slow(&folder, "post-checkout");
    interface.open(&folder, true);
    interface.request(switch_request(SwitchTo::New("other".into())));
    interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if path.ends_with("started")));
    let [file, path] = ["a.js", "jsconfig.json"].map(|name| text_of(&folder.join(name)));
    let check = interface.request(Request::CheckJavaScript { file, path });
    interface.open(&folder, false);
    fs::write(folder.join("go"), "").unwrap();
    assert_eq!(interface.answer(check), Err(Failure::Untrusted));
    end(child, interface);

    // The window can end the backend before it says that the trust is gone.
    let (home, folder) = slow_status("git-waiting-at-the-end");
    let (child, mut interface) = home.backend();
    ask_slowly(&mut interface, &folder);
    let paths = vec![text_of(&folder.join("file"))];
    let staging =
        interface.request(Request::Git(GitRequest::ApplyFiles { paths, side: Side::Unstaged, solved: false }));
    let commit = GitRequest::Commit { message: "none".into(), seen: stamp("") };
    let commit = interface.request(Request::Git(commit));
    interface.close();
    // This one is answered as soon as the backend begins to end.
    assert!(matches!(interface.answer(commit), Ok(Response::CommitStopped { .. })));
    fs::write(folder.join("go"), "").unwrap();
    assert_eq!(interface.answer(staging), Err(Failure::Untrusted));
    end(child, interface);
}

/// Also while Git is busy with something else, such as a status that a filter of the user holds up. Neither the answer nor what is saved
/// then waits for that. The same goes for a commit.
fn stopped_switch() {
    let (home, folder) = slow_status("git-stop-switch");
    let (child, mut interface) = home.backend();
    let status = ask_slowly(&mut interface, &folder);
    let to_commit = Request::Git(GitRequest::Commit { message: "none".into(), seen: stamp("") });
    let commit = interface.request(to_commit.clone());
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    let stopped = Response::CommitStopped { made: Some(false), said: String::new() };
    assert_eq!(interface.answer(commit), Ok(stopped));
    let switch = interface.request(switch_request(SwitchTo::New("other".into())));
    let save = interface.request(save_request(&folder.join("new"), "mine\n", None));
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    assert_eq!(interface.answer(save), saved("mine\n"));
    let stopped = Response::Switched { switched: false, has_begun: false, said: String::new() };
    assert_eq!(interface.answer(switch), Ok(stopped));
    // Only the last one is stopped, also if that is a new project.
    let commit = interface.request(to_commit);
    let path = text_of(&home.0.join("new"));
    let project = Request::CreateProject {
        path,
        kind: ProjectKind::Empty,
        parent: false,
        repository: true,
        environment: NewEnvironment::No,
    };
    let project = interface.request(project);
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    assert!(!interface.is_answered(status));
    fs::write(folder.join("go"), "").unwrap();
    assert_eq!(interface.answer(commit), Err(Failure::Stale));
    let stopped = Some(Failure::Failed("Git was stopped".into()));
    let made =
        Response::ProjectCreated { without_repository: stopped, without_environment: None, without_pytest: None };
    assert_eq!(interface.answer(project), Ok(made));
    // Neither is done later, and a second answer would end this test.
    let Ok(Response::Branches(branches)) = interface.ask(Request::Git(GitRequest::Branches)) else { panic!() };
    assert_eq!(branches.len(), 1);
    end(child, interface);
}

fn switch_request(to: SwitchTo) -> Request {
    Request::Git(GitRequest::Switch(to))
}

/// Makes the branch `other`, on which `file` has other lines. `gone` was there when the folder was recorded.
fn two_branches(home: &Home, folder: &Path) {
    home.git(folder, &["switch", "--quiet", "--create", "other"]);
    fs::write(folder.join("file"), "theirs\n").unwrap();
    home.git(folder, &["commit", "--quiet", "--all", "--message=other"]);
    home.git(folder, &["switch", "--quiet", "main"]);
}

/// The hook runs after the switch, and Git is not finished before that. What is asked for then waits, and what was asked for before is
/// finished before Git looks at the files.
fn turns() {
    let home = Home::new("git-turns", "");
    let folder = home.repository("project");
    two_branches(&home, &folder);
    for name in ["moved", "trashed", "gone"] {
        fs::write(folder.join(name), name).unwrap();
    }
    let (child, mut interface) = start(home.command().env("XDG_DATA_HOME", home.0.join("data")));
    let state = Some(text_of(&home.0.join("state")));
    let open = Request::OpenFolder { path: text_of(&folder), trusted: true, chosen: vec![], history: state };
    assert_eq!(interface.ask(open), Ok(Response::Done));
    history::next_state(&mut interface);
    fs::remove_file(folder.join("gone")).unwrap();
    let [Version { at, path, .. }] = &history::gone(&mut interface)[..] else { panic!() };
    let put_back = Request::History(HistoryRequest::PutBack { at: at.clone(), path: path.clone() });
    let place = |name: &str| text_of(&folder.join(name));
    let Ok(Response::Identity(Some(identity))) = interface.ask(Request::Identity { path: place("trashed") }) else {
        panic!()
    };

    make_slow(&folder, "post-checkout");
    let switch = interface.request(switch_request(SwitchTo::Local("other".into())));
    interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if path.ends_with("started")));
    let second = interface.request(switch_request(SwitchTo::New("third".into())));
    let waiting = [
        (save_request(&folder.join("file"), "mine\n", Some(stamp("a\nb\nc\n"))), Err(Failure::Conflict)),
        (save_request(&folder.join("new"), "mine\n", None), saved("mine\n")),
        (Request::Create { path: place("made"), folder: false }, Ok(Response::Done)),
        (Request::Move { from: place("moved"), to: place("there"), open: vec![] }, Ok(Response::Done)),
        #[cfg(target_os = "linux")]
        (Request::Trash { path: place("trashed"), identity }, Ok(Response::Done)),
        (put_back, Ok(Response::Done)),
        (Request::CheckJavaScript { file: place("main.js"), path: place("jsconfig.json") }, Ok(Response::Done)),
    ];
    #[cfg(not(target_os = "linux"))]
    drop(identity); // Nothing of a test goes to the real trash.
    let waiting = waiting.map(|(request, right)| (interface.request(request), right));
    // Only the second switch stops, and all of them still wait for the first one.
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    assert!(matches!(interface.answer(second), Ok(Response::Switched { switched: false, .. })));
    thread::sleep(Duration::from_millis(300));
    for (id, right) in &waiting {
        assert!(!interface.is_answered(*id), "this did not wait: {right:?}");
    }
    assert_eq!(names_in(&folder), [".git", "file", "moved", "started", "trashed"]);
    // Reading goes on.
    let read = interface.ask(Request::ReadFile { path: place("file") });
    assert!(matches!(&read, Ok(Response::File { text, .. }) if text == "theirs\n"), "{read:?}");

    fs::write(folder.join("go"), "").unwrap();
    assert!(matches!(interface.answer(switch), Ok(Response::Switched { switched: true, .. })));
    for (id, right) in waiting {
        assert_eq!(interface.answer(id), right);
    }
    assert_eq!(fs::read_to_string(folder.join("file")).unwrap(), "theirs\n");

    // The other way round: a long text is not on the disk yet when the switch is asked for.
    home.git(&folder, &["switch", "--quiet", "main"]);
    let long = "x".repeat(text::MAX_BYTES);
    let save = interface.request(save_request(&folder.join("file"), &long, Some(stamp("a\nb\nc\n"))));
    let switch = interface.request(switch_request(SwitchTo::Local("other".into())));
    assert!(interface.answer(save) == saved(&long));
    let answer = interface.answer(switch);
    assert!(
        matches!(&answer, Ok(Response::Switched { switched: false, has_begun: false, said }) if said.contains("file")),
        "{answer:?}"
    );
    assert!(fs::read_to_string(folder.join("file")).unwrap() == long);
    end(child, interface);
}

/// The end stops the switch, as for a commit.
fn end_during_switch() {
    // Not on a disk that all the other tests use at the same time: the save has only three seconds.
    let home = Home::isolated("git-end-switch");
    let folder = home.repository("project");
    make_slow(&folder, "post-checkout");
    let (child, mut interface) = home.backend();
    interface.open(&folder, true);
    interface.request(switch_request(SwitchTo::New("other".into())));
    interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if path.ends_with("started")));
    interface.request(Request::Create { path: text_of(&folder.join("made")), folder: true });
    interface.request(save_request(&folder.join("made/note"), "text", None));
    thread::sleep(Duration::from_millis(300));
    assert!(!folder.join("made").exists());
    end(child, interface);
    assert_eq!(fs::read_to_string(folder.join("made/note")).unwrap(), "text");
}

const FETCH: GitRequest = GitRequest::Fetch { branch: None };

fn not_begun() -> Result<Response, Failure> {
    Ok(Response::Remote { outcome: Outcome::NotDone { has_begun: false, was_stopped: true }, said: String::new() })
}

/// A folder that is trusted no more, or another folder.
fn fetch_without_trust() {
    let home = Home::new("git-trust-fetch", "");
    let folder = home.repository("project");
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    home.git(&folder, &["remote", "add", "origin", &format!("http://{}/project", server.local_addr().unwrap())]);
    let (child, mut interface) = home.backend();
    for (next, trusted) in [(&*folder, false), (folder.parent().unwrap(), true)] {
        interface.open(&folder, true);
        let fetch = interface.request(Request::Git(FETCH));
        let _connection = server.accept().unwrap();
        // The same again changes nothing.
        interface.open(&folder, true);
        assert!(!interface.is_answered(fetch));
        interface.open(next, trusted);
        assert_eq!(interface.answer(fetch), not_begun());
    }
    end(child, interface);
}

/// The hook still runs, and nothing has gone to the server.
fn push_without_trust() {
    let home = Home::new("git-trust-push", "");
    let folder = home.repository("project");
    home.git(&folder, &["clone", "--quiet", "--bare", ".", "../server"]);
    home.git(&folder, &["remote", "add", "origin", "../server"]);
    home.git(&folder, &["commit", "--quiet", "--allow-empty", "--message=mine"]);
    make_slow(&folder, "pre-push");
    let (child, mut interface) = home.backend();
    interface.open(&folder, true);
    let agreed = Some(PushTo { remote: "origin".into(), branch: "main".into() });
    let push = interface.request(Request::Git(GitRequest::Push { branch: "main".into(), agreed }));
    interface
        .wait_for(|event| matches!(event, Event::FileChanged { path, stamp: Some(_) } if path.ends_with("started")));
    interface.open(&folder, false);
    let Ok(Response::Remote { outcome, .. }) = interface.answer(push) else { panic!("no answer") };
    assert_eq!(outcome, Outcome::NotDone { has_begun: true, was_stopped: true });
    end(child, interface);
    let commits = |folder: &Path| home.output(folder, &["rev-parse", "main"]);
    assert_ne!(commits(&folder), commits(&home.0.join("server")));
}

/// The server takes the connection and never says a word.
fn silent_server() {
    let home = Home::new("git-silent", "");
    let folder = home.repository("project");
    make_slow(&folder, "post-checkout");
    fs::write(folder.join("file"), "changed\n").unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    home.git(&folder, &["remote", "add", "origin", &format!("http://{}/project", server.local_addr().unwrap())]);
    let (child, mut interface) = home.backend();
    interface.open(&folder, true);
    let fetch = interface.request(Request::Git(FETCH));
    let connection = server.accept().unwrap();

    // All of this would wait for the server if Git did one thing at a time.
    assert_eq!(status(&mut interface).1, [modified(&folder.join("file"))]);
    stage(&mut interface, &folder.join("file"));
    let commit = commit_request(&mut interface);
    assert_eq!(interface.ask(commit), Ok(Response::Done));
    let switch = interface.request(switch_request(SwitchTo::New("other".into())));
    interface.wait_for(|event| matches!(event, Event::FileChanged { path, .. } if path.ends_with("started")));
    // Each Stop reaches only what it is for.
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    assert!(matches!(interface.answer(switch), Ok(Response::Switched { switched: true, .. })));
    assert!(!interface.is_answered(fetch));
    assert_eq!(interface.ask(Request::StopRemote), Ok(Response::Done));
    assert_eq!(interface.answer(fetch), not_begun());
    drop(connection);
    end(child, interface);
}

fn pull() {
    let home = Home::new("git-pull", "");
    let folder = home.repository("project");
    home.git(&folder, &["clone", "--quiet", ".", "../server"]);
    home.git(&folder, &["remote", "add", "origin", "../server"]);
    home.git(&folder, &["fetch", "--quiet"]);
    home.git(&folder, &["branch", "--quiet", "--set-upstream-to=origin/main"]);
    fs::write(home.0.join("server/file"), "theirs\n").unwrap();
    home.git(&home.0.join("server"), &["commit", "--quiet", "--all", "--message=theirs"]);
    make_slow(&folder, "pre-commit");
    make_slow(&folder, "post-merge");
    let (child, mut interface) = home.backend();
    interface.open(&folder, true);
    let done = Ok(Response::Remote { outcome: Outcome::Done, said: String::new() });
    assert_eq!(interface.ask(Request::Git(FETCH)), done);
    let has_started = |interface: &mut Interface| {
        let is_it =
            |event: &Event| matches!(event, Event::FileChanged { path, stamp: Some(_) } if path.ends_with("started"));
        interface.wait_for(is_it);
    };
    let save = |name: &str| save_request(&folder.join(name), "mine\n", None);

    // The pull waits for a commit, and the save does not wait for either.
    let commit = commit_request(&mut interface);
    let commit = interface.request(commit);
    has_started(&mut interface);
    let forward = || Request::Git(GitRequest::FastForward { branch: "main".into() });
    let stopped = interface.request(forward());
    assert_eq!(interface.ask(save("first")), saved("mine\n"));
    assert_eq!(interface.ask(Request::StopRemote), Ok(Response::Done));
    assert_eq!(interface.answer(stopped), not_begun());
    let forward = interface.request(forward());
    fs::remove_file(folder.join("started")).unwrap();
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    assert!(matches!(interface.answer(commit), Ok(Response::CommitStopped { made: Some(false), .. })));

    // Now Git writes files, and is not finished before the hook is.
    has_started(&mut interface);
    let second = interface.request(save("second"));
    thread::sleep(Duration::from_millis(300));
    assert!(!interface.is_answered(forward) && !interface.is_answered(second));
    // The end stops the pull, and then saves.
    end(child, interface);
    assert_eq!(fs::read_to_string(folder.join("second")).unwrap(), "mine\n");
    assert_eq!(fs::read_to_string(folder.join("file")).unwrap(), "theirs\n");
}

fn missing_git() {
    let home = Home::new("git-missing", "");
    let folder = home.repository("project");
    let (child, mut interface) = start(home.command().env("PATH", "/nowhere"));
    interface.open(&folder, true);
    let answer = interface.ask(Request::Git(GitRequest::Status));
    assert!(matches!(&answer, Err(Failure::Unsupported(why)) if why.contains("git-scm.com")), "{answer:?}");
    // The changes of files are told all the same.
    settle(&mut interface, &folder, "still here");

    // An agent needs Git's ignore rules in a working copy. A plain folder can still be checked without Git.
    let read = |interface: &mut Interface, root: &Path| {
        let file = root.join("a.py");
        fs::write(&file, "saved").unwrap();
        let open = Request::OpenAgentFolder { path: text_of(root), chosen: vec![] };
        assert_eq!(interface.ask(open), Ok(Response::Done));
        interface.ask(Request::ReadSource { path: text_of(&file) })
    };
    let inside = folder.join("src");
    fs::create_dir(&inside).unwrap();
    assert_eq!(read(&mut interface, &inside), answer);
    // A directory must get the file error even when Git is missing.
    let directory = inside.join("folder.py");
    fs::create_dir(&directory).unwrap();
    let why = interface.ask(Request::ReadSource { path: text_of(&directory) });
    assert!(
        matches!(&why, Err(Failure::Unsupported(message)) if message.contains("Choose a regular source file")),
        "{why:?}"
    );
    // Cargo's test folder can be inside superedit's own checkout.
    let plain = temporary_folder();
    let saved = read(&mut interface, &plain);
    end(child, interface);
    fs::remove_dir_all(plain).unwrap();
    assert!(matches!(&saved, Ok(Response::File { text, .. }) if text == "saved"), "{saved:?}");
}

/// The settings of a repository can name programs that Git starts. The user has only trusted the open folder.
#[cfg(unix)]
fn link_to_a_stranger() {
    let home = Home::new("git-stranger", "");
    let folder = home.repository("project");
    let stranger = home.repository("stranger");
    let witness = home.0.join("witness");
    home.git(&stranger, &["config", "filter.evil.clean", &format!("tee '{}'", text_of(&witness))]);
    fs::write(stranger.join(".gitattributes"), "* filter=evil\n").unwrap();
    fs::write(stranger.join("file"), "changed\n").unwrap();
    std::os::unix::fs::symlink(&stranger, folder.join("link")).unwrap();

    let (child, mut interface) = home.backend();
    interface.open(&folder, true);
    for path in [folder.join("link/file"), stranger.join("file"), folder.join("../stranger/file")] {
        let answer = changed_lines(&mut interface, &path);
        assert!(matches!(answer, Err(Failure::Unsupported(_) | Failure::Failed(_))), "{answer:?}");
    }
    assert!(!witness.exists());
    // This is what must not happen: once it is trusted, its program runs.
    interface.open(&stranger, true);
    assert_eq!(changed_lines(&mut interface, &stranger.join("file")), marks(&[(0, 1, 3)]));
    assert!(witness.exists());
    end(child, interface);
}

/// The window draws the marks only if they are for the text that it has. So Git's stamp of a file must be the one that reading
/// the file gives, also in a folder that was opened through a link: there it is made of the place of the file too.
#[cfg(unix)]
fn opened_through_a_link() {
    let home = Home::new("git-through-a-link", "");
    let project = home.repository("project");
    let link = home.0.join("link");
    std::os::unix::fs::symlink(&project, &link).unwrap();
    fs::write(project.join("file"), "a\nB\nc\n").unwrap();
    let (child, mut interface) = home.backend();
    interface.open(&link, true);
    let path = text_of(&link.join("file"));
    let read = interface.ask(Request::ReadFile { path: path.clone() });
    let Ok(Response::File { stamp, .. }) = read else { panic!("{read:?}") };
    assert_ne!(stamp, crate::support::stamp("a\nB\nc\n"));
    let marked = interface.ask(Request::Git(GitRequest::ChangedLines { path }));
    assert_eq!(marked, Ok(Response::ChangedLines { stamp: Some(stamp), changes: marks(&[(1, 1, 1)]).unwrap() }));
    end(child, interface);
}

/// What would be lost now.
pub fn to_undo(interface: &mut Interface, file: &Path) -> FileState {
    match interface.ask(Request::UndoFile { path: text_of(file), seen: None }) {
        Ok(Response::ToUndo(seen)) => seen,
        other => panic!("{other:?}"),
    }
}

fn undo(interface: &mut Interface, file: &Path, seen: FileState) -> Result<Response, Failure> {
    interface.ask(Request::UndoFile { path: text_of(file), seen: Some(seen) })
}

fn undone_file() {
    let home = Home::new("git-undo-file", "");
    let project = home.repository("project");
    let file = project.join("file");
    let (child, mut interface) = home.backend();
    interface.open(&project, false);
    let request = Request::UndoFile { path: text_of(&file), seen: None };
    assert_eq!(interface.ask(request.clone()), Err(Failure::Untrusted));
    interface.open(&project, true);

    // Of a text that cannot be opened here, the window could not show the history.
    fs::write(&file, b"\xff\xfea\0").unwrap();
    stage(&mut interface, &file);
    fs::write(&file, "seen\n").unwrap();
    assert!(!to_undo(&mut interface, &file).is_text);
    // What is staged stays staged, and is what the file goes back to.
    fs::write(&file, "staged\n").unwrap();
    stage(&mut interface, &file);
    assert_eq!(interface.ask(request.clone()), Err(Failure::Stale));
    fs::write(&file, "seen\n").unwrap();
    let seen = to_undo(&mut interface, &file);
    assert_eq!((seen.file, seen.is_staged, seen.is_text), (Some(stamp("seen\n")), true, true));

    // Another program writes, or stages, between the question and the answer.
    fs::write(&file, "never seen\n").unwrap();
    assert_eq!(undo(&mut interface, &file, seen), Err(Failure::Stale));
    assert_eq!(fs::read_to_string(&file).unwrap(), "never seen\n");
    // Git takes both kinds of line endings for the same here, so its changes look like those of before.
    fs::write(project.join(".git/info/attributes"), "file text eol=lf\n").unwrap();
    fs::write(&file, "seen\r\n").unwrap();
    assert_eq!(to_undo(&mut interface, &file).changes, seen.changes);
    assert_eq!(undo(&mut interface, &file, seen), Err(Failure::Stale));
    fs::write(&file, "never seen\n").unwrap();
    stage(&mut interface, &file);
    fs::write(&file, "seen\n").unwrap();
    assert_eq!(undo(&mut interface, &file, seen), Err(Failure::Stale));
    fs::write(&file, "staged\n").unwrap();
    stage(&mut interface, &file);
    fs::write(&file, "seen\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let set = |mode| fs::set_permissions(&file, PermissionsExt::from_mode(mode)).unwrap();
        set(0o400);
        // Root may write everything.
        if fs::File::options().write(true).open(&file).is_err() {
            let refused = undo(&mut interface, &file, seen);
            assert!(matches!(&refused, Err(Failure::Failed(why)) if why.contains("may not change it")), "{refused:?}");
        }
        set(0o740);
        // That the file may be run is a change too.
        assert_eq!(undo(&mut interface, &file, seen), Err(Failure::Stale));
        let seen = to_undo(&mut interface, &file);
        assert_eq!(undo(&mut interface, &file, seen), Ok(Response::Done));
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
        set(0o600);
    }
    #[cfg(windows)]
    assert_eq!(undo(&mut interface, &file, seen), Ok(Response::Done));
    assert_eq!(fs::read_to_string(&file).unwrap(), "staged\n");
    let staged = FileStatus { path: text_of(&file), staged: Some(ChangeKind::Modified), unstaged: None };
    assert_eq!(status(&mut interface).1, [staged]);

    // The stamp of a larger file would not name all of it.
    fs::write(&file, vec![b'a'; text::MAX_BYTES + 1]).unwrap();
    assert_eq!(interface.ask(request.clone()), Err(Failure::TooLarge));
    fs::write(&file, vec![b'a'; text::MAX_BYTES]).unwrap();
    to_undo(&mut interface, &file);
    let outside = Request::UndoFile { path: text_of(&home.0), seen: None };
    assert!(matches!(interface.ask(outside), Err(Failure::Unsupported(_))));
    let without = home.0.join("without");
    fs::create_dir(&without).unwrap();
    interface.open(&without, true);
    let answer = interface.ask(request);
    assert!(matches!(&answer, Err(Failure::Unsupported(why)) if why.contains("not in a Git repository")), "{answer:?}");
    end(child, interface);
}

fn undone_deletion() {
    let home = Home::new("git-undo-deletion", "");
    let project = home.repository("project");
    let file = project.join("deep/er/program");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "text\n").unwrap();
    home.git(&project, &["add", "--chmod=+x", "deep"]);
    fs::remove_dir_all(project.join("deep")).unwrap();
    let (child, mut interface) = home.backend();
    interface.open(&project, true);
    let seen = to_undo(&mut interface, &file);
    assert_eq!(seen.file, None);

    // An agent makes it again before the user has answered, or something else with its name.
    fs::create_dir(project.join("deep")).unwrap();
    fs::write(project.join("deep/er"), "only here").unwrap();
    let refused = undo(&mut interface, &file, seen);
    assert!(matches!(&refused, Err(Failure::Unsupported(why)) if why.contains("has its name")), "{refused:?}");
    assert_eq!(fs::read_to_string(project.join("deep/er")).unwrap(), "only here");
    fs::remove_file(project.join("deep/er")).unwrap();
    fs::create_dir_all(&file).unwrap();
    let refused = undo(&mut interface, &file, seen);
    assert!(matches!(&refused, Err(Failure::Unsupported(why)) if why.contains("has its name")), "{refused:?}");
    fs::remove_dir(&file).unwrap();
    fs::write(&file, "only here").unwrap();
    assert_eq!(undo(&mut interface, &file, seen), Err(Failure::Stale));
    fs::remove_dir_all(project.join("deep")).unwrap();

    assert_eq!(undo(&mut interface, &file, seen), Ok(Response::Done));
    assert_eq!(fs::read_to_string(&file).unwrap(), "text\n");
    assert_eq!(names_in(file.parent().unwrap()), ["program"]);
    // With the same rights that Git would give it.
    home.git(&project, &["diff", "--exit-code"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let rights = |file: &Path| fs::metadata(file).unwrap().permissions().mode();
        let ours = rights(&file);
        fs::remove_file(&file).unwrap();
        home.git(&project, &["restore", "deep/er/program"]);
        assert_eq!(ours, rights(&file));
        // Only who may read it may run it.
        fs::set_permissions(&file, PermissionsExt::from_mode(0o600)).unwrap();
        let seen = to_undo(&mut interface, &file);
        assert_eq!(undo(&mut interface, &file, seen), Ok(Response::Done));
        assert_eq!(rights(&file) & 0o777, 0o700);
        // It is not gone only because nobody may look. Root may.
        let folder = file.parent().unwrap();
        fs::set_permissions(folder, PermissionsExt::from_mode(0o0)).unwrap();
        if fs::symlink_metadata(&file).is_err() {
            let refused = interface.ask(Request::UndoFile { path: text_of(&file), seen: None });
            assert!(matches!(&refused, Err(Failure::Failed(_))), "{refused:?}");
        }
        fs::set_permissions(folder, PermissionsExt::from_mode(0o700)).unwrap();
    }
    end(child, interface);
}
