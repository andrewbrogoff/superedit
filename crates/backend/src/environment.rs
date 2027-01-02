//! Knows the tools of a project: which Python runs its files, which Rust builds them and whether Zig and ZLS agree.
//!
//! Language servers, the debugger, the tests and the terminal all ask here, each time just before they start something, so they agree with
//! each other, and a new environment counts from the next start on. What the user chose for a language comes before what is found, and
//! [`offers`] says what there is to choose.
//! Nobody may ask before the user trusts the folder. See `Dispatcher` in `lib.rs`.

mod rust;
mod zig;

pub use rust::{listed_toolchain, toolchain};
pub use zig::minimum_zig_version;

use crate::files::read_start;
use process_wrap::std::CommandWrap;
use protocol::{Event, Failure, Offer, Response, ToolCommand, Variables, chosen_path};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{env, fs, iter, thread};

/// What the user chose for the open folder, by language: `Python`, `Rust` or `Zig`.
pub type Chosen = Arc<Mutex<BTreeMap<String, String>>>;

pub fn choice(chosen: &Chosen, language: &str) -> Option<String> {
    chosen.lock().expect("no code panics while holding this lock").get(language).cloned()
}

/// The language server that is started with the tools of a language.
pub fn server_of(language: &str) -> Option<&'static str> {
    [("Python", "ty"), ("Rust", "rust-analyzer"), ("Zig", "zls")]
        .iter()
        .find(|(name, _)| *name == language)
        .map(|pair| pair.1)
}

/// What the programs of a project are started with. Nothing is set if they get what superedit itself was started with.
#[derive(Default, PartialEq)]
pub struct Environment {
    /// The program that runs the project's files.
    pub interpreter: Option<String>,
    pub variables: Variables,
    /// Settings sent to a language server in its first message.
    pub options: Option<serde_json::Value>,
    /// What the environment says about itself. If it is made again in the same place, for another version, only this is different.
    settings: Vec<u8>,
    /// The real folders of its libraries, without links. ty looks for them only when it starts, and a link can lead elsewhere later.
    libraries: BTreeSet<PathBuf>,
}

/// The name of the user's own Python. On Windows, `python3` can be a program that only opens the shop. Elsewhere, `python` can be missing or
/// very old.
pub const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// Only a start asks outside programs. The watcher can report thousands of unrelated changes during one build.
pub fn for_server(
    name: &str,
    folder: &Path,
    command: &ToolCommand,
    chosen: &Chosen,
    cancelled: &dyn Fn() -> bool,
    tell: &dyn Fn(Event),
) -> Result<(Environment, Option<String>), Failure> {
    let check = Check { folder, cancelled, tell, toolchain: None };
    match name {
        "ty" => Ok((asked_python(&check, chosen)?, None)),
        "rust-analyzer" => rust::rust(command, &Check { toolchain: choice(chosen, "Rust").as_deref(), ..check }),
        "zls" => zig::zig(command, choice(chosen, "Zig").as_deref(), &check),
        _ => Ok((Environment::default(), None)),
    }
}

