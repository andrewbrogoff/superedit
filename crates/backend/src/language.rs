//! Passes on what happens in the editor and on the disk to the language servers, so that they can answer questions about code.
//!
//! Each language server has a [`Server`](server::Server) with a thread of its own, because it can need two seconds to stop, and
//! the others must not wait for that. Python has two of them: ty is asked questions, and Ruff reformats. Both look for
//! problems. What a thread has not taken yet stands in its [`Inbox`]. Putting something there never waits.

mod known_files;
mod server;

use crate::environment::{Chosen, server_of};
use protocol::{Failure, LanguageAsk, Place, Snapshot, ToUi, UncheckedTypes, asked_server, language_servers};
use std::collections::{BTreeMap, BTreeSet};
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

/// How to start a language server. `language_servers` in the crate `protocol` says which files it is for.
struct Tool {
    name: &'static str,
    args: &'static [&'static str],
    /// What to do if it is missing.
    how_to_install: &'static str,
}

impl Tool {
    /// Whether the server reads this file: one of its language, or one that says how the project is built.
    fn reads(&self, path: &str) -> bool {
        const PROJECT_FILES: [&str; 4] = ["compile_commands.json", "compile_flags.txt", ".clangd", "build.zig.zon"];
        // What C and C++ files include can be named in any way. Of those that we do not open as C, these are usual.
        const INCLUDED: [&str; 7] = ["", "inc", "def", "inl", "ipp", "tpp", "tcc"];
        let (path, servers) = (Path::new(path), language_servers(path));
        let ending = path.extension().map_or("".into(), |ending| ending.to_string_lossy());
        servers.contains(&self.name)
            || PROJECT_FILES.iter().any(|name| path.ends_with(name))
            || self.name == "clangd" && INCLUDED.contains(&&*ending)
    }
}

/// The opening note of the crate `lsp` says why the arguments must be these.
const TOOLS: [Tool; 6] = [
    Tool { name: "ty", args: &["server"], how_to_install: "Install it with `uv tool install ty` or `pip install ty`." },
    Tool {
        name: "ruff",
        args: &["server"],
        how_to_install: "Install it with `uv tool install ruff` or `pip install ruff`.",
    },
    Tool {
        name: "tsc",
        args: &["--lsp", "--stdio"],
        how_to_install: "Install TypeScript 7 or newer with `npm install --global typescript`.",
    },
    Tool { name: "rust-analyzer", args: &[], how_to_install: "Install it with `rustup component add rust-analyzer`." },
    Tool {
        name: "clangd",
        args: &["--background-index", "--rename-file-limit=0", "--limit-references=0"],
        how_to_install: "https://clangd.llvm.org/installation says how to install it.",
    },
    Tool {
        name: "zls",
        args: &[],
        how_to_install: "Install the version that belongs to your version of Zig, from https://zigtools.org/zls/install.",
    },
];

/// The language servers of the open folder.
pub struct Language {
    /// One for each of the [`TOOLS`], by its name.
    inboxes: BTreeMap<&'static str, Arc<Inbox>>,
}

