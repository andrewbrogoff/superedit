//! Git for the editor: the branch, which files and lines changed, diffs, staging whole files or single lines, committing,
//! switching to another branch, and fetching, pulling and pushing.
//!
//! The backend calls [`Repo::find`] for the opened folder, then [`Repo::run`] for each request of the interface.
//! Both run the user's own `git` program and wait for it, so they belong on a worker thread.
//! Using the real program means that hooks, signing, filters and settings work as the user set them up.
//!
//! [`patch`] holds the one algorithm of our own: making a diff with only the chosen lines. `commit.rs` makes a commit or, with [`init`],
//! a repository. Both can be stopped. `branches.rs` lists the branches and switches to one. `undo.rs` finds what Git has of a file, for
//! taking its changes back. Only `remote.rs`, `push.rs` and `clone.rs` use the network.
//! [`Group`] holds a program together with all that it starts, so that all of it can be ended. The backend runs the user's tests in one too.
//! [`History`] keeps earlier versions of the files in a repository of our own.

mod branches;
mod clone;
mod commit;
mod group;
mod history;
pub mod patch;
mod push;
mod records;
mod remote;
mod undo;

pub use clone::{clone, progress};
pub use commit::{End, init, run};
pub use group::{Group, LAST_WORDS, LOOK_AGAIN, wait_until};
pub use history::History;
pub use remote::{ssh_that_never_asks, without_logins};
pub use undo::ToUndo;

use patch::{Patch, RawHunk, Span, select_lines, without_ending};
use protocol::{
    Apart, ChangeKind, Event, Failure, FileStatus, Followed, GitRequest, Hunk, HunkLine, LineChange, LineKind,
    MOST_SHOWN_LINES, RealPlace, Response, Side, Stamp,
};
use records::entries;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{ErrorKind, Write};
use std::path::{Display, MAIN_SEPARATOR, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::{fs, io, mem, thread};
use text::MAX_BYTES;

/// Settings that Git passes to programs it starts, such as an editor, and that would point us at another repository,
/// refuse literal path names, or overrule our `-U3`.
pub const INHERITED: [&str; 9] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_GLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
    "GIT_DIFF_OPTS",
];

/// File names are names, even with a `*` in them. Not for commits, because Git passes this on to the user's hooks.
const LITERAL: &str = "--literal-pathspecs";

/// Makes every diff look the same, whatever the user's settings say, so that it can be read here and applied by Git.
/// Without `autoRefreshIndex=false`, a diff would lock the repository, even with `GIT_OPTIONAL_LOCKS` below.
const DIFF: [&str; 16] = [
    LITERAL,
    "-c",
    "diff.suppressBlankEmpty=false",
    "-c",
    "diff.autoRefreshIndex=false",
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-renames",
    "--no-relative",
    "--submodule=short",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--inter-hunk-context=0",
    "-U3",
];

/// Shows what is staged of a repository inside this one, even if the settings say `ignore = all`. A commit takes it too.
const STAGED_REPOSITORIES: &str = "--ignore-submodules=dirty";

/// Why Git is not asked about a file.
const UNUSABLE: &str = "a name that may not be valid Unicode cannot be used";

/// A file that was not moved, and why.
type LeftOut = (String, String);

/// The full name of the branch, or `HEAD` if none is checked out, and the last commit.
type Head = (String, String);

/// One Git repository with its files.
#[derive(Debug)]
pub struct Repo {
    /// The top folder, spelled the way the user opened it.
    root: PathBuf,
}

impl Repo {
    /// Finds the repository that `folder` is in. Returns `None` if it is in none.
    pub fn find(folder: &Path) -> Result<Option<Self>, Failure> {
        let mut command = git(folder);
        // The answer is recognised by its English text.
        command.args(["rev-parse", "--show-toplevel"]).env("LC_ALL", "C");
        let top = match output(command, b"") {
            Err(Failure::Failed(reason)) if reason.contains("not a git repository (or any") => return Ok(None),
            answer => PathBuf::from(first_line(&answer?)?),
        };
        // Git resolves links in its answer, but the interface knows its files by the path the user opened. So look for
        // the same folder there. It is not there if the user opened a link that leads to somewhere inside the repository.
        let real_top = fs::canonicalize(&top).map_err(failed)?;
        let is_top = |folder: &&Path| fs::canonicalize(folder).is_ok_and(|real| real == real_top);
        let root = folder.ancestors().find(is_top).unwrap_or(&top).to_path_buf();
        Ok(Some(Self { root }))
    }

    /// The top folder, as in the paths that the interface knows.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder where Git keeps what belongs to this work tree, such as `HEAD` and `index`. For a submodule or a linked work tree
    /// that is somewhere else than its files.
    pub fn git_folder(&self) -> Result<PathBuf, Failure> {
        first_line(&self.git(&["rev-parse", "--absolute-git-dir"], b"")?).map(PathBuf::from)
    }

