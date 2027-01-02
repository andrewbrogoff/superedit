//! A repository to try things in, that neither sees nor touches the settings of the person who runs the tests.
//!
//! `Repo` starts Git with the environment of its own process, and a test cannot safely change that. So each test starts
//! the test program again, for itself alone, with a home folder and an environment made for it.

use git::Repo;
use protocol::{ChangeKind, Event, Failure, FileStatus, GitRequest, Hunk, LineChange, LineKind, Response, Side, Stamp};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::{env, fs};

/// Who commits, and no clean-up work in the background: that could still run when the test is over.
const PLAIN: &str = "
[user]
    name = Test
    email = test@example.invalid
[init]
    defaultBranch = main
[maintenance]
    auto = false
";

/// Settings that a user may have. Most of them would break us if we did not overrule them.
pub const HOSTILE: &str = "
[core]
    attributesFile = ~/attributes
    whitespace = trailing-space,space-before-tab,tab-in-indent
[diff]
    context = 0
    external = echo
    interHunkContext = 9
    mnemonicPrefix = true
    noPrefix = true
    relative = true
    renames = copies
    submodule = diff
    suppressBlankEmpty = true
[diff \"hostile\"]
    command = echo
    textconv = echo
[color]
    ui = always
[status]
    branch = true
    renames = copies
    short = true
    showStash = true
    showUntrackedFiles = no
[apply]
    whitespace = fix
[commit]
    cleanup = strip
[i18n]
    commitEncoding = ISO-8859-1
";

/// Runs a test in a process of its own, where Git has the given settings and environment variables.
pub fn isolated<Test: Fn(Sandbox)>(settings: &str, environment: &[(&str, &str)], test: Test) {
    const HOME: &str = "SUPEREDIT_TEST_HOME";
    if let Some(home) = env::var_os(HOME) {
        let home = PathBuf::from(home);
        return test(Sandbox { opened: home.join("work"), root: home.join("work"), home });
    }

    // The name of the closure holds the name of the test: "git::staging::some_test::{{closure}}".
    let name = std::any::type_name::<Test>().trim_start_matches("git::").trim_end_matches("::{{closure}}");
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name.replace("::", "-"));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(home.join("work")).unwrap();
    fs::write(home.join("plain"), PLAIN).unwrap();
    fs::write(home.join("settings"), format!("{PLAIN}{settings}")).unwrap();
    fs::write(home.join("attributes"), "*.hostile diff=hostile\n").unwrap();
    assert!(plain_git(&home, &home.join("work")).args(["init", "--quiet"]).status().unwrap().success());

    let mut command = Command::new(env::current_exe().unwrap());
    forget_git_variables(&mut command);
    let output = command
        .args(["--exact", name, "--nocapture"])
        .env(HOME, &home)
        .env("HOME", &home)
        // Some tests read what Git says, so it must not speak the language of whoever runs them.
        .env("LC_ALL", "C")
        .env("XDG_CONFIG_HOME", &home)
        .env("GIT_CONFIG_GLOBAL", home.join("settings"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        // The tests run inside superedit's own repository, which must not be found.
        .env("GIT_CEILING_DIRECTORIES", env!("CARGO_TARGET_TMPDIR"))
        // Nothing may open a window either, on the screen of whoever runs the tests.
        .env_remove("SSH_ASKPASS")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .envs(environment.iter().copied())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && said.contains("1 passed"), "{said}\n{errors}");
}

fn forget_git_variables(command: &mut Command) {
    for (name, _) in env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("GIT_")) {
        command.env_remove(name);
    }
}

/// A repository, and shortcuts for what the tests do with it.
pub struct Sandbox {
    pub home: PathBuf,
    /// The top folder of the repository.
    pub root: PathBuf,
    /// The folder that the user opened, which can be another one.
    pub opened: PathBuf,
}

impl Sandbox {
    pub fn run(&self, request: GitRequest) -> Result<Response, Failure> {
        self.run_until(request, &AtomicBool::new(false), &|_| {})
    }

    /// The same, for a commit that can be stopped.
    pub fn run_until(&self, request: GitRequest, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<Response, Failure> {
        Repo::find(&self.opened)?.expect("a repository").run(request, stop, tell)
    }

    /// Runs Git with ordinary settings, to prepare something or to check a result. Returns what it printed.
    pub fn git(&self, arguments: &[&str]) -> Vec<u8> {
        self.git_with_input(arguments, b"")
    }

    pub fn git_with_input(&self, arguments: &[&str], input: &[u8]) -> Vec<u8> {
        let mut command = plain_git(&self.home, &self.root);
        let mut child = command.args(arguments).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        // Git may have nothing to ask and be gone already.
        let _ = child.stdin.take().unwrap().write_all(input);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "git {arguments:?} failed");
        output.stdout
    }

    /// The path of a file, as the interface sends it.
    pub fn path(&self, name: &str) -> String {
        self.root.join(name).components().collect::<PathBuf>().into_os_string().into_string().unwrap()
    }

    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// Writes a file and commits it.
    pub fn commit(&self, name: &str, content: impl AsRef<[u8]>) {
        self.write(name, content);
        self.git(&["--literal-pathspecs", "add", "--", name]);
        self.git(&["commit", "--quiet", "--allow-empty", "--message=before"]);
    }

