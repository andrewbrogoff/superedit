//! Local history: private copies of the files in the opened folder, so that an earlier version or a deleted file can come back.
//!
//! The backend opens the [`History`] of a trusted folder and records it when its files have changed. The interface asks for the
//! versions of a file, for what was deleted, and for the content of one version. As in [`Repo`], every call waits for Git.
//!
//! The copies are commits in a Git repository of our own, because Git already knows how to keep many versions in little room.
//! The project's own repository only says which files count, and nothing in it is changed. All is in superedit's state folder:
//!
//! ```text
//! history/5d1f09c2ab734e60        the repository. The name stands for the path of the opened folder, which is in its `config`
//! history/5d1f09c2ab734e60.lock   locked by the window that changes it. Outside, so that the repository can be moved or deleted
//! ```

use crate::{LITERAL, Repo, entries, failed, first_line, git, is_gone, output};
use protocol::{Failure, Stamp};
use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, File};
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::process::Command;
use std::{env, str};
use text::MAX_BYTES;

/// For every call of Git on our own repository, which does not read the user's settings.
const SETTINGS: [&str; 11] = [
    LITERAL,
    // Only this user may read it, whatever rights new files usually get.
    "-c",
    "core.sharedRepository=0600",
    // Otherwise a power cut can leave empty files, and with one of them Git refuses every later recording.
    "-c",
    "core.fsync=all",
    "-c",
    "core.fsyncMethod=batch",
    // It would list recordings that are deleted because of their age.
    "-c",
    "core.logAllRefUpdates=false",
    // On Windows, our folder and the names in it are together often longer than what is usual there.
    "-c",
    "core.longPaths=true",
];

/// Git keeps every byte as it is. These win over the attributes that the project sets.
const ATTRIBUTES: &str = "* -text -ident -filter -working-tree-encoding\n";

/// What a Git that was killed leaves behind. Every later one would take it for another Git at work, and refuse.
const LEFT_BEHIND: [&str; 4] = ["index.lock", "config.lock", "HEAD.lock", "refs/heads/history.lock"];

/// The history of one opened folder.
#[derive(Debug)]
pub struct History {
    /// Our repository, with the opened folder as its files.
    repo: Repo,
    /// The opened folder and the state folder without links, to notice when one is inside the other.
    real_root: PathBuf,
    real_state: PathBuf,
    /// Where Git keeps the copies.
    store: PathBuf,
}

/// A file as it was recorded once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    /// The recording that has it, for [`History::read`].
    pub at: String,
    /// When it was recorded, or for a deleted file, when it was found to be gone. In seconds since 1970.
    pub time: u64,
    /// Its full path.
    pub path: String,
}

impl History {
    /// Finds the history of `folder`, or starts one. `state` is the absolute path of superedit's own folder.
    pub fn open(state: &Path, folder: &Path) -> Result<Self, Failure> {
        let all = state.join("history");
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.recursive(true).create(&all).map_err(failed)?;
        let real_root = fs::canonicalize(folder).map_err(failed)?;
        let name = format!("{:016x}", Stamp::of(real_root.as_os_str().as_encoded_bytes()));
        let history = Self {
            repo: Repo { root: folder.into() },
            real_root,
            real_state: fs::canonicalize(state).map_err(failed)?,
            store: all.join(name),
        };
        let _lock = history.lock()?;
        // Each time, because the first time may have been interrupted. Git keeps what is there.
        history.git(&["init", "--quiet", "--template=", "--initial-branch=history"], b"")?;
        fs::create_dir_all(history.store.join("info")).map_err(failed)?;
        fs::write(history.store.join("info/attributes"), ATTRIBUTES).map_err(failed)?;
        Ok(history)
    }