    /// Identifies the working copy for an agent. An ignored file gives no answer.
    pub fn source_copy(&self, path: &Path) -> Result<Option<[PathBuf; 2]>, Failure> {
        let relative = path.strip_prefix(&self.root).map_err(|_| Failure::Stale)?;
        let mut command = git(&self.root);
        // A name can begin like one of Git's patterns, with a colon.
        command.args(["check-ignore", "-q", "--"]).arg(Path::new(".").join(relative));
        match command.output().map_err(not_started)?.status.code() {
            Some(1) => Ok(Some([self.root.clone(), self.git_folder()?])),
            Some(0) => Ok(None),
            _ => Err(Failure::Failed("Cannot check Git's ignore rules. Check the working copy.".into())),
        }
    }

    /// Carries out one request and waits for it. A commit or a switch waits for the user's hooks, and a fetch or a push for the network, so
    /// it can take long. It also waits for programs that a hook leaves running, unless the hook sends their output elsewhere.
    /// Git and signing never ask on a terminal. A hook that opens the terminal itself still can, unless the caller's process has none.
    ///
    /// Setting `stop` ends any of these within a few seconds, or keeps it from starting. `tell` hears which process group does it.
    ///
    /// A diff without hunks means that the file has no changes, or that they can only be staged as a whole:
    /// a binary file, a changed file mode, a file that became a link, or a conflict.
    pub fn run(&self, request: GitRequest, stop: &AtomicBool, tell: &dyn Fn(Event)) -> Result<Response, Failure> {
        match request {
            GitRequest::Status => {
                // First, so that it is never newer than the list. If something is staged in between, the commit is refused.
                let stamp = self.stamp(&self.head()?)?;
                let (branch, files, follows) = self.status()?;
                Ok(Response::Status { branch, files, stamp, follows })
            }
            GitRequest::Diff { path, side } => {
                let diff = self.shown_diff(&path, side)?;
                let mut hunks = changes(&diff).hunks;
                // Nobody sees the lines of a larger diff, and with all of them the message could be too large to send.
                // Two of the lines can be Git's remark that a line ending is missing.
                let mut room = MOST_SHOWN_LINES + 3;
                for hunk in &mut hunks {
                    hunk.lines.truncate(room);
                    room -= hunk.lines.len();
                }
                Ok(Response::Diff {
                    stamp: Stamp::of(&diff),
                    hunks: hunks.iter().map(|hunk| shown(hunk, side)).collect(),
                })
            }
            GitRequest::ChangedLines { path } => self.changed_lines(&path),
            GitRequest::LastCommit { path } => self.last_commit(&path),
            GitRequest::ApplyLines { path, side, diff, old, new } => self.apply_lines(&path, side, diff, [&old, &new]),
            GitRequest::ApplyFile { path, side, diff } => {
                if Stamp::of(&self.shown_diff(&path, side)?) != diff {
                    return Err(Failure::Stale);
                }
                self.move_file(&path, side)
            }
            GitRequest::ApplyFiles { paths, side, solved } => {
                self.move_files(paths, side, solved).map(Response::LeftOut)
            }
            GitRequest::Commit { message, seen } => self.commit(&message, seen, stop, tell),
            GitRequest::Branches => self.branches(),
            GitRequest::Switch(to) => self.switch(&to, stop, tell),
            GitRequest::Fetch { branch } => self.fetch(branch.as_deref(), stop, tell),
            GitRequest::FastForward { branch } => self.fast_forward(&branch, stop, tell),
            GitRequest::Push { branch, agreed } => self.push(&branch, agreed.as_ref(), stop, tell),
        }
    }

    /// The stamp of all that a commit would depend on: the branch, its commit and what is staged. It does not look at the files in the
    /// folder, because filters of the user can make that slow, and an agent could stage something meanwhile.
    fn stamp(&self, (branch, commit): &Head) -> Result<Stamp, Failure> {
        let staged = self.staged(commit, &["--raw"])?;
        Ok(Stamp::of(&[branch.as_bytes(), commit.as_bytes(), &staged].join(&0)))
    }

    /// What a new commit would follow.
    fn head(&self) -> Result<Head, Failure> {
        let said = self.git(&["rev-parse", "--revs-only", "HEAD", "--symbolic-full-name", "HEAD"], b"")?;
        if let Some((commit, branch)) = String::from_utf8_lossy(&said).split_once('\n') {
            return Ok((branch.into(), commit.into()));
        }
        // Before the first commit everything is new, as if compared with an empty folder.
        // If the branch is damaged, this fails, and then there is nothing to compare with.
        let branch = self.git(&["symbolic-ref", "--quiet", "HEAD"], b"")?;
        Ok((String::from_utf8_lossy(&branch).into(), self.empty_folder()?))
    }