/// Says which tools a language uses in the folder now, and what the user can choose instead.
pub fn offers(
    language: &str,
    folder: &Path,
    chosen: &Chosen,
    cancelled: &dyn Fn() -> bool,
    tell: &dyn Fn(Event),
) -> Result<Response, Failure> {
    let choice = choice(chosen, language);
    let check = Check { folder, cancelled, tell, toolchain: None };
    let (rule, used, found) = match language {
        "Python" => python_offers(&check, chosen),
        "Rust" => rust::offers(&Check { toolchain: choice.as_deref(), ..check }),
        "Zig" => zig::offers(&check, choice.as_deref()),
        _ => return Err(Failure::Unsupported(format!("superedit chooses no tools for {language}"))),
    };
    if cancelled() {
        // The folder is no longer the open one. A check that is stopped while it runs looks like one that failed.
        return Err(Failure::Stale);
    }
    let used = match used {
        Ok(name) => Ok(name),
        // The way out is this very box.
        Err(Failure::Failed(reason) | Failure::Unsupported(reason)) => Err(reason.trim_end_matches(WAY_OUT).to_owned()),
        Err(other) => return Err(other),
    };
    let automatic = Offer { choice: None, name: "Automatic".into(), detail: String::new(), about: rule.into() };
    let mut offers: Vec<_> = iter::once(automatic).chain(found).collect();
    let is_current = |offer: &Offer| offer.choice == choice;
    if let Some(typed) = choice.as_deref().filter(|_| !offers.iter().any(is_current)) {
        // Mostly a path. Its end says enough in the list, where the whole of it has no room.
        let (name, about) = (name_of(Path::new(typed)), format!("{typed} · you chose it for this folder"));
        offers.push(Offer { choice: choice.clone(), name, detail: String::new(), about });
    }
    if let Err(reason) = &used {
        offers.iter_mut().filter(|offer| is_current(offer)).for_each(|current| current.about = reason.clone());
    }
    Ok(Response::Environment { used, offers })
}

const WAY_OUT: &str =
    "\nYou chose this for the open folder. To choose again, click the name of the language in the bar on top.";

/// What the user chose is never replaced by something else. They hear why it cannot be used, and where to choose again.
fn with_way_out(failure: Failure) -> Failure {
    let Failure::Failed(reason) = failure else { return failure };
    Failure::Failed(reason + WAY_OUT)
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// What the user's shell gets in this folder, with the Python and the Zig that they chose for it: the variables, the folders that they put
/// first on PATH, and why a tool that cannot be used is not among them. Nothing here can refuse a terminal, because the
/// user may need this very one to repair what is broken. The Rust of the project is left to rustup, which looks at its pin each time. A
/// toolchain named here, also the one that the user chose for this folder, would count more, also after a change of the pin and in the
/// next project the user goes to.
pub fn for_terminal(folder: &Path, chosen: &Chosen) -> (Variables, Option<OsString>, Option<String>) {
    let python = python(folder, choice(chosen, "Python").as_deref());
    let mut warnings = Vec::new();
    if let Err(Failure::Failed(reason)) = &python {
        warnings.push(format!("The terminal does not use the project's Python. {reason}"));
    }
    let mut variables = python.unwrap_or_default().variables;
    let inherited = env::var_os("PATH");
    let path = variables.iter().position(|(name, _)| *name == "PATH").map(|at| variables.remove(at).1);
    let mut folders: Vec<_> = path.as_ref().or(inherited.as_ref()).into_iter().flat_map(env::split_paths).collect();
    let mut first = folders.len() - inherited.iter().flat_map(env::split_paths).count();
    match zig::for_terminal(choice(chosen, "Zig").as_deref(), folder, &folders[..first]) {
        Ok(Some(zig)) => {
            folders.retain(|path| path != &zig);
            folders.insert(first, zig);
            first += 1;
        }
        Err(Failure::Failed(reason) | Failure::Unsupported(reason)) => {
            warnings.push(format!("The terminal cannot use the selected Zig. {reason}"));
        }
        _ => {}
    }
    let first = env::join_paths(&folders[..first]).ok().filter(|first| !first.is_empty());
    if first.is_some() {
        variables.extend(env::join_paths(folders).ok().map(|path| ("PATH", path)));
    }
    (variables, first, (!warnings.is_empty()).then(|| warnings.join("\n")))
}

impl Environment {
    /// Whether a server needs to start again with different settings.
    pub fn changed(&self, name: &str, folder: &Path, files: &BTreeSet<PathBuf>, chosen: &Chosen) -> bool {
        let changed = |file: &str| files.contains(&folder.join(file));
        match name {
            "ty" => python(folder, choice(chosen, "Python").as_deref()).as_ref() != Ok(self),
            "rust-analyzer" => changed("rust-toolchain") || changed("rust-toolchain.toml"),
            "zls" => changed("build.zig.zon"),
            _ => false,
        }
    }
}

struct Check<'a> {
    folder: &'a Path,
    cancelled: &'a dyn Fn() -> bool,
    tell: &'a dyn Fn(Event),
    /// The Rust that the user chose. rustup then answers for that one, and not for the folder.
    toolchain: Option<&'a str>,
}

