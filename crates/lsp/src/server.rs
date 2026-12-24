//! What differs between the five language servers: their names, and when a rename can be trusted.
//!
//! A server that is asked to rename too early misses files and does not say so. Each has its own way to show that it has
//! finished loading, and its own reason for not seeing the whole project. The design document has the measurements.

use crate::message::{Progress, ServerStatus};
use serde::Deserialize;
use serde_json::Value;
use std::mem;
use std::path::{Path, PathBuf};

/// A language server that superedit knows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Server {
    Ty,
    TypeScript,
    RustAnalyzer,
    Clangd,
    Zls,
}

const ALL: [Server; 5] = [Server::Ty, Server::TypeScript, Server::RustAnalyzer, Server::Clangd, Server::Zls];

/// How many crashes of Zig are too many, because then it hardly crashes by accident. Each costs about a third of a second.
const TOO_MANY_CRASHES: u32 = 20;

/// What a server has told us about loading the project.
#[derive(Default)]
pub(crate) struct Loading {
    pub finished: bool,
    /// What went wrong, in the server's words.
    pub trouble: Option<String>,
    /// Whether Zig crashed since ZLS began to load.
    crashed: bool,
    crashes: u32,
}

impl Server {
    /// Recognises a server by its program, such as `/usr/bin/clangd-23` or `tsc.cmd`.
    pub fn from_program(program: &str) -> Option<Self> {
        let program = Path::new(program).file_stem()?.to_str()?;
        ALL.into_iter().find(|server| {
            program.strip_prefix(server.name()).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ty => "ty",
            Self::TypeScript => "tsc",
            Self::RustAnalyzer => "rust-analyzer",
            Self::Clangd => "clangd",
            Self::Zls => "zls",
        }
    }

    /// The protocol's name for the language. clangd goes by the file's own name instead.
    pub fn language(self) -> &'static str {
        match self {
            Self::Ty => "python",
            Self::TypeScript => "javascript",
            Self::RustAnalyzer => "rust",
            Self::Clangd => "cpp",
            Self::Zls => "zig",
        }
    }

    /// Whether the server loses track of files that change outside the editor, so that only a new one renames correctly.
    pub fn loses_track_of_files(self) -> bool {
        matches!(self, Self::Clangd | Self::Zls)
    }

    /// Whether the file belongs to a project that the server can load. Without one it only knows some of the files.
    pub fn finds_project(self, file: &Path) -> bool {
        match self {
            Self::Clangd => has_compile_commands(file),
            Self::Zls => file.ancestors().skip(1).any(|folder| folder.join("build.zig").is_file()),
            // These two say so themselves, and ty needs no project file.
            Self::Ty | Self::TypeScript | Self::RustAnalyzer => true,
        }
    }

    /// Whether the server has loaded what a correct rename needs.
    pub fn is_ready(self, loading: &Loading, finds_project: bool, all_documents_checked: bool) -> bool {
        match self {
            Self::Ty | Self::TypeScript => true,
            Self::RustAnalyzer => loading.finished,
            // clangd knows the unsaved text of an open file only once it has reported its problems.
            Self::Clangd => all_documents_checked && (loading.finished || !finds_project),
            Self::Zls => loading.finished || !finds_project,
        }
    }

    /// Why a rename may have missed files, and how to fix that.
    pub fn warning(self, loading: &Loading, file: &Path, finds_project: bool) -> Option<String> {
        let trouble = loading.trouble.as_ref();
        match self {
            Self::Ty => None,
            Self::TypeScript => (!finds_project).then(|| {
                "Other files were not checked, because no configuration covers this one. \
                 Add a jsconfig.json, or set allowJs in your tsconfig.json."
                    .into()
            }),
            Self::RustAnalyzer => trouble.map(|trouble| {
                format!("Other files may have been missed, because rust-analyzer reports a problem: {trouble}")
            }),
            Self::Clangd => (!finds_project).then(|| {
                "Only open files were checked, because clangd found no usable compile_commands.json. \
                 Your build tool can write one. With CMake, use -DCMAKE_EXPORT_COMPILE_COMMANDS=ON."
                    .into()
            }),
            Self::Zls if !finds_project => None,
            Self::Zls if trouble.is_some() => Some(
                "Other files may have been missed, because zls could not load build.zig. \
                 Try again. If that does not help, check that `zig` is on your PATH, and run `zig build` to see why."
                    .into(),
            ),
            Self::Zls => has_several_modules(file).then(|| {
                "Files in other modules may have been missed, because zls does not look for them. \
                 Run `zig build` to see whether anything still uses the old name."
                    .into()
            }),
        }
    }
}

