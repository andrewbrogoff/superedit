//! Git for the editor: the branch, which files and lines changed, diffs, staging whole files or single hunks, and committing.
//!
//! The backend calls [`Repo::find`] for the opened folder, then [`Repo::run`] for each request of the interface.
//! Both run the user's own `git` program and wait for it, so they belong on a worker thread.
//! Using the real program means that hooks, signing, filters and settings work as the user set them up.
//!
//! [`patch`] holds the one algorithm of our own: making a diff with only the chosen hunks.

pub mod patch;

use patch::{Patch, RawHunk, Span, select_hunks};
use protocol::{
    ChangeKind, Failure, FileStatus, GitRequest, Hunk, HunkLine, LineChange, LineKind, MOST_SHOWN_LINES, Response,
    Side, Stamp,
};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{fs, mem, thread};
use text::MAX_BYTES;

/// Settings that Git passes to programs it starts, such as an editor, and that would point us at another repository,
/// refuse our [`LITERAL`], or overrule our `-U3`.
const INHERITED: [&str; 9] = [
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

    /// The folder where Git keeps what belongs to this work tree, such as `HEAD` and `index`. For a submodule or a linked work tree
    /// that is somewhere else than its files.
    pub fn git_folder(&self) -> Result<PathBuf, Failure> {
        first_line(&self.git(&["rev-parse", "--absolute-git-dir"], b"")?).map(PathBuf::from)
    }

    /// Carries out one request and waits for it. A commit waits for the user's hooks, so it can take long. It also waits for
    /// programs that a hook leaves running, unless the hook sends their output elsewhere.
    /// Git and signing never ask on a terminal. A hook that opens the terminal itself still can, unless the caller's process has none.
    ///
    /// A diff without hunks means that the file has no changes, or that they can only be staged as a whole:
    /// a binary file, a changed file mode, a file that became a link, or a conflict.
    pub fn run(&self, request: GitRequest) -> Result<Response, Failure> {
        match request {
            GitRequest::Status => {
                let (branch, files, stamp) = self.status("--untracked-files=all")?;
                Ok(Response::Status { branch, files, stamp })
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
            GitRequest::ApplyHunks { path, side, diff, hunks } => self.apply_hunks(&path, side, diff, &hunks),
            GitRequest::ApplyFile { path, side, diff } => {
                if Stamp::of(&self.shown_diff(&path, side)?) != diff {
                    return Err(Failure::Stale);
                }
                self.move_file(&path, side)
            }
            GitRequest::ApplyFiles { paths, side } => {
                let paths: Vec<_> = paths.iter().map(String::as_str).collect();
                Ok(Response::LeftOut(self.move_files(&paths, side)))
            }
            GitRequest::Commit { message, seen } => {
                let (.., now) = self.status("--untracked-files=no")?;
                if now != seen {
                    return Err(Failure::Stale);
                }
                // Without `--cleanup`, a user setting could remove lines that start with `#`.
                let commit = ["-c", "i18n.commitEncoding=UTF-8", "commit", "--cleanup=whitespace", "--file=-"];
                self.git(&commit, message.as_bytes())?;
                let id = self.git(&["rev-parse", "HEAD"], b"")?;
                Ok(Response::Committed { id: first_line(&id)? })
            }
        }
    }

    /// Asks for the branch, the files that changed, and the stamp of what a commit would depend on. One call of Git answers all of it,
    /// so the parts fit together.
    fn status(&self, untracked: &str) -> Result<(String, Vec<FileStatus>, Stamp), Failure> {
        let options = ["status", "--porcelain=v2", "--branch", "--no-ahead-behind", "-z", "--no-renames", untracked];
        let listing = self.git(&options, b"")?;
        let (mut branch, mut files, mut seen) = (String::new(), Vec::new(), Vec::new());
        // Each entry ends with a zero byte. The last field can have spaces in it: the name of the branch, or the path of a file.
        for entry in listing.split(|byte| *byte == 0).filter(|entry| !entry.is_empty()) {
            let field_count = match entry[0] {
                b'1' => 9, // `1 M. N... <mode in the commit> <staged> <in the folder> <hash in the commit> <staged> src/main.rs`
                b'u' => 11, // The same for a conflict, with one more mode and hash.
                b'#' => 3, // `# branch.head main`
                _ => 2,    // `? new.rs`
            };
            let fields: Vec<_> = entry.splitn(field_count, |byte| *byte == b' ').collect();
            let last = String::from_utf8_lossy(fields[fields.len() - 1]);
            let (staged, unstaged) = match (entry[0], fields[1]) {
                (b'#', name) => {
                    if [&b"branch.oid"[..], b"branch.head"].contains(&name) {
                        seen.extend([entry, b"\0"].concat());
                    }
                    if name == b"branch.head" {
                        branch = last.into_owned();
                    }
                    continue;
                }
                (b'1', state) => (change_kind(state[0]), change_kind(state[1])),
                (b'u', _) => (None, Some(ChangeKind::Conflicted)),
                _ => (None, Some(ChangeKind::Untracked)),
            };
            if staged.is_some() {
                seen.extend([&fields[1][..1], fields[4], fields[7], fields[8], b"\0"].join(&b' '));
            }
            // Going through the components gives Windows its own separators; Git always prints `/`.
            let path = self.root.join(&*last).components().collect::<PathBuf>().to_string_lossy().into_owned();
            files.push(FileStatus { path, staged, unstaged });
        }
        if branch == "(detached)" {
            branch = first_line(&self.git(&["rev-parse", "--short", "HEAD"], b"")?)?;
        }
        Ok((branch, files, Stamp::of(&seen)))
    }

    /// Returns the diff that, when applied to what is staged, moves the file's changes to the other side.
    ///
    /// For staged changes that is the diff that takes them back. Git makes it itself, because it can divide the changes
    /// into other hunks than the forward diff does.
    fn diff(&self, path: &str, side: Side) -> Result<Vec<u8>, Failure> {
        let direction: &[&str] = match side {
            Side::Unstaged => &[],
            Side::Staged => &["--cached", "-R"],
        };
        self.compare(path, direction)
    }

    /// The same, for the user to look at. Git has no diff for a file that it does not follow yet, but the user wants to see that too.
    fn shown_diff(&self, path: &str, side: Side) -> Result<Vec<u8>, Failure> {
        // The status shows a name that is not Unicode with a mark in it, and another file may really be called that.
        if let Some(reason) = unusable(path) {
            return Err(Failure::Unsupported(format!("{path}: {reason}")));
        }
        let diff = self.diff(path, side)?;
        let is_new = || self.git(&[LITERAL, "ls-files", "-z", "--", path], b"").map(|followed| followed.is_empty());
        if side == Side::Unstaged && diff.is_empty() && is_new()? { Ok(all_new(path)) } else { Ok(diff) }
    }

    fn changed_lines(&self, path: &str) -> Result<Response, Failure> {
        let nothing = Ok(Response::ChangedLines { stamp: None, changes: Vec::new() });
        // With a link, the user sees the text of the file that it leads to, but Git compares where it leads. And reading a pipe
        // could wait for ever. A file that has grown too large for the editor, such as a log, could take all memory.
        if !fs::symlink_metadata(path).is_ok_and(|file| file.is_file() && file.len() <= MAX_BYTES as u64) {
            return nothing;
        }
        // For the editor, a carriage return alone ends a line too. For Git it does not, so its numbers would name other lines.
        let text = fs::read(path).map_err(failed)?;
        if text.split(|byte| *byte == b'\r').skip(1).any(|rest| !rest.starts_with(b"\n")) {
            return nothing;
        }
        let last_commit = match self.git(&["rev-parse", "--verify", "--quiet", "HEAD"], b"") {
            Ok(_) => "HEAD".into(),
            // Before the first commit everything is new, as if compared with an empty folder. This is Git's name for one.
            Err(_) => {
                // If the branch is damaged, this fails too, and then there is nothing to compare with.
                self.git(&["symbolic-ref", "--quiet", "HEAD"], b"")?;
                first_line(&self.git(&["hash-object", "-t", "tree", "--stdin"], b"")?)?
            }
        };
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
        // An agent may have written the file while Git read it. Then nobody knows which text the lines belong to.
        if fs::read(path).map_err(failed)? != text {
            return Err(Failure::Stale);
        }
        Ok(Response::ChangedLines { stamp: Some(Stamp::of(&text)), changes: patch.hunks.iter().map(change).collect() })
    }

    /// Runs `git diff` for one file.
    fn compare(&self, path: &str, options: &[&str]) -> Result<Vec<u8>, Failure> {
        let diff = self.git(&[&DIFF, options, &["--", path]].concat(), b"")?;
        // Git knows the link and not the files behind it. For those it prints nothing, as if they had no changes.
        // If it does print something, a folder of the repository became a link, and this is one of its deleted files.
        let mut folders = Path::new(path).ancestors().skip(1).take_while(|folder| *folder != self.root);
        match folders.find(|folder| folder.is_symlink()) {
            Some(link) if diff.is_empty() => Err(Failure::Unsupported(format!(
                "{path} is behind the link {}. Open it in its real folder to see its changes.",
                link.display()
            ))),
            _ => Ok(diff),
        }
    }

    fn apply_hunks(&self, path: &str, side: Side, seen: Stamp, chosen: &[usize]) -> Result<Response, Failure> {
        let diff = self.shown_diff(path, side)?;
        if Stamp::of(&diff) != seen {
            return Err(Failure::Stale);
        }
        let mut patch = changes(&diff);
        patch.hunks = select_hunks(&patch.hunks, chosen);
        // Without hunks, Git would still act on the header, and stage a new file as an empty one.
        if patch.hunks.is_empty() {
            return Ok(Response::Done);
        }
        // Git did not make this diff. Its only change is the whole file.
        if patch.header.is_empty() {
            return self.move_file(path, side);
        }
        // The user chose lines. A changed file mode was not on the screen.
        patch.header.retain(|line| !line.starts_with(b"old mode ") && !line.starts_with(b"new mode "));
        // `-1,0` means below line 1, but Git takes any hunk with a 1 there for the top of the file, and refuses it. It uses this number
        // for nothing else: the new start says where the lines go.
        for hunk in patch.hunks.iter_mut().filter(|hunk| hunk.old == Span { start: 1, count: 0 }) {
            hunk.old.start = 2;
        }
        self.git(&["apply", "--cached", "--whitespace=nowarn"], &patch.to_bytes())?;
        Ok(Response::Done)
    }

    /// Moves whole files to the other side. Returns those that could not be moved, each with the reason.
    fn move_files(&self, paths: &[&str], side: Side) -> Vec<(String, String)> {
        // A folder that took the place of a deleted file. Without `-u`, Git would also stage what is in the folder.
        let is_folder = |path: &str| side == Side::Unstaged && self.is_plain_folder(Path::new(path));
        let (folders, files): (Vec<&str>, Vec<&str>) = paths.iter().partition(|path| is_folder(path));
        let mut left = Vec::new();
        self.move_each(&folders, &["add", "-u"], &mut left);
        self.move_each(&files, if side == Side::Staged { &["reset"] } else { &["add"] }, &mut left);
        left
    }

    fn move_file(&self, path: &str, side: Side) -> Result<Response, Failure> {
        self.move_files(&[path], side).pop().map_or(Ok(Response::Done), |(_, reason)| Err(Failure::Failed(reason)))
    }

    /// Calls Git once for all files, which takes all of them or none. An agent can delete a new file at any moment, and then Git refuses.
    /// So both halves are tried again.
    fn move_each(&self, paths: &[&str], action: &[&str], left: &mut Vec<(String, String)>) {
        // After more than so many, it is not about the files. Such as when another Git holds the lock.
        const MOST_FAILURES: usize = 10;
        if paths.is_empty() {
            return;
        }
        let is_there = |path: &str| fs::symlink_metadata(path).is_ok();
        if let Some((_, reason)) = left.iter().filter(|(path, _)| is_there(path)).nth(MOST_FAILURES) {
            let reason = reason.clone();
            return left.extend(paths.iter().map(|path| (path.to_string(), reason.clone())));
        }
        let options = ["--pathspec-from-file=-", "--pathspec-file-nul"];
        let result = match paths.iter().find_map(|path| unusable(path)) {
            Some(reason) => Err(failed(reason)),
            None => self.git(&[&[LITERAL], action, &options].concat(), paths.join("\0").as_bytes()),
        };
        let Err(Failure::Failed(failure)) = result else { return };
        match paths {
            [path] if !is_there(path) && failure.contains("did not match any file") => {
                left.push((path.to_string(), "it is gone".into()));
            }
            [path] => left.push((path.to_string(), failure)),
            _ => paths.chunks(paths.len().div_ceil(2)).for_each(|half| self.move_each(half, action, left)),
        }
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
fn output(mut command: Command, input: &[u8]) -> Result<Vec<u8>, Failure> {
    let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = child.map_err(|error| match error.kind() {
        ErrorKind::NotFound => Failure::Unsupported(
            "Git is not installed, or not on the PATH. Get it from https://git-scm.com/downloads".into(),
        ),
        _ => failed(error),
    })?;
    let stdin = child.stdin.take();
    let output = thread::scope(|scope| {
        // On its own thread, because a hook may print so much that Git waits for us to read before it reads this.
        // A failed write means that Git ended early, and its exit code says why.
        scope.spawn(move || stdin.map(|mut stdin| stdin.write_all(input)));
        child.wait_with_output()
    });
    let output = output.map_err(failed)?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    // Both, because hooks use either, and Git itself prints "nothing to commit" as a normal answer.
    let said = [output.stdout, output.stderr].concat();
    Err(failed(String::from_utf8_lossy(&said).trim()))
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

fn change_kind(letter: u8) -> Option<ChangeKind> {
    match letter {
        b'.' => None,
        b'A' => Some(ChangeKind::Added),
        b'D' => Some(ChangeKind::Deleted),
        // The others are `M`, and `T` for a file that became a link or the reverse.
        _ => Some(ChangeKind::Modified),
    }
}

/// Why Git cannot be asked about a file.
fn unusable(path: &str) -> Option<&'static str> {
    // The status shows a name that is not Unicode with a mark in it, and another file may really be called that.
    path.contains(char::REPLACEMENT_CHARACTER).then_some("a name that may not be valid Unicode cannot be used")
}

/// The diff of a file that Git does not follow yet: all lines are new. Not a diff if there is nothing to read in it. Of a link, Git
/// keeps where it leads.
fn all_new(path: &str) -> Vec<u8> {
    let content = match fs::symlink_metadata(path) {
        Ok(file) if file.is_symlink() => fs::read_link(path).map(|target| target.into_os_string().into_encoded_bytes()),
        Ok(file) if file.is_file() && file.len() <= MAX_BYTES as u64 => fs::read(path),
        _ => Ok(Vec::new()), // It is a repository of its own, a very large file, or gone by now.
    };
    let content = content.unwrap_or_default();
    // There are no lines to show, but another picture must not look the same to a stamp.
    if content.is_empty() || content.contains(&0) {
        return format!("{:?}", Stamp::of(&content)).into_bytes();
    }
    let lines = content.split_inclusive(|byte| *byte == b'\n');
    let mut diff = format!("@@ -0,0 +{} @@\n", Span { start: 1, count: lines.clone().count() as u32 }).into_bytes();
    lines.for_each(|line| diff.extend([b"+", line].concat()));
    if !content.ends_with(b"\n") {
        diff.extend(b"\n\\ No newline at end of file\n");
    }
    diff
}

/// Takes a diff apart into the changes that the user can stage, each a hunk of its own.
fn changes(diff: &[u8]) -> Patch<'_> {
    let mut patch = Patch::parse(diff).unwrap_or_default();
    let lines: usize = patch.hunks.iter().map(|hunk| hunk.lines.len()).sum();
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