    /// Records the files as they are now. Does nothing if they are as they were last time.
    ///
    /// Left out are files that Git ignores, that are larger than [`MAX_BYTES`] or whose name is not valid Unicode, and repositories
    /// inside the folder. A file that cannot be read at the moment stays as it was.
    pub fn record(&self) -> Result<(), Failure> {
        let _lock = self.lock()?;
        let allowed = self.allowed()?;
        let known = names(&self.git(&["ls-files", "-z"], b"")?);
        // Before Git reads any file: what is ignored by now may hold a secret.
        self.update(&["--force-remove"], known.difference(&allowed))?;
        // Unlike `ls-files`, this also notes that a file was only touched, and does not read it again next time.
        let changed = names(&self.git(&["diff", "--name-only", "-z"], b"")?);
        let is_news = |name: &&String| !known.contains(*name) || changed.contains(*name);
        // Git would stop at the first one that it cannot read. It does not follow a link.
        let is_readable = |name: &&String| {
            let path = self.repo.root.join(name);
            path.is_symlink() || File::open(path).is_ok()
        };
        self.update(&["--add", "--remove"], allowed.iter().filter(is_news).filter(is_readable))?;
        self.commit()
    }

    /// The versions of a file, the newest first.
    pub fn versions(&self, path: &str) -> Result<Vec<Version>, Failure> {
        let mut versions = self.log("%H", "--diff-filter=d", &["--", &self.name(path)])?;
        // If this was a folder once, Git also lists what was in it.
        versions.retain(|version| version.path == path);
        Ok(versions)
    }

    /// The last version of each file that is gone, with the one that was deleted last at the top.
    pub fn deleted(&self) -> Result<Vec<Version>, Failure> {
        let mut files = self.log("%P", "--diff-filter=D", &[])?;
        let mut seen = HashSet::new();
        files.retain(|file| {
            // It may only be ignored by now. If a folder has its name, the file is gone all the same.
            let is_folder = fs::symlink_metadata(&file.path).is_ok_and(|found| found.is_dir());
            let is_nowhere = matches!(self.repo.is_there(Path::new(&file.path)), Ok(false));
            (is_folder || is_nowhere) && seen.insert(file.path.clone())
        });
        Ok(files)
    }

    /// The content of a file as it was in the recording `at`. Of a link, that is where it leads.
    pub fn read(&self, at: &str, path: &str) -> Result<Vec<u8>, Failure> {
        self.git(&["cat-file", "blob", &format!("{at}:{}", self.name(path))], b"")
    }

    /// Waits until no other window changes the store, and keeps them out until the result is dropped.
    fn lock(&self) -> Result<File, Failure> {
        let lock = File::create(self.store.with_extension("lock")).map_err(failed)?;
        lock.lock().map_err(failed)?;
        for name in LEFT_BEHIND {
            // If it is there and cannot be removed, Git says so.
            let _ = fs::remove_file(self.store.join(name));
        }
        Ok(lock)
    }

    /// The names of the files that may be recorded.
    fn allowed(&self) -> Result<HashSet<String>, Failure> {
        let root = &self.repo.root;
        let mut command = git(root);
        if Repo::find(root)?.is_none() {
            // Then our repository lists them, by the user's own rules. It must not list what it knows already, because that can be
            // ignored by now, so it gets an index that does not exist.
            self.lead(&mut command).env("GIT_INDEX_FILE", self.store.join("none"));
        }
        // The project's settings can name a program for `fsmonitor`, which would run each time.
        command.args(["-c", "core.fsmonitor=false", "ls-files", "-z", "--cached", "--others", "--exclude-standard"]);
        let mut allowed = names(&output(command, b"")?);
        let mut is_behind_link = HashMap::new();
        allowed.retain(|name| {
            let path = root.join(name);
            let is_file = match fs::symlink_metadata(&path) {
                Ok(file) => file.is_symlink() || file.is_file() && file.len() <= MAX_BYTES as u64,
                Err(error) => !is_gone(&error),
            };
            // Asked once for each folder, because there can be very many files.
            let folder = path.parent().map(Path::to_path_buf);
            is_file
                && !self.real_root.join(name).starts_with(&self.real_state)
                && !*is_behind_link.entry(folder).or_insert_with(|| self.repo.link_above(&path).is_some())
        });
        Ok(allowed)
    }

