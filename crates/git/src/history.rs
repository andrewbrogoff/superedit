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
//! history/5d1f09c2ab734e60.lock   locked by the window that changes it. Outside, so that the repository can be deleted. Its time
//!                                 says when a recording last worked
//! history/5d1f09c2ab734e60.open   locked by all windows that have the folder open, so that no other window deletes the repository
//! history/5d1f09c2ab734e60.left-out   a JSON list of what the user has left out. Outside, so that clearing the history keeps it
//! history/5d1f09c2ab734e60.cleared    a repository that is being cleared, for a moment
//! ```
//!
//! It has limits, see [`History::delete_old`], [`History::make_room`] and [`forget_unused`].

use crate::records::{Change, changes, entries};
use crate::{LITERAL, Repo, failed, first_line, git, is_gone, output, output_and_warnings};
use icu_normalizer::ComposingNormalizerBorrowed;
use protocol::{Failure, Stamp, Version};
use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, File};
use std::io::{ErrorKind, Write};
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};
use std::{env, io, str};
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

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// How long an earlier version is kept after a newer one has replaced it, and a history to which nothing is recorded.
const LONGEST: Duration = Duration::from_secs(30 * DAY.as_secs());

/// How much room the history of one folder may take. The files count with their whole size until Git has packed them.
const MOST_BYTES: u64 = 1_000_000_000;

const MOST_FILES: usize = 100_000;

/// Git gets slow with this many files of its own. Then it packs them.
const MOST_LOOSE: u64 = 10_000;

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
    #[expect(dead_code, reason = "dropping it lets go of the lock")]
    in_use: File,
}

impl History {
    /// Finds the history of `folder`, or starts one. `state` is the absolute path of superedit's own folder.
    pub fn open(state: &Path, folder: &Path) -> Result<Self, Failure> {
        let all = state.join("history");
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.recursive(true).create(&all).map_err(failed)?;
        forget_unused(&all);
        let real_root = real_path(folder)?;
        let name = format!("{:016x}", Stamp::of(real_root.as_os_str().as_encoded_bytes()));
        let store = all.join(name);
        let in_use = lock_file(&store, "open").map_err(failed)?;
        in_use.lock_shared().map_err(failed)?;
        let history = Self {
            opened: Repo { root: folder.into() },
            real: Repo { root: real_root },
            real_state: real_path(state)?,
            store,
            in_use,
        };
        let locked = history.lock();
        // On a full disk, nothing can be made ready. But what is there can still be read, and cleared to get room.
        if !history.store.join("HEAD").exists() {
            locked?;
        }
        Ok(history)
    }

    /// Records the files as they are now. Does nothing if they are as they were last time.
    ///
    /// Left out are files that Git ignores, that are larger than [`MAX_BYTES`] or whose name is not valid Unicode, and repositories
    /// inside the folder. What cannot be read at the moment stays as it was, whether it is a file or a whole folder. But if that is a
    /// file which says what Git ignores, nothing is recorded. Nor is it if the files are too many or too large.
    pub fn record(&self) -> Result<(), Failure> {
        self.record_changes(&[], &|| true)
    }

    /// Records the folder as in [`Self::record`]. Recheck the contents of these absolute paths even if their file details
    /// match. An empty list means the watcher could have missed anything, so all contents must be checked.
    ///
    /// Finding out what there is can take long. `is_wanted` says after that whether the user still wants it to be read, and then whether to keep it.
    pub fn record_changes(&self, paths: &[PathBuf], is_wanted: &dyn Fn() -> bool) -> Result<(), Failure> {
        self.check_place()?;
        let lock = self.lock()?;
        // First, because it must happen even if nothing can be recorded.
        self.delete_old()?;
        let allowed = self.allowed()?;
        let known = names(&self.git(&["ls-files", "-z"], b"")?);
        // Before Git reads any file: what is ignored by now may hold a secret.
        let left_out = self.names_left_out()?;
        let must_go = |name: &&String| is_in(name, &left_out) || !self.is_out_of_sight(name);
        self.update(&["--force-remove"], known.difference(&allowed).filter(must_go))?;
        self.recheck(paths, &known)?;
        let changed = names(&self.git(&["diff", "--name-only", "-z"], b"")?);
        let is_news = |name: &&String| !known.contains(*name) || changed.contains(*name);
        // Git would stop at the first one that it cannot read. It does not follow a link. If another program has just put a pipe in the
        // place of the file, opening that would wait for ever.
        let is_readable = |name: &&String| {
            let path = self.real.root.join(name);
            path.is_symlink() || path.is_file() && File::open(path).is_ok()
        };
        let news: Vec<_> = allowed.iter().filter(is_news).filter(is_readable).collect();
        self.make_room(&news)?;
        if !is_wanted() {
            return Ok(());
        }
        self.update(&["--add", "--remove"], news.into_iter())?;
        // That takes long if much is new, and what came meanwhile is in the index by now. It stays there unseen until the next recording.
        if !is_wanted() {
            return Ok(());
        }
        self.commit()?;
        // Not earlier. If nothing is recorded any more, the history gets old like one that nobody uses.
        lock.set_modified(SystemTime::now()).map_err(failed)
    }