    /// Git's name for an empty folder. It stands for the last commit where there is none yet.
    fn empty_folder(&self) -> Result<String, Failure> {
        first_line(&self.git(&["hash-object", "-t", "tree", "--stdin"], b"")?)
    }

    /// What differs between a commit and what is staged, in one of Git's formats, each part with a zero byte at its end.
    fn staged(&self, commit: &str, format: &[&str]) -> Result<Vec<u8>, Failure> {
        // The monitor of the user says which files in the folder have changed. Nobody asks that here, and it can be slow or hang.
        let options = ["-c", "core.fsmonitor=false"];
        // A file that Git was only told to expect is not in a commit yet.
        let command = ["diff-index", "--cached", "-z", "--no-renames", "--ita-invisible-in-index", STAGED_REPOSITORIES];
        self.git(&[&options[..], &command, format, &[commit]].concat(), b"")
    }

    /// Asks for the branch, the files that changed and the branch that this one follows.
    fn status(&self) -> Result<(String, Vec<FileStatus>, Option<Followed>), Failure> {
        let options = ["--porcelain=v2", "--branch", "--ahead-behind", "-z", "--no-renames", "--untracked-files=all"];
        let listing = self.git(&[&["status"], &options[..]].concat(), b"")?;
        let (mut branch, mut files, mut follows) = (String::new(), Vec::new(), None);
        // The last field can have spaces in it: the name of the branch, or the path of a file.
        for entry in entries(&listing) {
            let field_count = match entry[0] {
                b'1' => 9, // `1 M. N... <mode in the commit> <staged> <in the folder> <hash in the commit> <staged> src/main.rs`
                b'u' => 11, // The same for a conflict, with one more mode and hash.
                b'#' => 3, // `# branch.head main`, `# branch.upstream origin/main`, and then `# branch.ab +2 -3` if Git has that branch
                _ => 2,    // `? new.rs`
            };
            let fields: Vec<_> = entry.splitn(field_count, |byte| *byte == b' ').collect();
            let last = fields[fields.len() - 1];
            let (staged, unstaged) = match (entry[0], fields[1]) {
                (b'#', name) => {
                    let value = String::from_utf8_lossy(last).into_owned();
                    match (name, &mut follows) {
                        (b"branch.head", _) => branch = value,
                        (b"branch.upstream", _) => follows = Some(Followed { name: value, apart: None }),
                        (b"branch.ab", Some(follows)) => follows.apart = apart(&value),
                        _ => {}
                    }
                    continue;
                }
                (b'1', state) => (change_kind(state[0]), change_kind(state[1])),
                (b'u', _) => (None, Some(ChangeKind::Conflicted)),
                _ => (None, Some(ChangeKind::Untracked)),
            };
            files.push(FileStatus { path: self.full_path(last), staged, unstaged });
        }
        if branch == "(detached)" {
            branch = first_line(&self.git(&["rev-parse", "--short", "HEAD"], b"")?)?;
        } else if follows.is_none() {
            follows = self.follows_unseen(&branch)?;
        }
        Ok((branch, files, follows))
    }

    /// The path of a file, as the interface knows it, from the one that Git prints.
    fn full_path(&self, printed: &[u8]) -> String {
        // Going through the components gives Windows its own separators; Git always prints `/`.
        let path = self.root.join(&*String::from_utf8_lossy(printed));
        path.components().collect::<PathBuf>().to_string_lossy().into_owned()
    }

    /// Returns the diff that, when applied to what is staged, moves the file's changes to the other side.
    ///
    /// For staged changes that is the diff that takes them back. Git makes it itself, because it can divide the changes
    /// into other hunks than the forward diff does.
    fn diff(&self, path: &str, side: Side) -> Result<Vec<u8>, Failure> {
        let direction: &[&str] = match side {
            Side::Unstaged => &[],
            Side::Staged => &["--cached", "-R", STAGED_REPOSITORIES],
        };
        self.compare(path, direction)
    }

    /// The same, for the user to look at. Git has no diff for a file that it does not follow yet, but the user wants to see that too.
    fn shown_diff(&self, path: &str, side: Side) -> Result<Vec<u8>, Failure> {
        if is_unusable(path) {
            return Err(Failure::Unsupported(format!("{path}: {UNUSABLE}")));
        }
        let diff = self.diff(path, side)?;
        let is_new = || self.git(&[LITERAL, "ls-files", "-z", "--", path], b"").map(|followed| followed.is_empty());
        if side == Side::Unstaged && diff.is_empty() && is_new()? { Ok(all_new(path)) } else { Ok(diff) }
    }