    /// Changes what the next recording holds.
    fn update<'name>(&self, how: &[&str], names: impl Iterator<Item = &'name String>) -> Result<(), Failure> {
        let names: Vec<_> = names.map(String::as_str).collect();
        if !names.is_empty() {
            self.git(&[&["update-index"], how, &["-z", "--stdin"]].concat(), names.join("\0").as_bytes())?;
        }
        Ok(())
    }

    fn commit(&self) -> Result<(), Failure> {
        let tree = first_line(&self.git(&["write-tree"], b"")?)?;
        let last = self.git(&["rev-parse", "--revs-only", "HEAD", "HEAD^{tree}"], b"")?;
        let last = String::from_utf8_lossy(&last);
        let mut last = last.lines();
        let parent = last.next();
        if last.next() == Some(&tree) {
            return Ok(());
        }
        let parents: Vec<_> = parent.iter().flat_map(|parent| ["-p", parent]).collect();
        let commit = first_line(&self.git(&[&["commit-tree", &tree], &parents[..]].concat(), b"")?)?;
        // Git compares the last value with what it finds. So if the branch is damaged, this fails, and does not start all over.
        self.git(&["update-ref", "HEAD", &commit, parent.unwrap_or_default()], b"").map(drop)
    }

    /// Lists changes, the newest first. `at` is Git's letter for the recording to name: `%H` is the one with the change, `%P` the one before.
    fn log(&self, at: &str, filter: &str, paths: &[&str]) -> Result<Vec<Version>, Failure> {
        // With `--branches`, it is no failure if there is no recording yet.
        let format = format!("--format=/{at} %ct");
        let options = ["log", "--branches", "-z", "--no-renames", "--name-status", filter, &format];
        let listing = self.git(&[&options, paths].concat(), b"")?;
        let (mut at, mut time, mut versions) = (String::new(), 0, Vec::new());
        // `/<hash> <time>`, and then for each file its kind of change and its name.
        let mut fields = entries(&listing);
        while let Some(field) = fields.next() {
            if let Some(recording) = field.strip_prefix(b"/") {
                let recording = String::from_utf8_lossy(recording);
                let (hash, seconds) = recording.split_once(' ').unwrap_or_default();
                (at, time) = (hash.into(), seconds.parse().unwrap_or_default());
            } else if let Some(name) = fields.next() {
                versions.push(Version { at: at.clone(), time, path: self.repo.full_path(name) });
            }
        }
        Ok(versions)
    }

    /// The name of a file in Git, from its full path.
    fn name(&self, path: &str) -> String {
        self.repo.inside(path).to_string().replace(MAIN_SEPARATOR, "/")
    }

    /// Runs Git on our repository.
    fn git(&self, arguments: &[&str], input: &[u8]) -> Result<Vec<u8>, Failure> {
        let mut command = git(&self.repo.root);
        // Some of the user's variables change settings, and others the content of files.
        for (name, _) in env::vars_os().filter(|(name, _)| name.as_encoded_bytes().starts_with(b"GIT_")) {
            command.env_remove(name);
        }
        self.lead(&mut command)
            .envs([("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_NOSYSTEM", "1")])
            // Without a name and an address, Git makes no commit.
            .envs([("GIT_AUTHOR_NAME", "superedit"), ("GIT_AUTHOR_EMAIL", "superedit@localhost")])
            .envs([("GIT_COMMITTER_NAME", "superedit"), ("GIT_COMMITTER_EMAIL", "superedit@localhost")])
            .args(SETTINGS)
            .args(arguments);
        output(command, input)
    }

    /// Points Git to our repository. Its files are where Git is started, in the opened folder.
    fn lead<'command>(&self, command: &'command mut Command) -> &'command mut Command {
        command.env("GIT_DIR", &self.store).env("GIT_WORK_TREE", ".")
    }
}

/// The names in a listing of Git, without those that are not Unicode.
fn names(listing: &[u8]) -> HashSet<String> {
    entries(listing).filter_map(|name| str::from_utf8(name).ok()).map(String::from).collect()
}