/// On a slow computer, Node can take more than three seconds for its first answer. Without one, tests run without a list of them.
const LIMIT: Duration = Duration::from_secs(10);

impl Check<'_> {
    /// A wrapper may hang, flood either pipe or leave one open in another process.
    fn run(&self, tool: &ToolCommand, args: &[&str]) -> Result<String, Failure> {
        self.run_with_limit(tool, args, 8192)
    }

    fn run_with_limit(&self, tool: &ToolCommand, args: &[&str], limit: usize) -> Result<String, Failure> {
        let failed = |error: io::Error| Failure::Failed(format!("Cannot check {}: {error}", tool.program));
        let mut command = Command::new(&tool.program);
        command
            .args(&tool.args)
            .args(args)
            .current_dir(self.folder)
            .env("RUSTUP_AUTO_INSTALL", "0")
            .envs(self.toolchain.map(|toolchain| ("RUSTUP_TOOLCHAIN", toolchain)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut command = CommandWrap::from(command);
        #[cfg(unix)]
        command.wrap(process_wrap::std::ProcessGroup::leader());
        #[cfg(windows)]
        command.wrap(process_wrap::std::JobObject);
        if (self.cancelled)() {
            return Err(Failure::Stale);
        }
        let mut child = command.spawn().map_err(failed)?;
        let group = child.id();
        (self.tell)(Event::GroupStarted { group });
        let too_long = Arc::new(AtomicBool::new(false));
        let output = read_pipe(child.stdout().take().expect("stdout was piped"), too_long.clone(), limit);
        let errors = read_pipe(child.stderr().take().expect("stderr was piped"), too_long.clone(), 8192);
        let start = Instant::now();
        let result = loop {
            let finished = output.is_finished() && errors.is_finished();
            if too_long.load(Relaxed) || (self.cancelled)() || start.elapsed() >= LIMIT {
                let _ = child.start_kill();
                let _ = child.inner_mut().wait();
                let reason = if too_long.load(Relaxed) { "the answer is too long" } else { "did not answer in time" };
                break Err(io::Error::other(reason));
            }
            if finished && let Ok(Some(status)) = child.inner_mut().try_wait() {
                let reader = if status.success() { output } else { errors };
                break reader.join().expect("reading a pipe cannot panic").map(|text| (status, text));
            }
            thread::sleep(Duration::from_millis(5));
        };
        (self.tell)(Event::GroupEnded { group });
        let (status, text) = result.map_err(failed)?;
        let text = text.trim_end();
        if text.is_empty() {
            return Err(Failure::Failed(format!("{} gave no answer.", tool.program)));
        }
        if !status.success() {
            return Err(Failure::Failed(format!("{}: {text}", tool.program)));
        }
        Ok(text.into())
    }

    /// What a program says its version is, after the name that it puts before it. A file that is something else says none, so
    /// nobody takes it for the program.
    fn version(&self, tool: &ToolCommand, option: &str, name: &str) -> Result<String, Failure> {
        let answer = self.run(tool, &[option])?;
        tool_version(&answer, name).map(String::from).ok_or_else(|| {
            let said = answer.lines().next().unwrap_or_default();
            Failure::Failed(format!("{} gave no version when asked: {said}", tool.program))
        })
    }
}

/// TypeScript itself resolves inherited configurations, comments and trailing commas.
/// Its answer also lists the files, so the limit for a version string is too small.
pub fn javascript_options(
    folder: &Path,
    config: &str,
    cancelled: &dyn Fn() -> bool,
    tell: &dyn Fn(Event),
) -> Option<(bool, bool)> {
    let mut tool = crate::tools::find_tool("tsc", &["--lsp", "--stdio"]).ok()?;
    tool.args.truncate(tool.args.iter().position(|s| s == "--lsp")?);
    let check = Check { folder, cancelled, tell, toolchain: None };
    let text = check.run_with_limit(&tool, &["--showConfig", "--project", config], text::MAX_BYTES).ok()?;
    let settings = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    let options = settings.get("compilerOptions")?;
    Some((options["checkJs"] == true, options["noCheck"] == true))
}

/// Node 21 began expanding file patterns before the reporter had all the fields we need.
pub fn node_reporter(
    folder: &Path,
    node: &ToolCommand,
    selecting: bool,
    cancelled: &dyn Fn() -> bool,
    tell: &dyn Fn(Event),
) -> (Option<&'static str>, bool) {
    // Node needs one destination per reporter, including any from a config file.
    let custom = |options: &str| {
        let flags = options.replace('_', "-");
        flags.contains("--test-reporter") || flags.contains("-config-file") || flags.contains("--env-file")
    };
    let custom = node.args.iter().any(|arg| custom(arg)) || custom(&env::var("NODE_OPTIONS").unwrap_or_default());
    if custom && !selecting {
        return (None, false);
    }
    let check = Check { folder, cancelled, tell, toolchain: None };
    let Some(version) = check.version(node, "--version", "v").ok().and_then(|s| semver::Version::parse(&s).ok()) else {
        return (None, true);
    };
    let reporter = match (version.major, version.minor) {
        _ if custom => None,
        (22, 15..) => Some("tap"),
        (23, 9..) | (24.., _) => Some("spec"),
        _ => None,
    };
    (reporter, version.major >= 21)
}

/// Refuses a Node that cannot leave out types, which it would only call an unknown ending. Newer ones do that by themselves and some older
/// ones with an option, so Node itself is asked. If it gives no clear answer, it may try.
pub fn node_runs_typescript(
    folder: &Path,
    node: &ToolCommand,
    cancelled: &dyn Fn() -> bool,
    tell: &dyn Fn(Event),
) -> Result<(), Failure> {
    let check = Check { folder, cancelled, tell, toolchain: None };
    let answer = check.run(node, &["--print", "process.version + ' ' + process.features.typescript"]);
    match answer.as_deref().unwrap_or_default().split_once(' ') {
        Some((version, "false" | "undefined")) => Err(Failure::Failed(format!(
            "Node {version} cannot run TypeScript. Install Node 22.18, 23.6 or newer, which can"
        ))),
        _ => Ok(()),
    }
}

/// The first word after the exact prefix must start with an ASCII digit. Python can add a distribution name after it.
pub fn tool_version<'a>(answer: &'a str, prefix: &str) -> Option<&'a str> {
    let word = answer.strip_prefix(prefix)?.split_whitespace().next()?;
    word.starts_with(|first: char| first.is_ascii_digit()).then_some(word)
}

