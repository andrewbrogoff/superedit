//! What a user does with Git: stage one of two changes, commit it, and wait for a slow hook. With the real backend program, real
//! repositories and real files. Only the window is the one that GPUI has for tests.
//!
//! Git sees settings and a home folder made for the test, and never those of the person who runs it.

#[path = "../../ui/tests/workspace/screen.rs"]
#[allow(dead_code, reason = "the tests of `ui` need more of it")]
mod screen;

use futures::{SinkExt, channel::mpsc, executor::block_on};
use protocol::{Outbox, frame};
use screen::{Screen, empty_folder};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};
use ui::Link;

/// How long a test waits for something that must happen, however slow the machine is.
const PATIENCE: Duration = Duration::from_secs(60);

const SETTINGS: &str = "
[user]
    name = Test
    email = test@example.invalid
[init]
    defaultBranch = main
[maintenance]
    auto = false
[core]
    autocrlf = false
";

/// Lets a program see only the settings in this folder, and no repository around it.
fn isolate(program: &str, home: &Path) -> Command {
    let mut command = Command::new(program);
    for (name, _) in env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("GIT_")) {
        command.env_remove(name);
    }
    command
        .envs([("HOME", home), ("USERPROFILE", home), ("XDG_CONFIG_HOME", home), ("GIT_CEILING_DIRECTORIES", home)])
        .env("GIT_CONFIG_GLOBAL", home.join("settings"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("LC_ALL", "C");
    command
}

/// Starts the backend program and connects it to an interface.
fn connect(home: PathBuf) -> impl Fn() -> io::Result<Link> {
    move || {
        let mut backend = isolate(env!("CARGO_BIN_EXE_superedit"), &home);
        let mut backend = backend.arg("--backend").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let (mut input, mut output) = (backend.stdin.take().unwrap(), backend.stdout.take().unwrap());
        let outbox = Arc::new(Outbox::new());
        let queue = outbox.clone();
        thread::spawn(move || {
            while let Some(message) = queue.next() {
                frame::write_frame(&mut input, &message).unwrap();
            }
        });
        let (mut send, receive) = mpsc::channel(16);
        thread::spawn(move || {
            while let Ok(Some(message)) = frame::read_frame(&mut output) {
                if block_on(send.send(message)).is_err() {
                    break;
                }
            }
            drop(output);
            backend.wait().unwrap();
        });
        Ok(Link { outbox, receive })
    }
}

struct Project {
    home: PathBuf,
    folder: PathBuf,
}

/// The committed text of `file`: the numbers from 1 to 60.
fn lines() -> Vec<String> {
    (1..=60).map(|number| number.to_string()).collect()
}

impl Project {
    fn new(name: &str) -> Self {
        let home = empty_folder(name);
        // Tools name files by their real place.
        let home = if cfg!(windows) { home } else { home.canonicalize().unwrap() };
        fs::write(home.join("settings"), SETTINGS).unwrap();
        let project = Self { folder: home.join("project"), home };
        fs::create_dir(&project.folder).unwrap();
        project.git(&["init", "--quiet"]);
        project.write(&lines());
        project.git(&["add", "."]);
        project.git(&["commit", "--quiet", "--message=first"]);
        project
    }

    fn write(&self, lines: &[String]) {
        fs::write(self.folder.join("file"), lines.join("\n") + "\n").unwrap();
    }

    /// Runs Git as the user would in a terminal, and returns what it prints.
    fn git(&self, arguments: &[&str]) -> String {
        let output = isolate("git", &self.home).current_dir(&self.folder).args(arguments).output().unwrap();
        assert!(output.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    }

    /// Only the lines that a commit or the files on disk have changed.
    fn changed_lines(&self, arguments: &[&str]) -> Vec<String> {
        let diff = self.git(&[arguments, &["--unified=0", "--format="]].concat());
        let is_change =
            |line: &&str| line.starts_with(['+', '-']) && !line.starts_with("+++") && !line.starts_with("---");
        diff.lines().filter(is_change).map(String::from).collect()
    }

    /// Puts a program in the place of a hook, or of anything else that Git starts.
    fn script(&self, place: &str, script: &str) -> PathBuf {
        let place = self.folder.join(place);
        fs::write(&place, format!("#!/bin/sh\n{script}\n")).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&place, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        place
    }

    fn open(&self, answer: &str) -> Window {
        let folder = self.folder.to_str().unwrap();
        let mut screen = Screen::open(connect(self.home.clone()), &self.home.join("state"), folder);
        // The messages come from other threads, which the test window does not expect.
        screen.cx.executor().allow_parking();
        screen.click(answer);
        Window(screen)
    }
}

struct Window(Screen);

impl Window {
    /// Waits until something is to be seen. The clock of the test window only moves when it is told to.
    #[track_caller]
    fn sees(&mut self, name: &str) -> &mut Screen {
        self.until(name, |screen| screen.sees(name))
    }

    #[track_caller]
    fn until(&mut self, what: &str, is_so: impl Fn(&mut Screen) -> bool) -> &mut Screen {
        let start = Instant::now();
        while !is_so(&mut self.0) {
            assert!(start.elapsed() < PATIENCE, "this did not happen: {what}");
            thread::sleep(Duration::from_millis(5));
            self.0.wait(5);
        }
        &mut self.0
    }
}

/// Changes a file in two places, stages the first of them, and commits that.
fn commit_one_of_two_changes(project: &Project, branch: &str) {
    let mut lines = lines();
    lines[4] = "five".into();
    lines[49] = "fifty".into();
    project.write(&lines);
    let mut window = project.open("button:Trust");
    window.sees(&format!("branch:{branch}")).press("alt-0");
    window.sees("change:Changes:file:M").double_click("change:Changes:file:M");
    window.sees("keyboard:Change 1 of 2, line 5").press("space");
    window.sees("change:Staged:file:M");
    window.sees("keyboard:Change 1 of 1, line 50").press("ctrl-k").type_text("Only five").press("ctrl-enter");
    window.until("the commit", |screen| !screen.sees("change:Staged:file:M"));
    window.sees("work:Committed: Only five");
    assert_eq!(project.changed_lines(&["show"]), ["-5", "+five"]);
    assert_eq!(project.changed_lines(&["diff"]), ["-50", "+fifty"]);
    assert_eq!(project.git(&["log", "-1", "--format=%B|%an"]).trim(), "Only five\n|Test");
    window.sees("change:Changes:file:M");
    window.0.kill();
}

#[test]
fn only_the_staged_change_is_in_the_commit() {
    commit_one_of_two_changes(&Project::new("git-one-of-two"), "main");
}

#[test]
fn a_linked_worktree_works_the_same() {
    let main = Project::new("git-worktree");
    main.git(&["worktree", "add", "--quiet", "../linked"]);
    commit_one_of_two_changes(&Project { folder: main.home.join("linked"), home: main.home.clone() }, "linked");
    assert_eq!(main.git(&["log", "--format=%s"]).trim(), "first", "the other worktree is on its own branch");
}

/// Whether a commit has been running for this many seconds or longer. Nobody knows how long a busy computer takes for the rest.
fn is_committing(screen: &mut Screen, seconds: u64) -> bool {
    (seconds..PATIENCE.as_secs()).any(|seconds| screen.sees(&format!("work:Committing… {seconds} s")))
}

#[test]
fn the_window_works_on_during_a_slow_hook_and_shows_what_a_hook_says() {
    let project = Project::new("git-hook");
    project.script(
        ".git/hooks/pre-commit",
        "echo started > started; for i in $(seq 1200); do test -e go && exit; sleep 0.05; done",
    );
    fs::write(project.folder.join("new"), "new\n").unwrap();
    let mut window = project.open("button:Trust");
    window.sees("tree:file").press("ctrl-k");
    window.sees("button:Stage all").type_text("Slow");
    window.0.click("button:Stage all");
    window.sees("button:Commit").press("ctrl-enter");
    let started = project.folder.join("started");
    window.until("the hook", |_| started.exists());
    window.until("the clock", |screen| is_committing(screen, 0)).press("alt-1").double_click("tree:file");
    window.until("the file", |screen| !screen.texts().is_empty()).type_text("typed").press("ctrl-s");
    let file = project.folder.join("file");
    // Windows lets nobody read a file at the moment in which it is replaced.
    window.until("the save", |_| fs::read_to_string(&file).is_ok_and(|text| text.starts_with("typed1\n")));
    window.0.wait(3000);
    assert!(is_committing(&mut window.0, 3));
    assert_eq!(project.git(&["log", "--format=%s"]).trim(), "first");
    fs::write(project.folder.join("go"), "").unwrap();
    window.until("the commit", |screen| !is_committing(screen, 0));
    assert_eq!(project.git(&["log", "-1", "--format=%s", "--name-only"]).trim(), "Slow\n\nnew");

    project.script(".git/hooks/pre-commit", "echo 'file:1: too long'; echo 'not good' >&2; exit 1");
    window.0.press("ctrl-k");
    window.sees("button:Stage all").click("button:Stage all");
    window.sees("button:Commit").type_text("Refused").press("ctrl-enter");
    window.sees("output says:file:1: too long\nnot good");
    assert!(window.0.sees("commit message:Refused"));
    window.0.kill();
}

#[test]
fn a_hook_that_hangs_is_stopped() {
    let project = Project::new("git-stop");
    project.script(".git/hooks/pre-commit", "echo checking; echo started > started; sleep 60");
    fs::write(project.folder.join("new"), "new\n").unwrap();
    let mut window = project.open("button:Trust");
    window.sees("tree:file").press("ctrl-k");
    window.sees("button:Stage all").type_text("Stopped");
    window.0.click("button:Stage all");
    window.sees("button:Commit").press("ctrl-enter");
    let started = project.folder.join("started");
    window.until("the hook", |_| started.exists());
    window.sees("button:Stop the commit").click("button:Stop the commit");
    window.sees("output:The commit was stopped, and there is no new one");
    assert!(window.0.sees("output says:checking") && window.0.sees("commit message:Stopped"));
    assert_eq!(project.git(&["log", "--format=%s"]).trim(), "first");
    window.0.kill();
}

/// The settings of a repository can name a program that Git starts whenever it looks for changes.
#[test]
fn nothing_of_a_folder_runs_until_the_user_trusts_it() {
    let project = Project::new("git-trust");
    let program = project.script(".git/program", "echo ran > \"$(dirname \"$0\")/ran\"");
    let ran = project.folder.join(".git/ran");
    project.git(&["config", "core.fsmonitor", &program.to_str().unwrap().replace('\\', "/")]);
    fs::write(project.folder.join("other"), "").unwrap();
    let mut window = project.open("button:Do not trust");
    window.sees("tree:file").double_click("tree:file");
    window.until("the file", |screen| !screen.texts().is_empty()).type_text("1").press("ctrl-s");
    window.until("the save", |screen| !screen.sees("●:file")).press("alt-0 space enter ctrl-k ctrl-enter");
    // Everything there is to do for the file system is done once the news of a later change is there.
    fs::write(project.folder.join("later"), "").unwrap();
    window.0.press("alt-1");
    window.sees("tree:later").press("alt-0");
    assert!(window.0.sees("changes say:Git is off until you trust this folder."));
    let history = project.home.join("state/history");
    assert!(!ran.exists() && !history.exists());

    window.0.click("button:Trust…");
    window.0.click("button:Trust");
    window.sees("change:Changes:file:M");
    assert!(ran.exists(), "this test would not notice anything");
    window.until("the local history", |_| history.exists());

    // The same once the user has taken their trust back.
    window.0.press("alt-shift-o").type_text("stop tru").press("enter").click("button:Stop trusting").press("alt-1");
    // The backend from before may use it for another moment. After that, nothing may happen at three changes in a row.
    let (start, mut names, mut quiet) = (Instant::now(), 0.., 0);
    while quiet < 3 {
        assert!(start.elapsed() < Duration::from_secs(30), "Git still runs the program");
        let name = format!("later-{}", names.next().unwrap());
        fs::write(project.folder.join(&name), "").unwrap();
        window.sees(&format!("tree:{name}"));
        quiet = if ran.exists() { 0 } else { quiet + 1 };
        let _ = fs::remove_file(&ran);
    }
    window.0.press("alt-0");
    window.sees("changes say:Git is off until you trust this folder.");
    window.0.kill();
}