    /// A replacement can have the same size and timestamps. Keep the blob IDs but discard Git's cached file details.
    fn recheck(&self, paths: &[PathBuf], known: &HashSet<String>) -> Result<(), Failure> {
        // The watcher can spell a name differently from the index. Even with core.ignoreCase, Git matches paths by case.
        const PREFIX: &str = ":(literal,icase)";
        let mut names = Vec::new();
        let mut room = 8192; // Leave space on the command line for quoting, especially on Windows.
        for path in paths {
            let relative = protocol::tree_path(&self.opened.root, path).ok().and_then(Path::to_str);
            let Some(name) = relative.filter(|name| name.len() + PREFIX.len() < room) else {
                return self.recheck(&[], known);
            };
            let name = name.replace(MAIN_SEPARATOR, "/");
            // Git's icase can miss a non-ASCII alias such as Δ for δ.
            if !name.is_ascii() && !known.contains(&name) {
                return self.recheck(&[], known);
            }
            room -= PREFIX.len() + name.len() + 1;
            names.push(format!("{PREFIX}{name}"));
        }
        let mut list = vec!["--no-literal-pathspecs", "ls-files", "--stage", "-z", "--"];
        list.extend(names.iter().map(String::as_str));
        let entries = self.git(&list, b"")?;
        self.git(&["update-index", "-z", "--index-info"], &entries)?;
        Ok(())
    }

    /// The versions of a file, the newest first. Left out are those in which only the right to run the file has changed.
    ///
    /// `text` is what the user has in the window, if the file is open there. Then the versions are for comparing with it, so those
    /// that hold the same are left out. So are those in which the file was a link, and all of them if it is one now, or a folder
    /// above it is: the window shows the text of the file behind the link, and that file has none of these versions.
    pub fn versions(&self, path: &str, text: Option<&str>) -> Result<Vec<Version>, Failure> {
        self.check_place()?;
        if text.is_some() && self.is_behind_a_link(path) {
            return Ok(Vec::new());
        }
        let listing = self.log("%H", &["--no-renames", "--diff-filter=d", "--", &self.name(path)])?;
        let text = text.map(|text| self.git(&["hash-object", "--stdin"], text.as_bytes())).transpose()?;
        let text = text.as_deref().map(first_line).transpose()?;
        // If this was a folder once, Git also lists what was in it.
        Ok(changes(&listing)
            .filter(|change| change.is_version(text.as_deref()))
            .map(|change| self.version(&change))
            .filter(|version| Path::new(&version.path) == Path::new(path))
            .map(|version| Version { path: path.into(), ..version })
            .collect())
    }