/// The Python for those who may ask it. A file that the user chose has to say that it is a Python, or `activate` beside it would do
/// as well. Debugging and pytest use the chosen Python directly and report any error at startup.
fn asked_python(check: &Check<'_>, chosen: &Chosen) -> Result<Environment, Failure> {
    let selected = choice(chosen, "Python");
    let environment = python(check.folder, selected.as_deref())?;
    let named = selected.map(|choice| chosen_path(&choice, check.folder).to_string_lossy().into_owned());
    if let Some(program) = named.filter(|named| environment.interpreter.as_ref() == Some(named)) {
        check.version(&ToolCommand { program, args: Vec::new() }, "--version", "Python ").map_err(with_way_out)?;
    }
    Ok(environment)
}

fn read_pipe(
    pipe: impl Read + Send + 'static,
    too_long: Arc<AtomicBool>,
    limit: usize,
) -> thread::JoinHandle<io::Result<String>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.take(limit as u64).read_to_end(&mut bytes)?;
        if bytes.len() == limit {
            too_long.store(true, Relaxed);
        }
        String::from_utf8(bytes).map_err(io::Error::other)
    })
}

/// Finds the Python that has the libraries of the project: the one of the environment that the user chose, or else of the one in
/// which superedit was started, or else of `.venv` in the open folder. Without any, it is the user's own.
///
/// Another Python would not do if this one is broken: the program would only fail later, for a reason that is hard to see. It is not
/// started to find out, because a slow one would hold up the user's `Stop`.
pub fn python(folder: &Path, choice: Option<&str>) -> Result<Environment, Failure> {
    if let Some(choice) = choice {
        let typed = &*chosen_path(choice, folder);
        let is_environment = |place: &&Path| place.join("pyvenv.cfg").is_file() || place.join("conda-meta").is_dir();
        // `which python` names the Python of an environment: two folders further in, or with conda on Windows in its own folder.
        // Then that very program runs.
        let is_file = typed.is_file();
        let place = typed.ancestors().skip(is_file.into()).take(1 + usize::from(is_file)).find(is_environment);
        let place = place.ok_or_else(|| {
            let what =
                if typed.exists() { "is neither a Python environment nor the Python of one" } else { "is not there" };
            Failure::Failed(format!("{} {what}.", typed.display()))
        });
        let mut environment = place.and_then(|place| python_at(place.to_owned())).map_err(with_way_out)?;
        if is_file {
            environment.interpreter = Some(typed.to_string_lossy().into_owned());
        }
        return Ok(environment);
    }
    let [active, local] = python_places(folder);
    if let Some(gone) = active.as_ref().filter(|path| !path.exists()) {
        return Err(Failure::Failed(format!(
            "superedit was started with VIRTUAL_ENV, which names the Python environment {}. That is gone. \
             Start superedit again without it.",
            gone.display()
        )));
    }
    active.or(local).map_or(Ok(Environment::default()), python_at)
}