    fn changed_lines(&self, path: &str) -> Result<Response, Failure> {
        let nothing = Ok(Response::ChangedLines { stamp: None, changes: Vec::new() });
        if !is_small_file(path) {
            return nothing;
        }
        // For the editor, a carriage return alone ends a line too. For Git it does not, so its numbers would name other lines.
        let place = RealPlace::of(Path::new(path)).map_err(failed)?;
        let text = fs::read(&place.path).map_err(failed)?;
        if text.split(|byte| *byte == b'\r').skip(1).any(|rest| !rest.starts_with(b"\n")) {
            return nothing;
        }
        let (_, last_commit) = self.head()?;
        let diff = self.compare(path, &["-U0", &last_commit])?;
        let patch = Patch::parse(&diff).unwrap_or_default();
        // The user told Git to forget the file, or it has gone by now. In both cases there are no lines to mark.
        if patch.header.iter().any(|line| line.starts_with(b"deleted file mode ")) {
            return nothing;
        }
        let change = |hunk: &RawHunk<'_>| {
            let (added, removed) = (hunk.new.count, hunk.old.count);
            // Git counts from 1. Where lines are only removed, it names the line above.
            LineChange { start: hunk.new.start.saturating_sub(u32::from(added > 0)), added, removed }
        };
        // An agent may have written the file or turned a link on the way to it while Git read it.
        let current = RealPlace::of(Path::new(path)).map_err(failed)?;
        if current != place || fs::read(&current.path).map_err(failed)? != text {
            return Err(Failure::Stale);
        }
        Ok(Response::ChangedLines {
            stamp: Some(Stamp::of_file(&place, &text)),
            changes: patch.hunks.iter().map(change).collect(),
        })
    }

    /// Runs `git diff` for one file.
    fn compare(&self, path: &str, options: &[&str]) -> Result<Vec<u8>, Failure> {
        let diff = self.git(&[&DIFF, options, &["--", path]].concat(), b"")?;
        // Git knows the link and not the files behind it. For those it prints nothing, as if they had no changes.
        // If it does print something, a folder of the repository became a link, and this is one of its deleted files.
        match self.link_above(Path::new(path)) {
            Some(link) if diff.is_empty() => Err(Failure::Unsupported(format!(
                "{path} is behind the link {}. Open it in its real folder to see its changes.",
                link.display()
            ))),
            _ => Ok(diff),
        }
    }

    fn apply_lines(
        &self,
        path: &str,
        side: Side,
        seen: Stamp,
        [old, new]: [&BTreeSet<u32>; 2],
    ) -> Result<Response, Failure> {
        let diff = self.shown_diff(path, side)?;
        if Stamp::of(&diff) != seen {
            return Err(Failure::Stale);
        }
        let mut patch = Patch::parse(&diff).unwrap_or_default();
        let is_all = |lines: u32, chosen: &BTreeSet<u32>| (0..lines).all(|line| chosen.contains(&line));
        let diff_of_new;
        // Git did not make this diff. It has one hunk with the whole file.
        if let (true, [hunk]) = (patch.header.is_empty(), &patch.hunks[..]) {
            if is_all(hunk.new.count, new) {
                return self.move_file(path, side);
            }
            diff_of_new = self.diff_of_new(path, hunk)?;
            patch = Patch::parse(&diff_of_new).unwrap_or_default();
            // On some disks every file seems to be a program. Then the user's settings tell Git not to believe it.
            if self.git(&["config", "--type=bool", "--default=true", "core.fileMode"], b"")? == b"false\n" {
                let programs = patch.header.iter_mut().filter(|line| **line == b"new file mode 100755\n");
                programs.for_each(|line| *line = b"new file mode 100644\n");
            }
        }
        // To unstage, the diff leads back, and the user sees it turned around.
        let (removed, added) = if side == Side::Staged { (new, old) } else { (old, new) };
        let lines = select_lines(&patch.hunks, removed, added, side == Side::Staged);
        // Without hunks, Git would still act on the header, and stage a new file as an empty one.
        if lines.is_empty() {
            return Ok(Response::Done);
        }
        // The user chose lines. A changed file mode was not on the screen.
        patch.header.retain(|line| !line.starts_with(b"old mode ") && !line.starts_with(b"new mode "));
        // A file that keeps some of its lines is not deleted. Its name is in the first line of the header too.
        let is_deleted = patch.header.iter().any(|line| line.starts_with(b"deleted file mode "));
        if is_deleted && !is_all(patch.hunks[0].old.count, removed) {
            patch.header.retain(|line| [&b"diff "[..], b"index "].iter().any(|start| line.starts_with(start)));
        }
        self.git(&["apply", "--cached", "--whitespace=nowarn"], &[patch.header.concat(), lines].concat())?;
        Ok(Response::Done)
    }

    /// Git's own diff for a file that it does not follow yet, with the name, the rights and the lines as Git would keep them. `seen`
    /// is what the user chose from.
    fn diff_of_new(&self, path: &str, seen: &RawHunk<'_>) -> Result<Vec<u8>, Failure> {
        if self.source_copy(Path::new(path))?.is_none() {
            return Err(failed("Git ignores it"));
        }
        let inside = self.inside(path).to_string().replace(MAIN_SEPARATOR, "/");
        // `apply` takes the first folder off each name. A file with the name `-` would be the standard input, so that one gets a dot
        // itself. The others do not, because the user's filters get the name too.
        let (prefixes, inside) = match &*inside {
            "-" => (["--src-prefix=", "--dst-prefix="], "./-"),
            inside => (["--src-prefix=a/", "--dst-prefix=b/"], inside),
        };
        let mut command = git(&self.root);
        command.args(DIFF).args(prefixes).args(["--no-index", "--", "/dev/null", inside]);
        let said = command.output().map_err(not_started)?;
        // Here 1 means that there are differences.
        if said.status.code() != Some(1) {
            return Err(failed(String::from_utf8_lossy(&said.stderr).trim()));
        }
        let patch = Patch::parse(&said.stdout).unwrap_or_default();
        // A filter can change them, and a setting can hide them.
        let lines = patch.hunks.iter().flat_map(|hunk| &hunk.lines);
        if !lines.map(|line| without_ending(line)).eq(seen.lines.iter().map(|line| without_ending(line))) {
            return Err(failed(
                "Git does not show its lines as they are here, so they cannot be staged one by one. Stage the whole file",
            ));
        }
        Ok(said.stdout)
    }

    /// Moves whole files to the other side. Returns those that are still where they were, each with the reason. Agents write meanwhile,
    /// so a file can be gone, ignored or in conflict since the interface has listed it.
    fn move_files(&self, mut paths: Vec<String>, side: Side, solved: bool) -> Result<Vec<LeftOut>, Failure> {
        let unusual = self.unusual()?;
        // Staging one tells Git that its conflict is solved, and unstaging it would lose the other version.
        if !solved && let Some(path) = paths.iter().find(|path| unusual.get(*path) == Some(&b'M')) {
            return Err(failed(format!("{} is in conflict by now", self.inside(path))));
        }
        let mut left = take_out(&mut paths, |path| match unusual.get(path) {
            _ if is_unusable(path) => Some(UNUSABLE.into()),
            _ if side == Side::Staged => None,
            Some(b'S' | b'a'..=b'z') => Some("Git was told to leave it alone".into()),
            _ => self.is_there(Path::new(path)).err().map(|error| error.to_string()),
        });
        left.extend(self.sort_out_losses(&mut paths, side)?);
        // Each time, an agent can have deleted another file. Then Git refuses, and it takes one more look at what is there.
        const TRIES: usize = 3;
        let mut reason = String::new();
        for _ in 0..TRIES {
            let Err(Failure::Failed(said) | Failure::Unsupported(said)) = self.move_once(&paths, side) else {
                return Ok(left);
            };
            reason = said;
            // Git may have moved some of them all the same. If it does not even answer this, nobody knows, and all are named.
            let Ok(others) = self.sort_out_moved(&mut paths, side, solved) else { break };
            left.extend(others);
            let Ok(others) = self.sort_out_losses(&mut paths, side) else { break };
            left.extend(others);
            if reason.contains("index.lock") {
                break; // Another Git is at work, and that can take long.
            }
        }
        // Without its advice for the terminal. It can say two lines about each of thousands of files, and one reason is enough.
        let is_worth_it = |line: &&str| !["hint:", "warning:"].iter().any(|start| line.starts_with(start));
        let reason: Vec<_> = reason.lines().filter(is_worth_it).take(3).collect();
        left.extend(paths.into_iter().map(|path| (path, reason.join("\n"))));
        Ok(left)
    }

    fn move_file(&self, path: &str, side: Side) -> Result<Response, Failure> {
        let mut left = self.move_files(vec![path.into()], side, false)?;
        left.pop().map_or(Ok(Response::Done), |(_, reason)| Err(failed(reason)))
    }

    /// Calls Git once for each kind of file. Returns the first failure, but Git may have moved other files all the same.
    fn move_once(&self, paths: &[String], side: Side) -> Result<(), Failure> {
        let run = |action: &[&str], paths: Vec<&str>| {
            let input = paths.join("\0");
            if paths.is_empty() { Ok(()) } else { self.git(action, input.as_bytes()).map(drop) }
        };
        let paths: Vec<_> = paths.iter().map(String::as_str).collect();
        const NAMES: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];
        if side == Side::Staged {
            return run(&[&[LITERAL, "reset"], &NAMES[..]].concat(), paths);
        }
        // `add` refuses all files if one is gone.
        let (gone, there): (Vec<_>, Vec<_>) =
            paths.into_iter().partition(|path| matches!(self.is_there(Path::new(path)), Ok(false)));
        // A folder that took the place of a deleted file. `add` would also stage what is in the folder, and `--force-remove` would drop a
        // repository that was emptied meanwhile.
        let (folders, files) = there.into_iter().partition(|path| self.is_plain_folder(Path::new(path)));
        let gone = run(&["update-index", "--force-remove", "-z", "--stdin"], gone);
        let folders = run(&["update-index", "--remove", "-z", "--stdin"], folders);
        let files = run(&[&[LITERAL, "add", "--ignore-errors"], &NAMES[..]].concat(), files);
        gone.and(folders).and(files)
    }

    /// Keeps only the files that a call of Git has left on their side, and returns those that must stay there.
    fn sort_out_moved(&self, paths: &mut Vec<String>, side: Side, solved: bool) -> Result<Vec<LeftOut>, Failure> {
        let (_, files, _) = self.status()?;
        let all = |is_meant: &dyn Fn(&FileStatus) -> bool| -> HashSet<_> {
            files.iter().filter(|file| is_meant(file)).map(|file| file.path.as_str()).collect()
        };
        if side == Side::Staged {
            let staged = all(&|file| file.staged.is_some());
            paths.retain(|path| staged.contains(&**path));
            return Ok(Vec::new());
        }
        let unstaged = all(&|file| file.unstaged.is_some());
        let conflicts = all(&|file| !solved && file.unstaged == Some(ChangeKind::Conflicted));
        // Git does not list what it ignores, or only that the file is staged as deleted.
        let moved = all(&|file| file.staged.is_some_and(|kind| kind != ChangeKind::Deleted));
        let is_hidden = |path: &&str| {
            let is_there = |path| self.is_there(path).unwrap_or(true) && !self.is_plain_folder(path);
            !unstaged.contains(path) && !moved.contains(path) && is_there(Path::new(path))
        };
        let hidden: Vec<_> = paths.iter().map(String::as_str).filter(is_hidden).collect();
        let ignored = match self.git(&["check-ignore", "-z", "--stdin"], hidden.join("\0").as_bytes()) {
            Err(Failure::Failed(said)) if said.is_empty() => Vec::new(), // It ignores none.
            answer => answer?,
        };
        let ignored: HashSet<_> = entries(&ignored).collect();
        let left = take_out(paths, |path| {
            let is_ignored = ignored.contains(path.as_bytes()).then_some("Git ignores it");
            is_ignored.or(conflicts.contains(path).then_some("it is in conflict by now")).map(String::from)
        });
        paths.retain(|path| unstaged.contains(&**path));
        Ok(left)
    }

    /// Git cannot keep a file and a folder of the same name. So with one of them, it would drop what is staged of the other. The user
    /// may not know that, and it can be the only copy.
    fn sort_out_losses(&self, paths: &mut Vec<String>, side: Side) -> Result<Vec<LeftOut>, Failure> {
        let (_, commit) = self.head()?;
        let staged = self.staged(&commit, &["--name-only", "--diff-filter=d"])?;
        let staged: BTreeSet<_> = entries(&staged).map(|path| self.full_path(path)).collect();
        let chosen: HashSet<_> = paths.iter().cloned().collect();
        let advice = match side {
            Side::Staged => "Unstage that first",
            Side::Unstaged => "That file is gone, so commit it first, or stage that it is gone",
        };
        Ok(take_out(paths, |path| {
            let folder = format!("{path}{MAIN_SEPARATOR}");
            let inside = staged.range(folder.clone()..).take_while(|other| other.starts_with(&folder));
            let above = Path::new(path).ancestors().skip(1).filter_map(|folder| staged.get(folder.to_str()?));
            let other = inside.chain(above).find(|other| !chosen.contains(*other))?;
            Some(format!("what is staged of {} would be lost. {advice}", self.inside(other)))
        }))
    }

    /// The files that Git does not treat like the others, each with its letter: `M` if it is in conflict, and `S` or a small letter if
    /// the user told Git to leave it alone, as in a sparse checkout.
    fn unusual(&self) -> Result<HashMap<String, u8>, Failure> {
        let listing = self.git(&["ls-files", "-v", "-z"], b"")?;
        // `H src/main.rs`
        let unusual = entries(&listing).filter(|entry| entry[0] != b'H');
        Ok(unusual.map(|entry| (self.full_path(&entry[2..]), entry[0])).collect())
    }

    /// A path for the user to read.
    fn inside<'path>(&self, path: &'path str) -> Display<'path> {
        Path::new(path).strip_prefix(&self.root).unwrap_or(Path::new(path)).display()
    }

    /// Whether Git finds something at this path. It does not follow links to a folder. If nobody may look there, that is no answer.
    fn is_there(&self, path: &Path) -> io::Result<bool> {
        // First, because behind a link that leads to itself, the system finds neither a file nor that there is none.
        if self.link_above(path).is_some() {
            return Ok(false);
        }
        match fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            Err(error) if is_gone(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// A folder on the way to this path that is a link. Git knows the link and not what is behind it.
    fn link_above<'path>(&self, path: &'path Path) -> Option<&'path Path> {
        path.ancestors().skip(1).take_while(|folder| *folder != self.root).find(|folder| folder.is_symlink())
    }

    /// Whether this is a folder that Git sees as one, and not as a link or as a repository of its own.
    fn is_plain_folder(&self, path: &Path) -> bool {
        let own = path.join(".git");
        path.is_dir()
            && !path.is_symlink()
            && self.git(&["rev-parse", "--resolve-git-dir", &own.to_string_lossy()], b"").is_err()
    }

    fn git(&self, arguments: &[&str], input: &[u8]) -> Result<Vec<u8>, Failure> {
        let mut command = git(&self.root);
        command.args(arguments);
        output(command, input)
    }
}