    /// Why nothing of a file is recorded as things are, or why nothing of it is there to compare, in words for the user. `None` if
    /// no reason is found.
    pub fn why_not(&self, path: &str) -> Option<String> {
        if !Path::new(path).starts_with(&self.opened.root) {
            let reason = "This file is not in the open folder, so nothing of it is recorded. Open its folder to see its history.";
            return Some(reason.into());
        }
        let name = self.name(path);
        let file = self.real.root.join(&name);
        let mut folders = file.ancestors().skip(1).take_while(|folder| *folder != self.real.root);
        if let Some(folder) = folders.find(|folder| is_foreign(folder)) {
            let folder = self.opened.root.join(folder.strip_prefix(&self.real.root).ok()?);
            let folder = folder.display();
            return Some(format!(
                "{folder} is a repository of its own, or a link, so nothing in it is recorded here. Open that folder to see its history."
            ));
        }
        if let Ok(target) = fs::read_link(&file) {
            let target = target.display();
            return Some(format!("This is a link to {target}. Open that file to see its earlier versions."));
        }
        if is_in(&name, &self.names_left_out().ok()?) {
            return Some("This file is left out, so nothing new of it is recorded.".into());
        }
        if fs::symlink_metadata(&file).is_ok_and(|file| file.len() > MAX_BYTES as u64) {
            return Some("This file is larger than 8 MiB, so nothing of it is recorded.".into());
        }
        // The file with the rule, the line and the rule, each ended by a zero byte, and nothing if no rule is about this file.
        let (mut command, top) = self.project_git().ok()?;
        command.args(["check-ignore", "--verbose", "-z", "--stdin"]);
        let found = output(command, format!("{name}\0").as_bytes()).ok()?;
        let mut fields = entries(&found).map(String::from_utf8_lossy);
        let (source, line, rule) = (fields.next()?, fields.next()?, fields.next()?);
        // Git also names the rule that takes a file back in, such as `!keep.log`.
        if rule.starts_with('!') {
            return None;
        }
        // Git names the file from the top of the repository. That can be above the opened folder, and then the whole path is needed.
        let source = top.join(&*source);
        let source = source.strip_prefix(&self.real.root).unwrap_or(&source).display();
        Some(format!("Git ignores this file, so nothing of it is recorded (rule `{rule}` in {source}, line {line})."))
    }

    /// How many bytes the copies take.
    pub fn size(&self) -> Result<u64, Failure> {
        self.weight().map(|(_, size)| size)
    }