/// Where a Python environment is looked for if the user chose none: where `VIRTUAL_ENV` pointed when superedit was started, and then
/// `.venv` in the open folder, unless that is the same.
fn python_places(folder: &Path) -> [Option<PathBuf>; 2] {
    let active = env::var_os("VIRTUAL_ENV").map(PathBuf::from).filter(|path| path.is_absolute());
    // A link that leads nowhere is there too. A file is not an environment.
    let is_there = |path: &PathBuf| path.symlink_metadata().is_ok() && !path.is_file() && Some(path) != active.as_ref();
    let local = Some(folder.join(".venv")).filter(is_there);
    [active, local]
}

fn python_offers(check: &Check<'_>, chosen: &Chosen) -> (&'static str, Result<String, Failure>, Vec<Offer>) {
    let rule = "The environment that VIRTUAL_ENV named when superedit was started, or else .venv in the open folder, \
                or else your own Python.";
    let reasons = ["VIRTUAL_ENV named it when superedit was started", "in the open folder"];
    let offer = |(place, reason): (PathBuf, &str)| {
        let settings = read_start(&place.join("pyvenv.cfg")).unwrap_or_default();
        let settings = String::from_utf8_lossy(&settings);
        // `venv` writes the first, uv and virtualenv the second.
        let version = setting(&settings, "version").or(setting(&settings, "version_info")).unwrap_or_default();
        let path = place.to_string_lossy();
        Offer {
            choice: Some(path.to_string()),
            name: name_of(&place),
            detail: version.into(),
            about: format!("{path} · {reason}"),
        }
    };
    let places = python_places(check.folder).into_iter().zip(reasons);
    let found = places.filter_map(|(place, reason)| Some((place?, reason))).map(offer).collect();
    let used = asked_python(check, chosen).map(|environment| match environment.variables.first() {
        // The first variable names the environment.
        Some((_, place)) => name_of(Path::new(place)),
        // ty and the debugger each find a Python of their own then, so no version would be true for both.
        None => "no environment".into(),
    });
    (rule, used, found)
}