impl Language {
    /// Starts a thread for each server. No server runs until a document of its language is open in a trusted folder.
    pub fn start(send: &SyncSender<ToUi>) -> Self {
        let start = |tool: &'static Tool| {
            let inbox = Arc::new(Inbox::default());
            let server = server::Server::new(tool, Arc::clone(&inbox), send.clone());
            thread::spawn(move || server.run());
            (tool.name, inbox)
        };
        Self { inboxes: TOOLS.iter().map(start).collect() }
    }

    /// Another folder is open now, or the same one again. The servers of the old one are stopped.
    pub fn open_folder(&self, path: &Path, trusted: bool, agent: bool, chosen: &Chosen) {
        let chosen = chosen.lock().expect(NEVER_POISONED).clone();
        self.tell_all(|news| {
            news.folder = Some((path.to_owned(), trusted, agent));
            news.chosen = Some(chosen.clone());
            news.restart = false;
        });
    }

    /// The user chose other tools for a language, so its server starts again.
    pub fn chose(&self, language: &str, chosen: &Chosen) {
        if let Some(server) = server_of(language) {
            let chosen = chosen.lock().expect(NEVER_POISONED).clone();
            self.inboxes[server].put(|news| {
                news.chosen = Some(chosen);
                news.restart = true;
            });
        }
    }

    /// Stops this server and starts it again, also if it has ended too often.
    pub fn restart(&self, server: &str) {
        if let Some(inbox) = self.inboxes.get(server) {
            inbox.put(|news| news.restart = true);
        }
    }

    /// Passes on the newest text of an open document.
    pub fn sync(&self, snapshot: &Snapshot) {
        for inbox in self.inboxes_for(&snapshot.path) {
            inbox.put(|news| {
                news.texts.insert(snapshot.path.clone(), snapshot.clone());
            });
        }
    }

    /// The document's tab was closed.
    pub fn close(&self, path: &str) {
        for inbox in self.inboxes_for(path) {
            inbox.put(|news| {
                news.texts.remove(path);
                news.closed.insert(path.to_owned());
            });
        }
    }

    /// Asks about a place in a document. The answer goes to the interface, unless there is no server for this kind of file.
    pub fn ask(&self, id: u64, at: Place, ask: LanguageAsk) -> Result<(), Failure> {
        let no_server = || Failure::Unsupported(format!("superedit has no language server for {}", at.path));
        let server = asked_server(&at.path, &ask).ok_or_else(no_server)?;
        self.inboxes[server].put(|news| news.questions.push((id, at, ask)));
        Ok(())
    }

    /// Nobody waits for the answer to this question any more. Only its server knows it, and the others ignore this.
    pub fn cancel(&self, id: u64) {
        self.tell_all(|news| {
            news.cancelled.insert(id);
        });
    }

    /// Our own save changed this file. The watcher tells it too, but later, and not if the file is outside the open folder.
    pub fn saved(&self, path: &str) {
        for inbox in self.inboxes_for(path) {
            inbox.put(|news| {
                news.saved.insert(path.to_owned());
            });
        }
        self.changed_on_disk(&[path.to_owned()]);
    }

    /// These files and folders are new, changed or gone. A folder stands for everything that was in it.
    /// What is in it now must be named too.
    pub fn changed_on_disk(&self, paths: &[String]) {
        self.tell_all(|news| news.changed.extend(paths.iter().map(PathBuf::from)));
    }

    /// Files changed and nobody knows which, so what the servers know can no longer be trusted.
    pub fn changes_were_lost(&self) {
        self.tell_all(|news| news.changes_were_lost = true);
    }

    /// Stops all servers and ends the threads. Questions that still wait are dropped, because nobody is left to read the answers.
    pub fn stop(&self) {
        self.tell_all(|news| news.is_over = true);
    }

    /// The inboxes of the servers for a file.
    fn inboxes_for(&self, path: &str) -> impl Iterator<Item = &Inbox> {
        language_servers(path).iter().map(|name| &*self.inboxes[name])
    }

    fn tell_all(&self, change: impl Fn(&mut News)) {
        self.inboxes.values().for_each(|inbox| inbox.put(&change));
    }
}

/// What a server's thread has not heard yet. If a server is stuck, this does not grow with every key that is pressed: only the
/// newest text of each document is kept. Questions about an older one get no useful answer anyway.
#[derive(Default, PartialEq)]
struct News {
    /// The folder that was opened, and whether the user trusts it.
    folder: Option<(PathBuf, bool, bool)>,
    /// The choices when that folder opened or its language was chosen again.
    chosen: Option<BTreeMap<String, String>>,
    /// Whether the user wants another server, or chose other tools for the language.
    restart: bool,
    /// Documents that were closed. If one is in `texts` too, it was opened again after that.
    closed: BTreeSet<String>,
    texts: BTreeMap<String, Snapshot>,
    saved: BTreeSet<String>,
    /// What changed on disk. A folder comes before the files in it.
    changed: BTreeSet<PathBuf>,
    changes_were_lost: bool,
    questions: Vec<(u64, Place, LanguageAsk)>,
    /// Questions that nobody waits for any more, by their numbers. They can be among the `questions`, or have been asked before.
    cancelled: BTreeSet<u64>,
    /// Whether the server has answered a question that can change the user's text. Another may have waited for that.
    is_edit_over: bool,
    /// Whether the thread must end.
    is_over: bool,
}

