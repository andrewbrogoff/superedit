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

use crate::{LITERAL, Repo, entries, failed, first_line, git, is_gone, output, output_and_warnings};
use protocol::{Failure, Stamp};
use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, File};
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::process::Command;
use std::{env, str};
use text::MAX_BYTES;

/// For every call of Git on our own repository, which does not read the user's settings.
const SETTINGS: [&str; 15] = [
    LITERAL,
    // A second `init` changes a repository to the formats that this Git prefers, and then its recordings are lost. Git 3 prefers others.
    "-c",
    "init.defaultRefFormat=files",
    "-c",
    "init.defaultObjectFormat=sha1",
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

/// What a Git that was killed leaves behind, in the format that `SETTINGS` names. Every later one would take it for another Git at
/// work, and refuse.
const LEFT_BEHIND: [&str; 4] = ["index.lock", "config.lock", "HEAD.lock", "refs/heads/history.lock"];

/// The history of one opened folder.
#[derive(Debug)]
pub struct History {
    /// The folder as the user has opened it, for the paths that the interface knows.
    opened: Repo,
    /// The same folder without links. All work on the disk goes there, because a link can lead to another project by now.
    real: Repo,
    /// The state folder without links, to notice when it is inside the opened one.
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
        let real_root = real_path(folder)?;
        let name = format!("{:016x}", Stamp::of(real_root.as_os_str().as_encoded_bytes()));
        let history = Self {
            opened: Repo { root: folder.into() },
            real: Repo { root: real_root },
            real_state: real_path(state)?,
            store: all.join(name),
        };
        let _lock = history.lock()?;
        // Each time, because the first time may have been interrupted. With `SETTINGS`, it changes nothing that is complete.
        history.git(&["init", "--quiet", "--template=", "--initial-branch=history"], b"")?;
        fs::create_dir_all(history.store.join("info")).map_err(failed)?;
        fs::write(history.store.join("info/attributes"), ATTRIBUTES).map_err(failed)?;
        Ok(history)
    }

    /// Records the files as they are now. Does nothing if they are as they were last time.
    ///
    /// Left out are files that Git ignores, that are larger than [`MAX_BYTES`] or whose name is not valid Unicode, and repositories
    /// inside the folder. What cannot be read at the moment stays as it was, whether it is a file or a whole folder. But if that is a
    /// file which says what Git ignores, nothing is recorded.
    pub fn record(&self) -> Result<(), Failure> {
        if real_path(&self.opened.root)? != self.real.root {
            return Err(failed(format!(
                "{} leads to another folder by now. Open it again",
                self.opened.root.display()
            )));
        }
        let _lock = self.lock()?;
        let allowed = self.allowed()?;
        let known = names(&self.git(&["ls-files", "-z"], b"")?);
        // Before Git reads any file: what is ignored by now may hold a secret.
        self.update(&["--force-remove"], known.difference(&allowed).filter(|name| !self.is_out_of_sight(name)))?;
        // Unlike `ls-files`, this also notes that a file was only touched, and does not read it again next time.
        let changed = names(&self.git(&["diff", "--name-only", "-z"], b"")?);
        let is_news = |name: &&String| !known.contains(*name) || changed.contains(*name);
        // Git would stop at the first one that it cannot read. It does not follow a link. If another program has just put a pipe in the
        // place of the file, opening that would wait for ever.
        let is_readable = |name: &&String| {
            let path = self.real.root.join(name);
            path.is_symlink() || path.is_file() && File::open(path).is_ok()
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
            // One look at the disk for each file is enough, however often it was deleted.
            if !seen.insert(file.path.clone()) {
                return false;
            }
            // It may only be ignored by now. If a folder has its name, the file is gone all the same.
            let path = self.real.root.join(self.name(&file.path));
            let is_folder = fs::symlink_metadata(&path).is_ok_and(|found| found.is_dir());
            let is_nowhere = matches!(self.real.is_there(&path), Ok(false));
            is_folder || is_nowhere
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

    /// The names of the files that Git does not ignore.
    fn listed(&self) -> Result<HashSet<String>, Failure> {
        let mut command = git(&self.real.root);
        let repo = Repo::find(&self.real.root)?;
        if repo.is_none() {
            // Then our repository lists them, by the user's own rules. It must not list what it knows already, because that can be
            // ignored by now, so it gets an index that does not exist.
            self.lead(&mut command).env("GIT_INDEX_FILE", self.store.join("none"));
        }
        // The project's settings can name a program for `fsmonitor`, which would run each time.
        command.args(["-c", "core.fsmonitor=false", "ls-files", "-z", "--cached", "--others", "--exclude-standard"]);
        // The warnings are recognised by their English text.
        command.env("LC_ALL", "C");
        let (listing, warnings) = output_and_warnings(command, b"")?;
        // Git goes on without an ignore file that it cannot read, and lists what may be a secret. It warns about each one that counts,
        // also the user's own. It does not warn if it cannot read the settings that name that one, and nobody notices an ignore file
        // that is gone or half written for a moment.
        let warnings = String::from_utf8_lossy(&warnings);
        let root = repo.map_or(self.real.root.clone(), |repo| repo.root);
        let is_unread = |line: &&str| line.contains("unable to access") && !is_skipped_link(line, &root);
        if let Some(warning) = warnings.lines().find(is_unread) {
            let reason = warning.trim_start_matches("warning: ");
            return Err(failed(format!("Git cannot tell which files to ignore: {reason}")));
        }
        Ok(names(&listing))
    }

    /// The names of the files that may be recorded.
    fn allowed(&self) -> Result<HashSet<String>, Failure> {
        let root = &self.real.root;
        let mut allowed = self.listed()?;
        // Git can still list what is behind a link by now, or in a repository of its own. It does not know what that one ignores.
        let is_foreign = |folder: &Path| folder.is_symlink() || fs::symlink_metadata(folder.join(".git")).is_ok();
        let mut is_elsewhere = HashMap::new();
        allowed.retain(|name| {
            let path = root.join(name);
            let is_file = match fs::symlink_metadata(&path) {
                Ok(file) => file.is_symlink() || file.is_file() && file.len() <= MAX_BYTES as u64,
                // Nobody may look at it at the moment. So it counts as there, and keeps its last version.
                Err(error) => !is_gone(&error),
            };
            // Asked once for each folder, because there can be very many files.
            let folder = path.parent().map(Path::to_path_buf);
            let mut folders = path.ancestors().skip(1).take_while(|folder| folder != root);
            is_file
                && !path.starts_with(&self.real_state)
                && !*is_elsewhere.entry(folder).or_insert_with(|| folders.any(is_foreign))
        });
        Ok(allowed)
    }

    /// Whether a file can be missing in the list only because Git may not look into a folder at the moment.
    fn is_out_of_sight(&self, name: &str) -> bool {
        let path = self.real.root.join(name);
        let mut folders = path.ancestors().skip(1).take_while(|folder| folder.starts_with(&self.real.root));
        self.real.link_above(&path).is_none()
            && folders.any(|folder| fs::read_dir(folder).is_err_and(|error| !is_gone(&error)))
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
        let parents: Vec<_> = last.next().iter().flat_map(|parent| ["-p", parent]).collect();
        if last.next() == Some(&tree) {
            return Ok(());
        }
        let commit = first_line(&self.git(&[&["commit-tree", &tree], &parents[..]].concat(), b"")?)?;
        self.git(&["update-ref", "HEAD", &commit], b"").map(drop)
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
                versions.push(Version { at: at.clone(), time, path: self.opened.full_path(name) });
            }
        }
        Ok(versions)
    }

    /// The name of a file in Git, from its full path.
    fn name(&self, path: &str) -> String {
        self.opened.inside(path).to_string().replace(MAIN_SEPARATOR, "/")
    }

    /// Runs Git on our repository.
    fn git(&self, arguments: &[&str], input: &[u8]) -> Result<Vec<u8>, Failure> {
        let mut command = git(&self.real.root);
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

/// The path of something without links.
fn real_path(path: &Path) -> Result<PathBuf, Failure> {
    let real = fs::canonicalize(path).map_err(failed)?;
    // The answer is like `\\?\C:\work` or `\\?\UNC\server\work`, and not every program can start there.
    if cfg!(windows)
        && let Some(text) = real.to_str()
    {
        return Ok(text.replacen(r"\\?\UNC\", r"\\", 1).trim_start_matches(r"\\?\").into());
    }
    Ok(real)
}

/// Whether a warning is about a `.gitignore` of the project that is a link. Git never follows one, so nothing is missing without it.
/// It does follow a link to `.git/info/exclude` and to the ignore file of the user, and then the same reason means that nobody can,
/// because the link goes in circles.
fn is_skipped_link(warning: &str, root: &Path) -> bool {
    let name = warning.strip_prefix("warning: unable to access '");
    let name = name.and_then(|rest| rest.strip_suffix("': Too many levels of symbolic links"));
    name.is_some_and(|name| root.join(name).try_exists().is_ok())
}

/// The names in a listing of Git, without those that are not Unicode.
fn names(listing: &[u8]) -> HashSet<String> {
    entries(listing).filter_map(|name| str::from_utf8(name).ok()).map(String::from).collect()
}
