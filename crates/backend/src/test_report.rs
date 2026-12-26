//! The pytest plugin and Node reporter write a line about each test into a file, and this reads along.
//!
//! The file and the plugin are in a private folder outside the project. The output of the tests goes elsewhere and can neither disturb
//! nor imitate a result. A file works on every system, while Python on Windows gets no pipe besides the usual ones.

use lsp::address;
use protocol::{TestNews, TestResult};
use std::fs::{self, DirBuilder, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::SystemTime;
use std::{env, iter, mem};

const PLUGIN: &str = include_str!("superedit_pytest.py");

/// What pytest loads as our plugin. Tools like coverage would take a file for a part of the project, and look for it when it is gone. They
/// pass over code whose name starts like this.
const LOADER: &str = r#"import os

with open(os.path.join(os.path.dirname(__file__), "plugin"), encoding="utf-8") as plugin:
    exec(compile(plugin.read(), "<superedit>", "exec"))
"#;

/// The plugin writes shorter ones. If there is a longer one, somebody else has written into the file.
const LONGEST_LINE: usize = 1 << 20;

/// How many results are sent together.
const MOST_AT_ONCE: usize = 500;
/// After so many bytes no more is added, because the window refuses a message that is far longer.
const ENOUGH_AT_ONCE: usize = 1 << 20;

/// The window keeps what it is told. There is room for more than 100,000 tests, and for the messages of thousands that fail.
const MOST_NAMES: usize = 32 << 20;
const MOST_MESSAGES: usize = 16 << 20;
/// What a test takes besides its names.
const EACH: usize = 100;

const NO_ROOM: &str = "Too many tests have a message. The output of all tests has this one too.";

pub struct TestReport {
    /// `None` after something that the plugin does not write, or too much. Then the end is never told, so nobody takes the rest for
    /// all of it.
    results: Option<BufReader<File>>,
    /// The start of a line that was not written to its end yet.
    line: Vec<u8>,
    /// How many more bytes are passed on.
    room_for_names: usize,
    room_for_messages: usize,
    /// The real path of the open folder, and the one by which the user has opened it.
    paths: Option<[String; 2]>,
    /// It comes last, because Windows deletes no file that is open.
    folder: PrivateFolder,
}

struct PrivateFolder(PathBuf);

impl Drop for PrivateFolder {
    fn drop(&mut self) {
        // If something stays there, the system clears its folder for such files sooner or later.
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl TestReport {
    pub fn new(open_folder: &Path, command: &mut Command, node_reporter: Option<&str>) -> io::Result<Self> {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let folder = env::temp_dir().join(format!("superedit-tests-{}-{now}", process::id()));
        #[cfg_attr(windows, expect(unused_mut, reason = "on Windows, the folder for such files is private already"))]
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&folder)?; // It fails if somebody else has made one with this name.
        let folder = PrivateFolder(folder);
        let mut files = folder.0.clone();
        if let Some(usual) = node_reporter {
            // Without process isolation Node would count the reporter in the project's coverage.
            files.push("node_modules");
            fs::create_dir(&files)?;
            let reporter = files.join("node_tests.cjs");
            let url = reporter
                .to_str()
                .and_then(|path| address::from_path(path, address::HERE))
                .ok_or_else(|| io::Error::other("Node needs an absolute path"))?;
            fs::write(&reporter, include_bytes!("node_tests.cjs"))?;
            command
                .arg(format!("--test-reporter={usual}"))
                .arg("--test-reporter-destination=stdout")
                .arg(format!("--test-reporter={url}"))
                // Node requires a destination even though our reporter yields nothing.
                .arg("--test-reporter-destination=stderr");
        } else {
            fs::write(files.join("superedit_pytest.py"), LOADER)?;
            fs::write(files.join("plugin"), PLUGIN)?;
        }
        let results = files.join("results");
        File::create(&results)?;
        Ok(Self {
            results: Some(BufReader::new(File::open(results)?)),
            line: Vec::new(),
            room_for_names: MOST_NAMES,
            room_for_messages: MOST_MESSAGES,
            paths: open_folder
                .canonicalize()
                .ok()
                .map(|real| [real, open_folder.into()].map(|path| path.display().to_string())),
            folder,
        })
    }

    /// Lets this command, which must be pytest, load the plugin.
    pub fn load_plugin(&self, command: &mut Command) {
        let mut places = self.folder.0.clone().into_os_string();
        // An empty one counts as none, but an empty place in it is the folder where Python starts.
        if let Some(others) = env::var_os("PYTHONPATH").filter(|others| !others.is_empty()) {
            places.push(if cfg!(windows) { ";" } else { ":" });
            places.push(others);
        }
        command.args(["-p", "superedit_pytest"]).env("PYTHONPATH", places);
    }

    /// Some of what was written since the last time. It is empty if there is nothing more yet.
    pub fn news(&mut self) -> Vec<TestNews> {
        let mut news = Vec::new();
        let mut room = ENOUGH_AT_ONCE;
        while news.len() < MOST_AT_ONCE && room > 0 && self.reads_line() {
            room = room.saturating_sub(self.line.len());
            let one = serde_json::from_slice(&mem::take(&mut self.line)).ok();
            let one = one.map(|one| self.within_limits(one).unwrap_or(TestNews::NoRoom));
            if matches!(one, None | Some(TestNews::NoRoom)) {
                self.results = None;
            }
            news.extend(one);
        }
        news
    }

    /// Whether there is a whole line now.
    fn reads_line(&mut self) -> bool {
        let Some(results) = &mut self.results else { return false };
        let room = LONGEST_LINE.saturating_sub(self.line.len());
        // What cannot be read counts as not written, and then the end is missing.
        let _ = results.take(room as u64).read_until(b'\n', &mut self.line);
        self.line.ends_with(b"\n")
    }

    /// A program only learns the real path of the folder in which it runs. The user and the window know the other one.
    fn follow_link(&self, path: &mut String) {
        if let Some([real, opened]) = &self.paths
            && Path::new(path).starts_with(real)
        {
            path.replace_range(..real.len(), opened);
        }
    }

    fn within_limits(&mut self, mut news: TestNews) -> Option<TestNews> {
        if let TestNews::Result(TestResult { group, name, message, place, .. }) = &mut news {
            for path in iter::once(&mut *group).chain(place.as_mut().map(|(path, _)| path)) {
                self.follow_link(path);
            }
            let place = place.as_ref().map_or(0, |(path, _)| path.len());
            self.room_for_names =
                self.room_for_names.checked_sub([EACH, group.len(), name.len(), place].iter().sum())?;
            match self.room_for_messages.checked_sub(message.len()) {
                Some(room) => self.room_for_messages = room,
                None => *message = NO_ROOM.into(),
            }
        }
        Some(news)
    }
}