/// Prepares Git to run in `folder`, whatever program started us and without ever asking something on a terminal.
fn git(folder: &Path) -> Command {
    let mut command = Command::new("git");
    for name in INHERITED {
        command.env_remove(name);
    }
    command
        .arg("-C")
        .arg(folder)
        // Looking at changes must not lock the repository while the user runs Git elsewhere.
        .env("GIT_OPTIONAL_LOCKS", "0")
        // Git, SSH keys and GPG keys can each ask for a password. A window may ask; a terminal nobody looks at may not.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env_remove("GPG_TTY");
    command
}

/// Runs a command to its end. Returns what it printed, or everything it said if it failed.
fn output(command: Command, input: &[u8]) -> Result<Vec<u8>, Failure> {
    output_and_warnings(command, input).map(|(printed, _)| printed)
}

/// The same, with what Git has warned about although it went on.
fn output_and_warnings(mut command: Command, input: &[u8]) -> Result<(Vec<u8>, Vec<u8>), Failure> {
    let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = child.map_err(not_started)?;
    let stdin = child.stdin.take();
    let output = thread::scope(|scope| {
        // On its own thread, because Git may print so much that it waits for us to read before it reads this.
        // A failed write means that Git ended early, and its exit code says why.
        scope.spawn(move || stdin.map(|mut stdin| stdin.write_all(input)));
        child.wait_with_output()
    });
    let output = output.map_err(failed)?;
    if output.status.success() {
        return Ok((output.stdout, output.stderr));
    }
    let said = [output.stdout, output.stderr].concat();
    Err(failed(String::from_utf8_lossy(&said).trim()))
}