    /// The content that is staged for a file.
    pub fn staged(&self, name: &str) -> Vec<u8> {
        self.git(&["cat-file", "blob", &format!(":{name}")])
    }

    fn whole_status(&self) -> (String, Vec<FileStatus>, Stamp) {
        match self.run(GitRequest::Status) {
            Ok(Response::Status { branch, files, stamp, .. }) => (branch, files, stamp),
            other => panic!("{other:?}"),
        }
    }

    pub fn status(&self) -> Vec<(String, Option<ChangeKind>, Option<ChangeKind>)> {
        self.whole_status().1.into_iter().map(|file| (file.path, file.staged, file.unstaged)).collect()
    }

    pub fn branch(&self) -> String {
        self.whole_status().0
    }

    /// What a commit would take now.
    pub fn stamp(&self) -> Stamp {
        self.whole_status().2
    }

    pub fn changed_lines(&self, name: &str) -> Vec<LineChange> {
        match self.run(GitRequest::ChangedLines { path: self.path(name) }) {
            Ok(Response::ChangedLines { stamp, changes }) => {
                let file = stamp.map(|_| Stamp::of(&fs::read(self.root.join(name)).unwrap()));
                assert_eq!(stamp, file);
                assert!(stamp.is_some() || changes.is_empty());
                changes
            }
            other => panic!("{other:?}"),
        }
    }

    pub fn diff(&self, name: &str, side: Side) -> (Stamp, Vec<Hunk>) {
        match self.run(GitRequest::Diff { path: self.path(name), side }) {
            Ok(Response::Diff { stamp, hunks }) => (stamp, hunks),
            other => panic!("{other:?}"),
        }
    }

    /// Moves some hunks of the diff as it is now to the other side.
    pub fn apply_hunks(&self, name: &str, side: Side, hunks: &[usize]) {
        let (_, shown) = self.diff(name, side);
        let changes: Vec<_> = hunks.iter().flat_map(|hunk| numbered(&shown[*hunk])).collect();
        self.apply_lines(name, side, &changes);
    }

    /// Moves some lines of the diff as it is now to the other side.
    pub fn apply_lines(&self, name: &str, side: Side, lines: &[(LineKind, u32)]) {
        assert_eq!(self.run(self.lines_request(name, side, lines)), Ok(Response::Done));
    }

    pub fn lines_request(&self, name: &str, side: Side, lines: &[(LineKind, u32)]) -> GitRequest {
        let (diff, _) = self.diff(name, side);
        let of = |wanted| lines.iter().filter(|(kind, _)| *kind == wanted).map(|(_, number)| *number).collect();
        let (old, new) = (of(LineKind::Removed), of(LineKind::Added));
        GitRequest::ApplyLines { path: self.path(name), side, diff, old, new }
    }

    pub fn apply_file(&self, name: &str, side: Side) {
        assert_eq!(self.apply_files(&[name], side), []);
    }

    /// Moves whole files. Returns the names of those that Git has left out, with the reasons.
    pub fn apply_files(&self, names: &[&str], side: Side) -> Vec<(String, String)> {
        let paths = names.iter().map(|name| self.path(name)).collect();
        match self.run(GitRequest::ApplyFiles { paths, side, solved: true }) {
            Ok(Response::LeftOut(left)) => {
                let name = |path: &String| names.iter().find(|name| self.path(name) == *path).unwrap().to_string();
                left.into_iter().map(|(path, reason)| (name(&path), reason)).collect()
            }
            other => panic!("{other:?}"),
        }
    }

    /// Runs a request that must fail, and returns the text for the user.
    pub fn failure(&self, request: GitRequest) -> String {
        match self.run(request) {
            Err(Failure::Failed(reason) | Failure::Unsupported(reason)) => reason,
            other => panic!("{other:?}"),
        }
    }

    /// Makes Git run a shell script at some point of a commit. Git brings its own shell on Windows.
    pub fn hook(&self, name: &str, script: &str) {
        self.script(&format!(".git/hooks/{name}"), script);
    }

    /// Writes a shell script that can be started.
    pub fn script(&self, name: &str, script: &str) {
        self.write(name, format!("#!/bin/sh\n{script}\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(self.root.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

/// The changed lines of a hunk from top to bottom, each with its number in the version that has it.
pub fn numbered(hunk: &Hunk) -> Vec<(LineKind, u32)> {
    let (mut old, mut new) = (hunk.old_start, hunk.new_start);
    let mut lines = Vec::new();
    for line in &hunk.lines {
        lines.push((line.kind, if line.kind == LineKind::Removed { old } else { new }));
        old += u32::from(line.kind != LineKind::Added);
        new += u32::from(line.kind != LineKind::Removed);
    }
    lines.retain(|(kind, _)| *kind != LineKind::Context);
    lines
}

fn plain_git(home: &Path, folder: &Path) -> Command {
    let mut command = Command::new("git");
    forget_git_variables(&mut command);
    command.current_dir(folder).env("GIT_CONFIG_GLOBAL", home.join("plain")).env("GIT_CONFIG_NOSYSTEM", "1");
    command
}
