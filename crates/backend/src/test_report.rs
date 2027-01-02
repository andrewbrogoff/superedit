//! The pytest plugin and Node reporter write a line about each test into a file, and this reads along.
//!
//! The file and the plugin are in a private folder outside the project. The output of the tests goes elsewhere and can neither disturb
//! nor imitate a result. A file works on every system, while Python on Windows gets no pipe besides the usual ones.

mod reader;

use lsp::address;
use protocol::{Failure, TestNews};
use std::env;
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File};
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::process::{self, Command};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::SystemTime;

const PLUGIN: &str = include_str!("superedit_pytest.py");

/// What pytest loads as our plugin. Tools like coverage would take a file for a part of the project, and look for it when it is gone. They
/// pass over code whose name starts like this.
const LOADER: &str = r#"import os

with open(os.path.join(os.path.dirname(__file__), "plugin"), encoding="utf-8") as plugin:
    exec(compile(plugin.read(), "<superedit>", "exec"))
"#;

pub const LOAD_PLUGIN: [&str; 2] = ["-p", "superedit_pytest"];

/// The plugin writes shorter ones. If there is a longer one, somebody else has written into the file.
const LONGEST_LINE: usize = 1 << 20;

/// The window keeps what it is told. There is room for more than 100,000 tests, and for the messages of thousands that fail.
const MOST_NAMES: usize = 32 << 20;
const MOST_MESSAGES: usize = 16 << 20;

pub struct TestReport {
    reader: reader::Reader<BufReader<File>>,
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
    /// For pytest, or for this command of Node, which also keeps its usual reporter.
    pub fn new(node: Option<(&mut Command, &str)>) -> Result<Self, Failure> {
        Self::in_private_folder(node).map_err(|error| {
            Failure::Failed(format!("there is no place for their results in {}: {error}", env::temp_dir().display()))
        })
    }

    fn in_private_folder(node: Option<(&mut Command, &str)>) -> io::Result<Self> {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos();
        // Two of the same process can ask within one tick of the clock.
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Relaxed);
        let folder = env::temp_dir().join(format!("superedit-tests-{}-{now}-{number}", process::id()));
        #[cfg_attr(windows, expect(unused_mut, reason = "on Windows, the folder for such files is private already"))]
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&folder)?; // It fails if somebody else has made one with this name.
        let folder = PrivateFolder(folder);
        let mut files = folder.0.clone();
        if let Some((command, usual)) = node {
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
        let results = BufReader::new(File::open(results)?);
        let reader = reader::Reader::new(results, LONGEST_LINE, MOST_NAMES, MOST_MESSAGES);
        Ok(Self { reader, folder })
    }

    /// Where Python finds the plugin. Pytest also has to be told [`LOAD_PLUGIN`].
    pub fn python_path(&self) -> (&'static str, OsString) {
        let mut places = self.folder.0.clone().into_os_string();
        // An empty one counts as none, but an empty place in it is the folder where Python starts.
        if let Some(others) = env::var_os("PYTHONPATH").filter(|others| !others.is_empty()) {
            places.push(if cfg!(windows) { ";" } else { ":" });
            places.push(others);
        }
        ("PYTHONPATH", places)
    }

    /// Some of what was written since the last time. It is empty if there is nothing more yet.
    pub fn news(&mut self) -> Vec<TestNews> {
        self.reader.news()
    }
}