/// Whether a file could not be opened because it is not there.
fn is_gone(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// Why Git does not run.
fn not_started(error: io::Error) -> Failure {
    match error.kind() {
        ErrorKind::NotFound => Failure::Unsupported(
            "Git is not installed, or not on the PATH. Get it from https://git-scm.com/downloads".into(),
        ),
        _ => failed(error),
    }
}

fn failed(reason: impl ToString) -> Failure {
    Failure::Failed(reason.to_string())
}

/// The answer of a Git command that prints one line.
fn first_line(printed: &[u8]) -> Result<String, Failure> {
    // Only the last line end is Git's. A folder's name can end in one too.
    let line = printed.strip_suffix(b"\n").unwrap_or(printed);
    let refused = |_| Failure::Unsupported("a folder whose name is not valid Unicode cannot be used".into());
    str::from_utf8(line).map(String::from).map_err(refused)
}

/// Reads how many commits two branches are apart: `+2 -3`, or `2` and `3` with a tab between them.
fn apart(counts: &str) -> Option<Apart> {
    let (ahead, behind) = counts.split_once([' ', '\t'])?;
    Some(Apart { ahead: ahead.parse().ok()?, behind: behind.trim_start_matches('-').parse().ok()? })
}

fn change_kind(letter: u8) -> Option<ChangeKind> {
    match letter {
        b'.' => None,
        b'A' => Some(ChangeKind::Added),
        b'D' => Some(ChangeKind::Deleted),
        // The others are `M`, and `T` for a file that became a link or the reverse.
        _ => Some(ChangeKind::Modified),
    }
}

/// The status shows a name that is not Unicode with a mark in it, and another file may really be called that.
fn is_unusable(path: &str) -> bool {
    path.contains(char::REPLACEMENT_CHARACTER)
}

/// Takes out the files that have a reason to stay where they are.
fn take_out(paths: &mut Vec<String>, reason: impl Fn(&str) -> Option<String>) -> Vec<LeftOut> {
    let mut left = Vec::new();
    paths.retain(|path| {
        let reason = reason(path);
        left.extend(reason.clone().map(|reason| (path.clone(), reason)));
        reason.is_none()
    });
    left
}

/// Whether the text of a file can be compared. With a link, the user sees the text of the file that it leads to, but Git compares where
/// it leads. And reading a pipe could wait for ever. A file that has grown too large for the editor, such as a log, could take all memory.
fn is_small_file(path: &str) -> bool {
    fs::symlink_metadata(path).is_ok_and(|file| file.is_file() && file.len() <= MAX_BYTES as u64)
}

/// The diff of a file that Git does not follow yet: all lines are new. Not a diff if there is nothing to read in it. Of a link, Git
/// keeps where it leads.
fn all_new(path: &str) -> Vec<u8> {
    let file = fs::symlink_metadata(path);
    let content = match &file {
        Ok(file) if file.is_symlink() => fs::read_link(path).map(|target| target.into_os_string().into_encoded_bytes()),
        Ok(file) if file.is_file() && file.len() <= MAX_BYTES as u64 => fs::read(path),
        _ => Ok(Vec::new()), // It is a repository of its own, a very large file, or gone by now.
    };
    let content = content.unwrap_or_default();
    // It is for the stamp. A link to `a` is something else than a file with an `a` in it, and a program than a text.
    let kind = file.map(|file| format!("{:?} {:?}", file.file_type(), file.permissions())).unwrap_or_default();
    // There are no lines to show, but another picture must not look the same to a stamp.
    if content.is_empty() || content.contains(&0) {
        return format!("{:?} {kind}", Stamp::of(&content)).into_bytes();
    }
    let lines = content.split_inclusive(|byte| *byte == b'\n');
    let mut diff =
        format!("@@ -0,0 +{} @@ {kind}\n", Span { start: 1, count: lines.clone().count() as u32 }).into_bytes();
    lines.for_each(|line| diff.extend([b"+", line].concat()));
    if !content.ends_with(b"\n") {
        diff.extend(b"\n\\ No newline at end of file\n");
    }
    diff
}

/// Takes a diff apart into the changes that the user can stage, each a hunk of its own.
fn changes(diff: &[u8]) -> Patch<'_> {
    let mut patch = Patch::parse(diff).unwrap_or_default();
    // Git's remark that a line ending is missing is no line.
    let lines = patch.hunks.iter().flat_map(|hunk| &hunk.lines).filter(|line| line[0] != b'\\').count();
    // Nobody sees the changes of a larger diff, and more hunks could make the message with them too large to send.
    if lines <= MOST_SHOWN_LINES {
        patch.hunks = patch.hunks.iter().flat_map(RawHunk::cut).collect();
    }
    patch
}