    /// The last version of each file that is gone, with the one that was deleted last at the top. A link is no file. Nor is one
    /// listed that only got another name, which Git sees if nothing else about it changed in the same recording. A file also
    /// counts as moved if a new one with the same content came in the recording in which it went: its text is in that one.
    /// Only empty files are never taken for each other.
    pub fn deleted(&self) -> Result<Vec<Version>, Failure> {
        self.check_place()?;
        let files = self.log("%P", &["--find-renames=100%", "--no-rename-empty", "--diff-filter=DR"])?;
        let mut seen = HashSet::new();
        let deleted = |change: Change<'_>| {
            let file = self.version(&change);
            // The last time that a name went counts, also if it then was a link or only got another name.
            if !seen.insert(file.path.clone()) || !change.is_deleted_file() {
                return None;
            }
            // It may only be ignored by now. If a folder has its name, the file is gone all the same.
            let path = self.real.root.join(self.name(&file.path));
            let is_folder = fs::symlink_metadata(&path).is_ok_and(|found| found.is_dir());
            let is_nowhere = matches!(self.real.is_there(&path), Ok(false));
            (is_folder || is_nowhere).then_some(file)
        };
        Ok(changes(&files).filter_map(deleted).collect())
    }

    /// The opened folder without links.
    pub fn root(&self) -> &Path {
        &self.real.root
    }

    /// What it takes to put back a file that is gone, as it was in the recording `at`: its place without links, its content and
    /// whether it may be run, which is all that Git keeps of its rights. It is `Unsupported` for a link: where that leads may be
    /// gone or another file by now.
    pub fn gone(&self, at: &str, path: &str) -> Result<(PathBuf, Vec<u8>, bool), Failure> {
        let content = self.read(at, path)?;
        let name = self.name(path);
        // `100755 blob <content><Tab><name>`
        let entry = self.git(&["ls-tree", at, "--", &name], b"")?;
        if !entry.starts_with(b"100") {
            return Err(Failure::Unsupported("it was a link".into()));
        }
        Ok((self.real.root.join(name), content, entry.starts_with(b"100755")))
    }

    /// Whether the file is a link by now, or a folder on the way to it is one. Then a window shows the text of the file behind
    /// the link, and no version of this one is for comparing with that.
    pub fn is_behind_a_link(&self, path: &str) -> bool {
        let file = self.real.root.join(self.name(path));
        file.is_symlink() || self.real.link_above(&file).is_some()
    }

    /// The content of a file as it was in the recording `at`. Of a link, that is where it leads. It is `Unsupported` if the recording
    /// went since it was listed, because it got too old or the history too large.
    pub fn read(&self, at: &str, path: &str) -> Result<Vec<u8>, Failure> {
        self.check_place()?;
        let content = self.git(&["cat-file", "blob", &format!("{at}:{}", self.name(path))], b"");
        if content.is_err() && self.git(&["cat-file", "-e", at], b"").is_err() {
            let reason = "it is no longer kept. Versions go after 30 days, or earlier if they take more than 1 GB";
            return Err(Failure::Unsupported(reason.into()));
        }
        content
    }

    /// Fails if the opened folder is another one by now. The paths of the interface would lead into that one.
    fn check_place(&self) -> Result<(), Failure> {
        let opened = &self.opened.root;
        if real_path(opened)? != self.real.root {
            return Err(failed(format!("{} leads to another folder by now. Open it again", opened.display())));
        }
        Ok(())
    }

    /// The paths of the files and folders that the user has left out, in order.
    pub fn left_out(&self) -> Result<Vec<String>, Failure> {
        Ok(self.names_left_out()?.iter().map(|name| self.opened.full_path(name.as_bytes())).collect())
    }

    /// The same by their names in the opened folder, with `/`. It fails if any of the list cannot be read: that could be a secret.
    fn names_left_out(&self) -> Result<Vec<String>, Failure> {
        let file = self.store.with_extension("left-out");
        let list = match fs::read(&file) {
            Err(error) if is_gone(&error) => return Ok(Vec::new()),
            list => list.and_then(|list| Ok(serde_json::from_slice(&list)?)),
        };
        list.map_err(|error| {
            let file = file.display();
            failed(format!("the list of what you have left out cannot be read. Repair or delete {file} ({error})"))
        })
    }

    /// Leaves a file, or a folder with all that is in it, out of every later recording, or takes it in again. What was recorded of
    /// it before stays until the history is cleared. The rule is its name as it is: no sign in it stands for others, and under
    /// another name it is recorded again. A link is refused, because what it leads to would still be recorded.
    pub fn leave_out(&self, path: &str, leave: bool) -> Result<(), Failure> {
        self.check_place()?;
        if protocol::tree_path(&self.opened.root, Path::new(path)).is_err() {
            return Err(Failure::Unsupported("it is not in the open folder".into()));
        }
        if leave && self.is_behind_a_link(path) {
            let reason = match real_path(Path::new(path)) {
                Ok(target) => match target.strip_prefix(&self.real.root) {
                    Ok(target) => format!("a link leads from there to {}. Leave that out instead", target.display()),
                    Err(_) => {
                        format!("a link leads from there to {}, of which nothing is recorded here", target.display())
                    }
                },
                Err(_) => "it is behind a link that leads nowhere".into(),
            };
            return Err(Failure::Unsupported(reason));
        }
        // Two windows of one folder take turns, so that neither loses what the other has left out.
        let _lock = self.take_turns()?;
        let name = self.name(path);
        let mut left_out = self.names_left_out()?;
        left_out.retain(|known| folded(known) != folded(&name));
        if leave {
            left_out.push(name);
        }
        left_out.sort();
        // Replaced in one step, so that a full disk or a crash leaves the old list.
        let new = self.store.with_extension("left-out.new");
        let write = || -> io::Result<()> {
            let mut file = File::create(&new)?;
            file.write_all(&serde_json::to_vec(&left_out)?)?;
            file.sync_all()?;
            fs::rename(&new, self.store.with_extension("left-out"))
        };
        write().map_err(failed)
    }

    /// Deletes all that was recorded of the folder, for every window that has it open. Nothing brings it back. What is left out
    /// stays left out.
    pub fn clear(&self) -> Result<(), Failure> {
        self.check_place()?;
        // Nothing is made before, because this must work on a full disk too.
        let _lock = self.take_turns()?;
        // Out of the way in one step: half a store would fail in every later recording. If this is interrupted, the next lock
        // deletes the rest.
        let cleared = self.store.with_extension("cleared");
        // Without a store, the rest of an interrupted clearing can still be there.
        for done in [fs::rename(&self.store, &cleared), fs::remove_dir_all(&cleared)] {
            done.or_else(|error| if error.kind() == ErrorKind::NotFound { Ok(()) } else { Err(failed(error)) })?;
        }
        // The old text is gone, which is what was asked for. If the new store cannot be made now, the next lock makes it.
        let _ = self.start();
        Ok(())
    }

    /// Has the store for this window alone, as [`Self::take_turns`] does, and makes sure that there is one.
    fn lock(&self) -> Result<File, Failure> {
        let lock = self.take_turns()?;
        self.start()?;
        Ok(lock)
    }

    /// Waits until no other window changes the store, and keeps them out until the result is dropped.
    fn take_turns(&self) -> Result<File, Failure> {
        let lock = lock_file(&self.store, "lock").map_err(failed)?;
        lock.lock().map_err(failed)?;
        // What a clearing has left that was interrupted.
        let _ = fs::remove_dir_all(self.store.with_extension("cleared"));
        self.clean_up_after_killed_git();
        Ok(lock)
    }

    /// Makes the store, or what is missing of it. Each time, because the first time may have been interrupted.
    fn start(&self) -> Result<(), Failure> {
        // With `SETTINGS`, it changes nothing that is complete.
        self.git(&["init", "--quiet", "--template=", "--initial-branch=history"], b"")?;
        fs::create_dir_all(self.store.join("info")).map_err(failed)?;
        fs::write(self.store.join("info/attributes"), ATTRIBUTES).map_err(failed)
    }

    /// Every later Git would take a lock for another Git at work, and refuse. The new objects that were not finished only take room.
    fn clean_up_after_killed_git(&self) {
        for folder in ["", "refs/heads", "objects", "objects/pack"] {
            for entry in fs::read_dir(self.store.join(folder)).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".lock") || name.starts_with("tmp_") || name.starts_with(".tmp-") {
                    // If one cannot be removed and matters, Git says so.
                    let _ = fs::remove_file(entry.path()).or_else(|_| fs::remove_dir_all(entry.path()));
                }
            }
        }
    }

    /// The names of the files that Git does not ignore.
    fn listed(&self) -> Result<HashSet<String>, Failure> {
        let (mut command, root) = self.project_git()?;
        command.args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"]);
        // The warnings are recognised by their English text.
        command.env("LC_ALL", "C");
        let (listing, warnings) = output_and_warnings(command, b"")?;
        // Git goes on without an ignore file that it cannot read, and lists what may be a secret. It warns about each one that counts,
        // also the user's own. It does not warn if it cannot read the settings that name that one, and nobody notices an ignore file
        // that is gone or half written for a moment.
        let warnings = String::from_utf8_lossy(&warnings);
        let is_unread = |line: &&str| line.contains("unable to access") && !is_skipped_link(line, &root);
        if let Some(warning) = warnings.lines().find(is_unread) {
            let reason = warning.trim_start_matches("warning: ");
            return Err(failed(format!("Git cannot tell which files to ignore: {reason}")));
        }
        Ok(names(&listing))
    }

    /// Prepares the Git that knows which files are ignored, and names the folder from which it counts their names.
    fn project_git(&self) -> Result<(Command, PathBuf), Failure> {
        let mut command = git(&self.real.root);
        let repo = Repo::find(&self.real.root)?;
        if repo.is_none() {
            // Then our repository lists them, by the user's own rules. It must not list what it knows already, because that can be
            // ignored by now, so it gets an index that does not exist.
            self.lead(&mut command).env("GIT_INDEX_FILE", self.store.join("none"));
        }
        // The project's settings can name a program for `fsmonitor`, which would run each time.
        command.args(["-c", "core.fsmonitor=false"]);
        Ok((command, repo.map_or(self.real.root.clone(), |repo| repo.root)))
    }

    /// The names of the files that may be recorded.
    fn allowed(&self) -> Result<HashSet<String>, Failure> {
        let root = &self.real.root;
        let mut allowed = self.listed()?;
        #[cfg(target_os = "linux")]
        omit_trash(root, &mut allowed);
        // Before they are counted, so that leaving something out makes room.
        let left_out = self.names_left_out()?;
        allowed.retain(|name| !is_in(name, &left_out));
        if allowed.len() > MOST_FILES {
            return Err(self.refusal("it has more than 100,000 files"));
        }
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
            // A recording can run while a save is still writing its temporary copy.
            is_file
                && !protocol::is_temporary_save(&path)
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

    /// Once a day, deletes recordings that are too old, and what an interrupted Git has left.
    fn delete_old(&self) -> Result<(), Failure> {
        // Its time says when old recordings were last looked for.
        let looked = self.store.join("info/looked");
        if age(&looked).is_none_or(|age| age >= DAY) {
            let start = SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default().saturating_sub(LONGEST).as_secs();
            let recordings = self.recordings()?;
            // One more than those since the start, because that one was still the current one then. What it holds may have been changed
            // or deleted only yesterday. The clock may have been wrong once, so the dates need not be in order.
            let count = recordings.iter().rposition(|(time, _)| *time >= start).map_or(1, |last| last + 2);
            if recordings.get(count).is_some() || self.unfinished().exists() {
                // If it fails, such as because the disk is nearly full, it is tried again tomorrow. New versions can still be recorded.
                let _ = self.pack(recordings.get(count - 1));
            }
            fs::write(looked, "once a day").map_err(failed)?;
        }
        Ok(())
    }

    /// Deletes the older half of all recordings, and the older half of the others, and so on, until there is room for these new files.
    fn make_room(&self, news: &[&String]) -> Result<(), Failure> {
        let size = |name: &&String| fs::symlink_metadata(self.real.root.join(name)).map_or(0, |file| file.len());
        let needed: u64 = news.iter().map(size).sum();
        let is_too_much = |used| used + needed >= MOST_BYTES;
        let (loose, mut used) = self.weight()?;
        if !is_too_much(used) {
            if loose >= MOST_LOOSE && !self.unfinished().exists() {
                // It only makes Git faster, so if it fails, that is no reason to record nothing. It is tried again on the next day.
                let _ = self.pack(None);
            }
            return Ok(());
        }
        // If nothing is loose or unfinished, that was done already, and still there was no room. Here a failure must end the recording:
        // the store looks larger than it is, and each further try would delete another half.
        if loose != 0 || self.unfinished().exists() {
            self.pack(None)?;
            used = self.weight()?.1;
        }
        // The last recording always stays. If there is no room beside that one, the others would be deleted for nothing.
        let last = self.git(&["rev-list", "--objects", "--disk-usage", "--max-count=1", "--branches"], b"")?;
        let last = first_line(&last)?.parse().map_err(failed)?;
        if is_too_much(last) {
            return Err(self.refusal(match last {
                0 => "its files take more than 1 GB",
                _ => "the last and the new ones take more than 1 GB together",
            }));
        }
        let mut recordings = self.recordings()?;
        // Alone, the last one can take more than Git has said, because it may have been stored as a difference to another one. Then the
        // new files are recorded all the same, and the next recording knows better.
        while is_too_much(used)
            && let [_, _, ..] = recordings[..]
        {
            recordings.truncate(recordings.len() / 2);
            self.pack(recordings.last())?;
            used = self.weight()?.1;
        }
        Ok(())
    }

    fn refusal(&self, reason: &str) -> Failure {
        let folder = self.opened.root.display();
        Failure::Unsupported(format!(
            "No room for the local history of {folder}, because {reason}. Leave a folder out with a right click in Files, or \
            clear the history in its panel. What Git ignores does not count"
        ))
    }

    /// The time and the name of each recording, the newest first.
    fn recordings(&self) -> Result<Vec<(u64, String)>, Failure> {
        let listing = self.git(&["rev-list", "--timestamp", "--branches"], b"")?;
        let listing = String::from_utf8_lossy(&listing);
        let recordings = listing.lines().filter_map(|line| line.split_once(' '));
        Ok(recordings.map(|(time, name)| (time.parse().unwrap_or_default(), name.into())).collect())
    }

    /// This file is there while Git packs. If it is still there later, Git was interrupted or has failed, and the store can hold what
    /// belongs to no recording. That matters once there is no room for new files, and to the daily deletion.
    fn unfinished(&self) -> PathBuf {
        self.store.join("info/unfinished")
    }

    /// Has Git pack everything, and delete what belongs to no recording. If one is given, the history begins with that one from now on.
    fn pack(&self, oldest: Option<&(u64, String)>) -> Result<(), Failure> {
        File::create(self.unfinished()).map_err(failed)?;
        if let Some((_, oldest)) = oldest {
            // For Git, the history begins with the recordings that `shallow` names. It is replaced in one step, because Git refuses to
            // work with half of it.
            let new = self.store.join("shallow.new");
            let write = || -> io::Result<()> {
                let mut file = File::create(&new)?;
                file.write_all(format!("{oldest}\n").as_bytes())?;
                file.sync_all()?;
                fs::rename(&new, self.store.join("shallow"))
            };
            write().map_err(failed)?;
        }
        // The graph would name recordings that are deleted later, and with it Git fails to read those that are left.
        let packed = self.git(&["-c", "gc.writeCommitGraph=false", "gc", "--quiet", "--force", "--prune=now"], b"");
        // If the disk is full, half a pack is left, and takes the room that a small recording needs.
        self.clean_up_after_killed_git();
        packed?;
        fs::remove_file(self.unfinished()).map_err(failed)
    }

    /// How many objects are not packed, and how many bytes the store takes.
    fn weight(&self) -> Result<(u64, u64), Failure> {
        // `size-pack: 1761`, one in each line. The sizes are in KiB.
        let listing = self.git(&["count-objects", "-v"], b"")?;
        let listing = String::from_utf8_lossy(&listing);
        let number = |name| {
            let field = listing.lines().filter_map(|line| line.split_once(": ")).find(|(field, _)| *field == name);
            field.and_then(|(_, number)| number.parse().ok()).unwrap_or(0)
        };
        let size: u64 = ["size", "size-pack"].map(number).iter().sum();
        Ok((number("count"), size * 1024))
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

    /// Lists changes, the newest first, each with what Git says about it. `at` is Git's letter for the recording to name: `%H` is the
    /// one with the change, `%P` the one before. `which` chooses the changes, and can end with `--` and the names of files.
    fn log(&self, at: &str, which: &[&str]) -> Result<Vec<u8>, Failure> {
        // With `--branches`, it is no failure if there is no recording yet.
        let format = format!("--format=/{at} %ct");
        let options = ["log", "--branches", "-z", "--raw", "--no-abbrev", &format];
        self.git(&[&options, which].concat(), b"")
    }

    fn version(&self, change: &Change<'_>) -> Version {
        Version { at: change.at.into(), time: change.time, path: self.opened.full_path(change.name) }
    }

    /// The name of a file in Git, from its full path. Each file has one: a language server can send `keys/./secret`.
    fn name(&self, path: &str) -> String {
        let path: PathBuf = Path::new(path).components().collect();
        self.opened.inside(&path.to_string_lossy()).to_string().replace(MAIN_SEPARATOR, "/")
    }

    /// Runs Git on our repository.
    fn git(&self, arguments: &[&str], input: &[u8]) -> Result<Vec<u8>, Failure> {
        let mut command = git(&self.real.root);
        // Some of the user's variables change settings, and others the content of files.
        for (name, _) in env::vars_os().filter(|(name, _)| name.as_encoded_bytes().starts_with(b"GIT_")) {
            command.env_remove(name);
        }
        // Only our private index may remember the file details that `diff` verified.
        self.lead(&mut command)
            .env("GIT_OPTIONAL_LOCKS", "1")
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

/// Whether a file is one of those that are left out, or in a folder that is.
fn is_in(name: &str, left_out: &[String]) -> bool {
    let name = folded(name);
    left_out.iter().any(|out| name.starts_with(folded(out)))
}

/// A name as it is compared with what is left out. For Windows, `Secret` and `secret` are the same file. On a Mac that depends on
/// the disk, and nearly all of them are like Windows. So it counts as the same there too: on the other disks, a file that differs
/// from a left out one only in that is left out with it, which is better than recording a secret.
/// In lower case alone, the Greek `ΟΣ` and `οσ` would differ, because a `Σ` at the end of a word gets a letter of its own.
///
/// A Mac also takes an `é` of one character and one of `e` and an accent for the same, and its Git lists the first for a file that
/// has the second. No system shows the two as different, so they count as the same everywhere.
///
/// It is a path, because a user who repairs the list can also write `keys/` or `./keys`. That only counts behind a `/`.
fn folded(name: &str) -> PathBuf {
    let name = if cfg!(any(windows, target_os = "macos")) { name.to_lowercase().to_uppercase() } else { name.into() };
    Path::new("/").join(&*ComposingNormalizerBorrowed::new_nfc().normalize(&name))
}

/// Opens the file beside a store that is there to be locked, and makes it if there is none.
fn lock_file(store: &Path, ending: &str) -> io::Result<File> {
    // To empty it would change its time. Some network disks let only a reader share a lock, and only a writer have it alone.
    File::options().create(true).truncate(false).read(true).write(true).open(store.with_extension(ending))
}

/// Deletes each history to which nothing was recorded for so long, because its folder may be gone. If a window has the folder open, its
/// next recording needs the last one, or the text before that change would be lost. What cannot be deleted now is tried again when the
/// next folder is opened.
fn forget_unused(all: &Path) {
    for path in fs::read_dir(all).into_iter().flatten().flatten().map(|entry| entry.path()) {
        // The locks themselves stay, because another window can be waiting for one.
        if path.extension().is_some_and(|ending| ending == "lock")
            && let Ok(in_use) = lock_file(&path, "open")
            && in_use.try_lock().is_ok()
            && age(&path).is_some_and(|age| age >= LONGEST)
        {
            let _ = fs::remove_dir_all(path.with_extension(""));
            let _ = fs::remove_dir_all(path.with_extension("cleared"));
        }
    }
}

/// How long ago a file was written. `None` if there is none, or if its time is still to come.
fn age(path: &Path) -> Option<Duration> {
    fs::metadata(path).ok()?.modified().ok()?.elapsed().ok()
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

/// A move to the trash inside the project must count as a deletion. Match the places used by the backend's `trash.rs`.
#[cfg(target_os = "linux")]
fn omit_trash(root: &Path, names: &mut HashSet<String>) {
    use rustix::fs::{AtFlags, CWD, StatxAttributes, StatxFlags, statx};
    use std::os::unix::fs::MetadataExt;

    let data = env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|data| data.is_absolute());
    let data = data.or_else(|| Some(env::home_dir()?.join(".local/share")));
    let home = data.and_then(|data| data.join("Trash").canonicalize().ok());
    let user = rustix::process::getuid().as_raw();
    let private = format!(".Trash-{user}");
    let shared = format!(".Trash/{user}");
    let is_trash = |folder: &Path| {
        if home.as_deref() == Some(folder) {
            return true;
        }
        let top = if folder.ends_with(&private) {
            folder.parent()
        } else if folder.ends_with(&shared) {
            folder
                .parent()
                .filter(|shared| shared.metadata().is_ok_and(|info| info.mode() & 0o1000 != 0))
                .and_then(Path::parent)
        } else {
            return false;
        };
        // Even a bind mount of a folder on the same disk has its own trash.
        top.is_some_and(|top| {
            statx(CWD, top, AtFlags::empty(), StatxFlags::empty())
                .is_ok_and(|info| info.stx_attributes.contains(StatxAttributes::MOUNT_ROOT))
        }) && folder.metadata().is_ok_and(|info| info.uid() == user)
    };
    let mut checked = HashMap::new();
    names.retain(|name| {
        if !name.contains("/files/") && !name.contains("/info/") {
            return true;
        }
        let path = root.join(name);
        let folders = path
            .ancestors()
            .skip(1)
            .take_while(|part| part.parent() != Some(root))
            .filter(|part| part.ends_with("files") || part.ends_with("info"));
        !folders
            .filter_map(Path::parent)
            .any(|folder| *checked.entry(folder.to_owned()).or_insert_with(|| is_trash(folder)))
    });
}

/// Whether Git does not list what is in a folder: it is a link, or a repository of its own, and Git does not know what that one ignores.
fn is_foreign(folder: &Path) -> bool {
    folder.is_symlink() || fs::symlink_metadata(folder.join(".git")).is_ok()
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
