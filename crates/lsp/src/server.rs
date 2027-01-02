//! What differs between the six language servers: their names, how they write documentation, and when a rename can be trusted.
//!
//! A server that is asked to rename too early misses files and does not say so. Each has its own way to show that it has
//! finished loading, and its own reason for not seeing the whole project. The design document has the measurements.

use crate::NOTE_ABOUT_OTHER_PARTS;
use crate::message::{Progress, ServerStatus};
use protocol::Dialect;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::mem;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A language server that superedit knows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Server {
    Ty,
    /// Looks for problems, offers fixes for them and reformats. Everything else is asked of ty.
    Ruff,
    TypeScript,
    RustAnalyzer,
    Clangd,
    Zls,
}

const ALL: [Server; 6] =
    [Server::Ty, Server::Ruff, Server::TypeScript, Server::RustAnalyzer, Server::Clangd, Server::Zls];

/// How many crashes of Zig are too many, because then it hardly crashes by accident. Each costs about a third of a second.
const TOO_MANY_CRASHES: u32 = 20;

/// What a server has told us about loading the project.
#[derive(Default)]
pub(crate) struct Loading {
    /// Whether the server has finished, or `None` if it has said nothing about that. Some never do.
    pub finished: Option<bool>,
    /// How often rust-analyzer has finished. It loads again when the project changes.
    pub times: u64,
    /// What went wrong, in the server's words.
    pub trouble: Option<String>,
    /// The projects in which rustc looks at the saved files now.
    rustc_runs: HashSet<String>,
    /// When the first of those began, or of the last ones. A report does not say from which it is.
    pub rustc_began: Option<SystemTime>,
    /// Whether Zig crashed since ZLS began to load.
    crashed: bool,
    crashes: u32,
}

impl Server {
    pub fn from_name(name: &str) -> Option<Self> {
        ALL.into_iter().find(|server| server.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ty => "ty",
            Self::Ruff => "ruff",
            Self::TypeScript => "tsc",
            Self::RustAnalyzer => "rust-analyzer",
            Self::Clangd => "clangd",
            Self::Zls => "zls",
        }
    }

    /// The protocol's name for the language of a file. clangd goes by the file's own name instead.
    pub fn language(self, file: &str) -> &'static str {
        match self {
            Self::Ty | Self::Ruff => "python",
            Self::TypeScript => match Dialect::of(file) {
                Some(Dialect::TypeScript) => "typescript",
                Some(Dialect::Tsx) => "typescriptreact",
                Some(Dialect::Jsx) => "javascriptreact",
                _ => "javascript",
            },
            Self::RustAnalyzer => "rust",
            Self::Clangd => "cpp",
            Self::Zls => "zig",
        }
    }

    /// Whether the server's documentation is worse as plain text than as Markdown. The others add marks to what the user wrote.
    pub fn needs_markdown(self) -> bool {
        // TypeScript puts the text right behind the code, and rust-analyzer drops the user's own marks.
        matches!(self, Self::TypeScript | Self::RustAnalyzer)
    }

    /// What the server should do in another way than it does by itself.
    pub fn options(self) -> Option<Value> {
        // Otherwise many names in the documentation come with a long address.
        (self == Self::RustAnalyzer).then(|| json!({ "hover": { "links": { "enable": false } } }))
    }

    /// Whether the server loses track of files that change outside the editor, so that only a new one renames correctly.
    pub fn loses_track_of_files(self) -> bool {
        matches!(self, Self::Clangd | Self::Zls)
    }

    /// The folder of the project that the file belongs to, if the server can load it. Without one it only knows some of the files.
    pub fn project(self, file: &Path, open_folder: &Path) -> Option<PathBuf> {
        match self {
            Self::Clangd => folder_with_compile_commands(file).map(Path::to_owned),
            // Of several, ZLS prefers the highest.
            Self::Zls => folders_with_build_file(file).last().map(Path::to_owned),
            // rust-analyzer and TypeScript say so themselves, and ty needs no project file.
            Self::Ty | Self::Ruff | Self::TypeScript | Self::RustAnalyzer => Some(open_folder.to_owned()),
        }
    }

    /// Whether the server has loaded what a correct rename needs, and with rust-analyzer also reformatting.
    pub fn is_ready(self, loading: &Loading, has_project: bool, all_documents_checked: bool) -> bool {
        let has_finished = loading.finished == Some(true);
        match self {
            Self::Ty | Self::Ruff | Self::TypeScript => true,
            Self::RustAnalyzer => has_finished,
            // clangd knows the unsaved text of an open file only once it has reported its problems.
            Self::Clangd => all_documents_checked && (has_finished || !has_project),
            Self::Zls => has_finished || !has_project,
        }
    }

    /// Why a rename or a list of uses may have missed files, and how to fix that.
    pub fn warning(self, loading: &Loading, file: &Path, project: Option<&Path>, open_folder: &Path) -> Option<String> {
        let trouble = loading.trouble.as_ref();
        let has_project = project.is_some();
        // The name of a folder, if it is only a part of the open one. Windows has two ways to write the same path.
        let part = |folder: &Path| {
            let part = folder.canonicalize().ok()?.strip_prefix(open_folder).ok()?.display().to_string();
            Some(part).filter(|part| !part.is_empty())
        };
        let reason = match self {
            Self::Ty => {
                let has_src = |folder: &Path| folder.join("pyproject.toml").is_file() && folder.join("src").is_dir();
                file.ancestors().skip(1).find(|folder| has_src(folder)).and_then(part).map(|part| {
                    format!(
                        "Other files may have been missed, because ty does not read the pyproject.toml in `{part}`. \
                         Look for the name there too. \
                         Installing it as editable (`pip install -e`) in the .venv of the open folder can help."
                    )
                })
            }
            Self::TypeScript => (!has_project).then(|| {
                let is_typed = file.to_str().and_then(Dialect::of).is_some_and(Dialect::is_typed);
                let advice = if is_typed {
                    "Add a tsconfig.json, or include this file in yours."
                } else {
                    "Add a jsconfig.json, or set allowJs in your tsconfig.json."
                };
                format!("Other files were not checked, because no configuration covers this one. {advice}")
            }),
            Self::RustAnalyzer => trouble.map(|trouble| {
                format!("Other files may have been missed, because rust-analyzer reports a problem: {trouble}")
            }),
            Self::Clangd => (!has_project).then(|| {
                "Only open files were checked, because clangd found no usable compile_commands.json. \
                 Your build tool can write one. With CMake, use -DCMAKE_EXPORT_COMPILE_COMMANDS=ON."
                    .into()
            }),
            Self::Ruff => None,
            Self::Zls if !has_project => None,
            Self::Zls if trouble.is_some() => Some(
                "Other files may have been missed, because zls could not load build.zig. \
                 Try again. If that does not help, check that `zig` is on your PATH, and run `zig build` to see why."
                    .into(),
            ),
            Self::Zls => has_several_modules(file).then(|| {
                "Files in other modules may have been missed, because zls does not look for them. \
                 Look for the name there too. After a rename, save all files and run `zig build` to see whether anything still uses the old one."
                    .into()
            }),
        };
        // With a project of its own, a folder next to this one can use the name too.
        let outside = project.and_then(part).map(|part| {
            let name = self.name();
            format!(
                "{NOTE_ABOUT_OTHER_PARTS}`{part}` may have been missed, because {name} may not look outside its project. \
                 Look for the name there too."
            )
        });
        let warnings: Vec<String> = reason.into_iter().chain(outside).collect();
        (!warnings.is_empty()).then(|| warnings.join(" "))
    }
}