/// A file in an environment that superedit still makes. If the computer goes off meanwhile, it stays. Without it, the half of an
/// environment would look whole.
pub const UNFINISHED: &str = "superedit-unfinished";

fn python_at(place: PathBuf) -> Result<Environment, Failure> {
    // conda has no pyvenv.cfg, and ty refuses a VIRTUAL_ENV without one.
    let is_from_conda = place.join("conda-meta").is_dir();
    let variable = if is_from_conda { "CONDA_PREFIX" } else { "VIRTUAL_ENV" };
    // Python is in the first one. With conda on Windows, the libraries need programs from the second.
    let programs: &[&str] = match (cfg!(windows), is_from_conda) {
        (false, _) => &["bin"],
        (true, false) => &["Scripts"],
        (true, true) => &["", "Library\\bin", "Scripts"],
    };
    let programs: Vec<_> = programs.iter().map(|name| place.join(name)).collect();
    // Mostly a link, which must stay one: Python finds the libraries by the place where it was started.
    let python = programs[0].join(if cfg!(windows) { "python.exe" } else { "python" });
    let read = || read_start(&place.join("pyvenv.cfg")).ok().filter(|settings| has_home(settings));
    let settings = if is_from_conda { Some(Vec::new()) } else { read() };
    let is_whole = python.is_file() && !place.join(UNFINISHED).exists();
    let settings = settings.filter(|_| is_whole).ok_or_else(|| {
        Failure::Failed(format!(
            "The Python environment {} is broken: a part of it is missing, or the Python that it was made from. \
             Delete it, and make it again if you need it.",
            place.display()
        ))
    })?;

    // A folder with a `:` in its name cannot be on PATH. Its Python works all the same.
    let path = path_with(programs);
    let interpreter = Some(python.to_string_lossy().into_owned());
    let libraries = libraries(&place);
    let mut variables: Variables =
        [(variable, place.into())].into_iter().chain(path.map(|path| ("PATH", path))).collect();
    if is_from_conda && env::var_os("VIRTUAL_ENV").is_some() {
        variables.push(("VIRTUAL_ENV", OsString::new())); // An empty one counts as none. ty would look only there otherwise.
    }
    Ok(Environment { interpreter, variables, settings, libraries, options: None })
}

fn path_with(programs: Vec<PathBuf>) -> Option<OsString> {
    let inherited = env::var_os("PATH");
    env::join_paths(programs.into_iter().chain(inherited.iter().flat_map(env::split_paths))).ok()
}

/// The libraries are in `Lib/site-packages` on Windows, and elsewhere in a folder like `lib/python3.14/site-packages`.
pub fn libraries(place: &Path) -> BTreeSet<PathBuf> {
    let folders = if cfg!(windows) {
        vec![place.join("Lib")]
    } else {
        fs::read_dir(place.join("lib")).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
    };
    folders.iter().filter_map(|folder| folder.join("site-packages").canonicalize().ok()).collect()
}

/// Whether an environment names the Python that it was made from, and that may still be there. On Windows the environment has
/// a small program instead of a link, and that stays when the Python that it starts is gone.
fn has_home(settings: &[u8]) -> bool {
    home_of(&String::from_utf8_lossy(settings)).is_some_and(|home| !matches!(Path::new(home).try_exists(), Ok(false)))
}

/// Reads out of a `pyvenv.cfg` where the Python is that the environment was made from. The line is `home = /usr/bin`.
pub fn home_of(settings: &str) -> Option<&str> {
    setting(settings, "home")
}

fn setting<'a>(settings: &'a str, wanted: &str) -> Option<&'a str> {
    let mut lines = settings.lines().filter_map(|line| line.split_once('='));
    lines.find(|(name, _)| name.trim() == wanted).map(|(_, value)| value.trim())
}