impl Loading {
    /// Learns from a notice, if it is the one this server uses to report on its loading.
    pub fn hear(&mut self, server: Server, method: &str, params: &Value) -> Result<(), serde_json::Error> {
        match (server, method) {
            (Server::RustAnalyzer, "experimental/serverStatus") => {
                let status = ServerStatus::deserialize(params)?;
                self.finished = status.quiescent;
                self.trouble = (status.health != "ok").then(|| status.message.unwrap_or_default());
            }
            (Server::Clangd | Server::Zls, "$/progress") => {
                let progress = Progress::deserialize(params)?.value;
                self.finished = progress.kind == "end";
                // ZLS ends with "Success" or "Failed". clangd ends without a word.
                self.trouble = progress.message.filter(|message| message == "Failed");
            }
            // Zig 0.17.1 now and then crashes after it has loaded a project (codeberg.org/ziglang/zig/issues/37217). That ends it
            // with a signal, or with code 3 on Windows. A mistake in build.zig is reported in other words.
            (Server::Zls, "window/logMessage") => {
                let line = params["message"].as_str().and_then(|message| message.lines().next()).unwrap_or_default();
                // The end of the line, because the folder before it can have any name.
                let line = line.trim_end_matches(" with stderr:");
                if line.ends_with("\" terminated with signal ABRT") || line.ends_with("\" exited with code 3") {
                    self.crashed = true;
                    self.crashes += 1;
                }
            }
            // Without Zig, ZLS loads no project and reports no progress. This is all it says, before it answers anything.
            (Server::Zls, "window/showMessage") => {
                const NO_ZIG: [&str; 2] =
                    ["zig executable could not be found", "zig standard library directory could not be resolved"];
                if let Some(message) = params["message"].as_str().filter(|message| NO_ZIG.contains(message)) {
                    (self.finished, self.trouble) = (true, Some(message.into()));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Whether the server has to load the project once more, because Zig crashed. Says so once for each time.
    pub fn must_start_again(&mut self) -> bool {
        self.finished && mem::take(&mut self.crashed) && self.crashes < TOO_MANY_CRASHES
    }
}

/// Whether the project has more than one module. ZLS searches the one that a file belongs to, but not those that import it.
fn has_several_modules(file: &Path) -> bool {
    let builds = file.ancestors().skip(1).map(|folder| folder.join("build.zig")).filter(|build| build.is_file());
    let texts = builds.filter_map(|build| std::fs::read_to_string(build).ok());
    // Every module names its first file this way.
    texts.map(|text| text.matches("root_source_file").count()).sum::<usize>() > 1
}

/// How a source file is compiled. clangd refuses the whole list if one entry has anything else in it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompileCommand {
    directory: PathBuf,
    file: PathBuf,
    command: Option<String>,
    arguments: Option<Vec<String>>,
    #[serde(rename = "output")]
    _output: Option<String>,
}

/// Looks for `compile_commands.json` the way clangd does: in each folder from the file's own upwards, then in its `build`.
/// clangd skips a list it refuses. But a list in which no file exists, such as one from another computer, stops its search,
/// and then it never reports that it has finished.
fn has_compile_commands(file: &Path) -> bool {
    for folder in file.ancestors().skip(1) {
        let places = [folder.join("compile_commands.json"), folder.join("build/compile_commands.json")];
        // Reading a pipe would wait until another program writes to it.
        let mut files = places.iter().filter(|place| place.is_file());
        let Some(text) = files.find_map(|place| std::fs::read(place).ok()) else { continue };
        let Ok(commands) = serde_json::from_slice::<Vec<CompileCommand>>(&text) else { continue };
        if commands.iter().all(|entry| entry.command.is_some() || entry.arguments.is_some()) {
            let mut sources = commands.iter().map(|entry| entry.directory.join(&entry.file));
            return sources.any(|source| source.is_absolute() && source.is_file());
        }
    }
    false
}