/// Turns a hunk into what the interface shows.
fn shown(hunk: &RawHunk<'_>, side: Side) -> Hunk {
    let mut lines: Vec<HunkLine> = Vec::new();
    for line in &hunk.lines {
        let kind = match (line[0], lines.last_mut()) {
            // "\ No newline at end of file" is about the line above it.
            (b'\\', Some(last)) => {
                last.ends = false;
                continue;
            }
            (b'+', _) => LineKind::Added,
            (b'-', _) => LineKind::Removed,
            _ => LineKind::Context,
        };
        let text = line[1..].strip_suffix(b"\n").unwrap_or(&line[1..]);
        lines.push(HunkLine { kind, text: String::from_utf8_lossy(text).into_owned(), ends: true });
    }
    let mut shown = Hunk { old_start: hunk.old.lines_above(), new_start: hunk.new.lines_above(), lines };
    if side == Side::Staged {
        turn_around(&mut shown);
    }
    shown
}

/// Turns the diff that would take a change back into the diff of the change itself.
fn turn_around(hunk: &mut Hunk) {
    mem::swap(&mut hunk.old_start, &mut hunk.new_start);
    for line in &mut hunk.lines {
        line.kind = match line.kind {
            LineKind::Context => LineKind::Context,
            LineKind::Added => LineKind::Removed,
            LineKind::Removed => LineKind::Added,
        };
    }
    // Now each change lists its added lines first. People expect the removed ones there.
    for change in hunk.lines.chunk_by_mut(|a, b| a.kind != LineKind::Context && b.kind != LineKind::Context) {
        change.sort_by_key(|line| line.kind == LineKind::Added);
    }
}