impl Loading {
    /// Whether the server has said that it is loading, and not yet that it has finished.
    pub fn is_going_on(&self) -> bool {
        self.finished == Some(false)
    }

    /// Learns from a notice, if it is the one this server uses to report on its loading.
    pub fn hear(&mut self, server: Server, method: &str, params: &Value) -> Result<(), serde_json::Error> {
        match (server, method) {
            (Server::RustAnalyzer, "experimental/serverStatus") => {
                let status = ServerStatus::deserialize(params)?;
                // It says the same again when only its health changes.
                self.times += u64::from(status.quiescent && self.finished != Some(true));
                self.finished = Some(status.quiescent);
                self.trouble = (status.health != "ok").then(|| status.message.unwrap_or_default());
            }
            (Server::RustAnalyzer, "$/progress") => {
                let task = params["token"].as_str().filter(|task| task.starts_with("rust-analyzer/flycheck/"));
                let kind = &params["value"]["kind"];
                if let Some(task) = task.filter(|_| kind == "begin" || kind == "end") {
                    self.rustc_runs.remove(task);
                    if kind == "begin" {
                        if self.rustc_runs.is_empty() {
                            self.rustc_began = Some(SystemTime::now());
                        }
                        self.rustc_runs.insert(task.into());
                    }
                }
            }
            (Server::Clangd | Server::Zls, "$/progress") => {
                let progress = Progress::deserialize(params)?.value;
                self.finished = Some(progress.kind == "end");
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
                    (self.finished, self.trouble) = (Some(true), Some(message.into()));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Whether the server has to load the project once more, because Zig crashed. Says so once for each time.
    pub fn must_start_again(&mut self) -> bool {
        self.finished == Some(true) && mem::take(&mut self.crashed) && self.crashes < TOO_MANY_CRASHES
    }
}

/// The folders with a `build.zig` above a file, starting with the nearest.
fn folders_with_build_file(file: &Path) -> impl Iterator<Item = &Path> {
    file.ancestors().skip(1).filter(|folder| folder.join("build.zig").is_file())
}

/// Whether the project has more than one module. ZLS searches only one that a file belongs to, and not those that import it.
fn has_several_modules(file: &Path) -> bool {
    let mut builds = folders_with_build_file(file).filter_map(|folder| std::fs::read(folder.join("build.zig")).ok());
    builds.any(|text| {
        let text = String::from_utf8_lossy(&text);
        // Each module has its first file. But a function can make several, which shows where one imports another:
        // `.imports = …`, `addImport` or `addAnonymousImport`.
        text.matches("root_source_file").count() > 1 || text.contains(".imports") || text.contains("Import(")
    })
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
fn folder_with_compile_commands(file: &Path) -> Option<&Path> {
    for folder in file.ancestors().skip(1) {
        let places = [folder.join("compile_commands.json"), folder.join("build/compile_commands.json")];
        // Reading a pipe would wait until another program writes to it.
        let mut files = places.iter().filter(|place| place.is_file());
        let Some(text) = files.find_map(|place| std::fs::read(place).ok()) else { continue };
        let Ok(commands) = serde_json::from_slice::<Vec<CompileCommand>>(&text) else { continue };
        if commands.iter().all(|entry| entry.command.is_some() || entry.arguments.is_some()) {
            let mut sources = commands.iter().map(|entry| entry.directory.join(&entry.file));
            return sources.any(|source| source.is_absolute() && source.is_file()).then_some(folder);
        }
    }
    None
}