impl News {
    fn environment_changed(&self) -> bool {
        self.folder.is_some() || self.restart
    }
}

/// Holds the [`News`] for one thread.
#[derive(Default)]
struct Inbox {
    news: Mutex<News>,
    arrived: Condvar,
}

impl Inbox {
    fn put(&self, change: impl FnOnce(&mut News)) {
        change(&mut self.news.lock().expect(NEVER_POISONED));
        self.arrived.notify_one();
    }

    /// Whether the thread must end, or another folder was opened, the trust taken away or another server wanted, and the thread has not
    /// taken that news yet. A start that is under way is no longer wanted then.
    fn wants_another_start(&self) -> bool {
        let news = self.news.lock().expect(NEVER_POISONED);
        news.is_over || news.environment_changed()
    }

    /// Waits until there is news, and takes all of it. Returns `None` once the thread must end.
    fn take(&self) -> Option<News> {
        let news = self.news.lock().expect(NEVER_POISONED);
        let mut news = self.arrived.wait_while(news, |news| *news == News::default()).expect(NEVER_POISONED);
        Some(mem::take(&mut *news)).filter(|news| !news.is_over)
    }
}

/// A lock is poisoned when a thread panics while holding it.
pub const NEVER_POISONED: &str = "no code panics while holding this lock";

/// Where a new jsconfig.json covers this JavaScript file, or the project file that leaves it out. `None` if neither helps.
/// The nearest project file wins for everything below it. So a new one stands beside the one that is there and never below it,
/// where it would take files away from it. TypeScript reads a tsconfig.json first if both are in one folder.
pub(crate) fn javascript_project(folder: &Path, file: &str) -> Option<UncheckedTypes> {
    let file = Path::new(file);
    if protocol::is_in_package(protocol::tree_path(folder, file).ok()?) {
        return None;
    }
    let has = |parent: &Path, name| parent.join(name).symlink_metadata().is_ok();
    let parents = || file.ancestors().skip(1);
    let text = |path: PathBuf| path.into_os_string().into_string().ok();
    let existing = |parent: &&Path| has(parent, "jsconfig.json") || has(parent, "tsconfig.json");
    let project = match parents().find(existing) {
        Some(parent) if has(parent, "jsconfig.json") => {
            return text(parent.join("jsconfig.json")).map(UncheckedTypes::Excluded);
        }
        Some(parent) if !parent.starts_with(folder) => {
            return text(parent.join("tsconfig.json")).map(UncheckedTypes::Excluded);
        }
        Some(parent) => parent,
        None => parents()
            .take_while(|parent| *parent != folder)
            .find(|parent| has(parent, "package.json"))
            .unwrap_or(folder),
    };
    // TypeScript passes over hidden names and minified files by itself, and `JSCONFIG` leaves out the two folders.
    // Some disks do not tell `Build` from `build`.
    let is_left_out = |name: &str| name.starts_with('.') || ["dist", "build"].contains(&&*name.to_ascii_lowercase());
    let covers =
        file.strip_prefix(project).ok()?.iter().all(|name| name.to_str().is_some_and(|name| !is_left_out(name)));
    // Of files that differ only in these endings, it takes the first.
    let winners: &[&str] = match file.extension()?.to_str()? {
        "js" => &["ts", "tsx"],
        "jsx" => &["ts", "tsx", "js"],
        "mjs" => &["mts", "d.mts"],
        "cjs" => &["cts", "d.cts"],
        _ => &[],
    };
    let loses = winners.iter().any(|ending| file.with_extension(ending).is_file());
    (covers && !loses && !file.to_str()?.ends_with(".min.js"))
        .then(|| text(project.join("jsconfig.json")).map(UncheckedTypes::Create))?
}
