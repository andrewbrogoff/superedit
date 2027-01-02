//! Every message between the interface and the backend.
//!
//! Start at [`ToBackend`] and [`ToUi`]; everything else is a part of one of them.
//! The types are grouped by feature: files, language servers, Git, the debugger, then the local history.

use crate::Stamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use text::{Match, Point, Query};

/// A search ends at this many lines.
pub const MOST_FOUND_LINES: usize = 10_000;
/// It also ends at this many bytes of lines and paths, 4 MiB, if that comes first.
pub const MOST_FOUND_BYTES: usize = 4_194_304;

/// A message from the interface to the backend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToBackend {
    /// The current text of an open document. The backend keeps the newest one for its language server.
    Sync(Snapshot),
    /// The document's tab was closed.
    Close {
        /// The document's path.
        path: String,
    },
    /// A command for a terminal on this connection.
    Terminal {
        /// The number of the request that started it.
        id: u64,
        /// What to do with it.
        action: TerminalAction,
    },
    /// Something to do. The backend answers each request exactly once.
    Request {
        /// Chosen by the interface, and returned with the answer.
        id: u64,
        /// What to do.
        body: Request,
    },
    /// The user does not wait any more for the answer to a [`Request::Language`]. It still comes, mostly as [`Failure::Stale`].
    Cancel {
        /// The number of the request.
        id: u64,
    },
}

/// A command that needs no answer of its own. One that makes no sense, such as a size of zero, ends its terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminalAction {
    /// The interface can now clean up if the backend dies. Until then only `Stop` and `Resize` count.
    Registered,
    /// One key or one paste. The program gets this and each `Answer` in the order in which they were sent.
    /// Nobody takes any before `TerminalStarted` or after the end of the shell.
    /// At most [`MOST_TERMINAL_INPUT`] bytes, or it may not even fit into a message.
    Input(Vec<u8>),
    /// What the terminal itself says when a program asks, such as where the cursor is. The user did nothing, so this is not their first
    /// key, and nobody hears about it if it does not fit.
    Answer(Vec<u8>),
    /// The window shows this many cells now. The shell gets the newest size even if it was still starting.
    Resize(TerminalSize),
    /// The interface has worked through its output up to here. Without this, the output soon pauses, and with it the program.
    Parsed {
        /// How many bytes of output that is, counted from the start of the terminal.
        through: u64,
    },
    /// Cancel a start or end the whole session. What its programs still print is thrown away.
    Stop,
}

/// How much input may wait for a program that does not read, in bytes. More is refused, and never cut.
pub const MOST_TERMINAL_INPUT: usize = 1_048_576;

/// How large a terminal is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
    /// Cells in a row.
    pub columns: u16,
    /// Rows on the screen.
    pub rows: u16,
    /// The width of a cell in pixels, for programs that draw pictures.
    pub cell_width: u16,
    /// The height of a cell in pixels.
    pub cell_height: u16,
}

/// A message from the backend to the interface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToUi {
    /// The answer to one request.
    Response {
        /// The `id` of the request.
        id: u64,
        /// The answer, or why there is none.
        result: Result<Response, Failure>,
    },
    /// Something that happened without being asked for.
    Event(Event),
}

/// The full text of one document at one moment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The document's path.
    pub path: String,
    /// Rises with every edit, so an answer about older text can be recognised. In a save it only names the text, and Undo can bring an
    /// earlier name back.
    pub version: u64,
    /// The whole text.
    pub text: String,
}

/// Something the interface asks the backend to do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    /// Work on this folder from now on. Answered with `Done`.
    OpenFolder {
        /// The folder's path.
        path: String,
        /// Whether the user trusts it. Until they do, no tool that could run the folder's code is started.
        trusted: bool,
        /// The tools that the user chose for it, each with its language, as in [`Request::ChooseEnvironment`].
        chosen: Vec<(String, String)>,
        /// superedit's state folder, to record the local history in there if the user trusts the folder. `None` if nothing is to be
        /// recorded, which is for windows only: a backend that works for an AI agent must not do it.
        history: Option<String>,
    },
    /// Open a trusted folder for an agent. No history and no guesses about which text a report belongs to.
    OpenAgentFolder {
        /// The real folder.
        path: String,
        /// The same choices as in the window.
        chosen: Vec<(String, String)>,
    },
    /// Read a saved source for an agent, after checking the path and the working copy.
    ReadSource {
        /// The full path.
        path: String,
    },
    /// Create a file or folder and missing folders above it. Never replace anything.
    Create {
        /// The new path.
        path: String,
        /// Make a folder instead of an empty file.
        folder: bool,
    },
    /// Make a new jsconfig.json after the user confirmed its place in a trusted folder.
    CheckJavaScript {
        /// The JavaScript file in front.
        file: String,
        /// The exact destination the user agreed to.
        path: String,
    },
    /// Rename a file or folder. Never replace anything or repeat after a disconnect.
    Move {
        /// The old path.
        from: String,
        /// The new path.
        to: String,
        /// Files open or opening below the source, whose links must not redirect a later save.
        open: Vec<String>,
    },
    /// Move a file or folder to the trash of the system. Never delete it, and never repeat this after a disconnect.
    Trash {
        /// The path of what goes. Of a link, it is only the link.
        path: String,
        /// What was there when the user was asked. If it is something else by now, it stays.
        identity: String,
    },
    /// Ask what is at a path: before a question about it, and after an interrupted move to the trash. Earlier saves come first.
    Identity {
        /// The path of a file or folder. Of a link, it is the link itself.
        path: String,
    },
    /// After an interrupted rename, answer with `Identity` only if the new name is listed and the old one is gone.
    CheckMove {
        /// The old path.
        from: String,
        /// The proposed new path.
        to: String,
    },
    /// List one folder. Answered with `Entries`.
    ReadDir {
        /// The folder's path.
        path: String,
    },
    /// Ask which names in one folder `ListFiles` leaves out. Answered with `Ignored`, which can take longer than the list.
    Ignored {
        /// The path of the open folder, where `ListFiles` begins.
        root: String,
        /// The path of that folder or of one below it.
        path: String,
    },
    /// Ask how the `.editorconfig` files around a file want it to be indented. Answered with `Indentation`.
    Indentation {
        /// The file's path. It need not exist.
        path: String,
    },
    /// Find all files in a folder and the folders below it, except those that Git ignores. They come in some [`Event::Paths`], and then
    /// it is answered with `Paths`. The next request of this kind ends it, and then the answer is `Stale`.
    ListFiles {
        /// The folder's path.
        path: String,
    },
    /// Search the text of the files that [`Request::ListFiles`] would find, in their order. The lines come in some [`Event::Found`], and
    /// then it is answered with `Searched`. The next request of this kind ends it, and then the answer is `Stale`.
    Search {
        /// The folder's path.
        path: String,
        /// What to look for. Without a text, nothing is searched.
        query: Query,
        /// Which paths count, such as `*.rs, crates/ui, !target`. Empty for all of them.
        only: String,
        /// Files that the interface searches itself, because it holds other text than the disk: their paths from the folder on, with
        /// `/`. Each one that would be searched comes in its turn without lines.
        unsaved: Vec<String>,
    },
    /// Read one file. Answered with `File`, or with `Start` if it is too large to be a document.
    ReadFile {
        /// The file's path.
        path: String,
    },
    /// Write a document to disk. Answered with `Saved`. Sending the same save twice is harmless.
    Save {
        /// The text to write, and where.
        snapshot: Snapshot,
        /// The stamp the file must still have, so that another program's work is not overwritten. `None` if it must not exist yet.
        expected: Option<Stamp>,
    },
    /// Ask a language server about a place in a document, the [`asked_server`](crate::asked_server).
    Language {
        /// The place asked about.
        at: Place,
        /// The question.
        ask: LanguageAsk,
    },
    /// Stop a language server and start it again, also one that has ended too often. Answered with `Done` at once. What becomes of it is
    /// told by [`Event::Tool`].
    RestartTool {
        /// The server's name, one of the [`language_servers`](crate::language_servers).
        name: String,
    },
    /// Do something with Git.
    Git(GitRequest),
    /// Make a folder with the first files of a project, which nothing has to trust yet. Answered with `ProjectCreated`. What was made before
    /// a failure stays. Never repeat this after a disconnect.
    CreateProject {
        /// The path of the new folder. If anything is there, it fails.
        path: String,
        /// What goes into it.
        kind: ProjectKind,
        /// Whether to make the folder around it too, if that is missing.
        parent: bool,
        /// Whether to make a Git repository of it.
        repository: bool,
        /// Whether it gets a Python environment in `.venv`. With pytest, something is downloaded.
        environment: NewEnvironment,
    },
    /// Copy a repository from a server into a new folder, which nothing has to trust yet. Answered with `Cloned`. If that fails or is
    /// stopped, nothing of it stays. Never repeat this after a disconnect.
    Clone {
        /// One that [`clone_address`](crate::clone_address) takes.
        address: String,
        /// The path of the new folder.
        path: String,
        /// Whether to make the folder around it too, if that is missing.
        parent: bool,
        /// The folder of an earlier `Cloned` that only has to be moved to this path. Then nothing is copied.
        finished: Option<String>,
    },
    /// Stop the last [`GitRequest::Commit`], [`GitRequest::Switch`], `CreateProject` or `Clone`, which can wait for a hook that hangs or for the
    /// network. Answered with `Done`, also if that is over already. It gets its own answer after a few seconds at most. A program that a hook has set free,
    /// such as with `setsid`, goes on.
    StopGit,
    /// The same for the last [`GitRequest::Fetch`], [`GitRequest::FastForward`] or [`GitRequest::Push`].
    StopRemote,
    /// Start the user's shell in the open folder. Answered with `TerminalStarted`. The number of this request names the terminal from
    /// now on. Another `OpenFolder` ends it, also while it starts.
    StartTerminal {
        /// How large it is at first.
        size: TerminalSize,
    },
    /// Which programs would closing these terminals end?
    Running {
        /// The start request numbers.
        terminals: Vec<u64>,
    },
    /// Do something with the debugger.
    Debug(DebugRequest),
    /// Which tools does a language use in the open folder, and which others are there? Answered with `Environment`.
    Environment {
        /// `Python`, `Rust` or `Zig`.
        language: String,
    },
    /// Use other tools for a language from now on. Its language server starts again with them, and so does the next program that is
    /// debugged. Answered with `Done`. Whether they can be used shows in the next answer to [`Request::Environment`].
    ChooseEnvironment {
        /// The language.
        language: String,
        /// An [`Offer::choice`], or what the user typed. `None` lets superedit find the tools again.
        choice: Option<String>,
    },
    /// Look into the local history of the open folder. `Unsupported` if none is recorded.
    History(HistoryRequest),
    /// Write a file as Git has it staged, or else as in the last commit: all its changes that are not staged go. A file that is gone
    /// comes back. `Unsupported` for what this cannot do, such as a conflict or a file that Git does not follow.
    UndoFile {
        /// The file's path.
        path: String,
        /// What the user has agreed to lose. If it is another one by now, this is `Stale` and nothing happens. Answered with `Done`.
        /// With `None` nothing happens either, and the answer is `ToUndo`.
        seen: Option<FileState>,
    },
}

/// What a new project starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProjectKind {
    /// No files.
    Empty,
    /// A program and a test for pytest.
    Python,
    /// A program and a test for Node, with types checked.
    JavaScript,
    /// A package for Cargo with a test.
    Rust,
}

impl ProjectKind {
    /// The file to begin with, from the project's folder on.
    pub fn main_file(self) -> Option<&'static str> {
        match self {
            Self::Empty => None,
            Self::Python => Some("main.py"),
            Self::JavaScript => Some("main.js"),
            Self::Rust => Some("src/main.rs"),
        }
    }
}

/// Which Python environment a new project gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NewEnvironment {
    /// None.
    No,
    /// One with nothing but pip.
    Empty,
    /// One with pytest, which is downloaded.
    WithPytest,
}

/// The successful answer to a [`Request`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    /// It worked, and there is nothing to report.
    Done,
    /// The volume, the file number and, except on Windows, the time it was made. Name and contents play no part. `None` if its folder is there and has
    /// nothing of this name.
    Identity(Option<String>),
    /// What a folder contains.
    Entries(Vec<Entry>),
    /// The names that Git ignores there, and what tools keep for themselves, such as `.git`. It does not say whether the folder itself is ignored.
    Ignored(BTreeSet<String>),
    /// What the project says about the indentation of a file.
    Indentation(Indentation),
    /// All paths were sent.
    Paths {
        /// Whether the folder has more files, which are left out because the list would get too long.
        more: bool,
        /// How many folders were not read: those of another user, and those whose rules never end or need too much memory.
        left_out: u32,
    },
    /// A search has ended.
    Searched {
        /// Why files were not searched, and how many for each reason.
        left_out: Vec<(String, u32)>,
        /// How many folders were not read, as in `Paths`. Those that the request leaves out do not count.
        unread: u32,
        /// Whether it ended at [`MOST_FOUND_LINES`] or [`MOST_FOUND_BYTES`], and there may be more.
        more: bool,
    },
    /// A file's content.
    File {
        /// The whole text.
        text: String,
        /// The stamp of the file, to pass to a later save.
        stamp: Stamp,
        /// Whether the file is a link, or a folder between the open folder and it is one. Only a folder that the user trusts is
        /// looked at: elsewhere nothing has earlier versions, which must not be put back through a link.
        through_link: bool,
    },
    /// The first [`text::MAX_BYTES`] of a file that has more. It must never be saved, because the rest would be lost.
    Start {
        /// The text, without a character that would be cut in two at its end.
        text: String,
        /// The stamp that [`Event::FileChanged`] gives for the same file. A change further back leaves it as it is.
        stamp: Stamp,
    },
    /// The document is on disk.
    Saved {
        /// The version that was saved. The document may have been edited since.
        version: u64,
        /// The stamp the file has now.
        stamp: Stamp,
    },
    /// Suggestions for finishing the word at the caret.
    Completions(Vec<Completion>),
    /// Where a name is defined.
    Locations(Vec<Location>),
    /// Where a name is used, as the language server knows it.
    Uses {
        /// The lines, each with the first use in it. A path is the whole one here, because a use can be outside the open folder.
        files: Vec<FileMatches>,
        /// Why files with uses are not in the list, and how many for each reason.
        left_out: Vec<(String, u32)>,
        /// Whether the list ends at [`MOST_FOUND_LINES`] or [`MOST_FOUND_BYTES`], and there are more.
        more: bool,
        /// Why other uses may have been missed, and how to fix that. `None` if the server saw the whole project.
        warning: Option<String>,
    },
    /// Tests of the requested Rust file, with their names as libtest knows them.
    RustTests(Vec<RustTest>),
    /// The edits that reformat the document, from top to bottom. There are none if the server has nothing to change, or if it cannot
    /// read the code: most do not say which.
    Edits(Vec<TextEdit>),
    /// What a language server says about a name, without the marks that only a program needs. It is empty if the server knows nothing.
    Documentation(String),
    /// The edits that rename something.
    Rename {
        /// The edits, file by file.
        files: Vec<FileEdits>,
        /// Why other files may have been missed, and how to fix that. `None` if the server saw the whole project.
        warning: Option<String>,
    },
    /// What a language server can do about the problems at a place, the best first. Often there is nothing.
    Fixes(Vec<Fix>),
    /// What Git says about the repository.
    Status {
        /// The name of the branch, also before its first commit. If no branch is checked out, the short hash of the commit.
        branch: String,
        /// The files Git sees as changed.
        files: Vec<FileStatus>,
        /// The stamp of all that a commit would depend on: the branch, its last commit and what is staged. To pass to
        /// [`GitRequest::Commit`].
        stamp: Stamp,
        /// The branch that this one follows, which is mostly one of a remote. `None` if it follows none.
        follows: Option<Followed>,
    },
    /// A commit was stopped by [`Request::StopGit`].
    CommitStopped {
        /// Whether there is a new commit all the same, because it can also be the hook after a commit that hangs. `None` if nobody can
        /// tell, because the last commit is neither the one before nor surely ours.
        made: Option<bool>,
        /// The end of what Git and the hooks have printed.
        said: String,
    },
    /// The project has all its files.
    ProjectCreated {
        /// Why it has no Git repository, if it should have one.
        without_repository: Option<Failure>,
        /// Why it has no Python environment, if it should have one. Nothing of it is left then.
        without_environment: Option<Failure>,
        /// Why there is no pytest in the environment that it has, if that should be there.
        without_pytest: Option<Failure>,
    },
    /// The whole repository is there.
    Cloned {
        /// Where it is.
        folder: String,
        /// Why it is not at the path that was asked for. It is beside that then, or still where it was.
        elsewhere: Option<Failure>,
        /// What Git has warned about, and what is not in the folder yet. In sentences, or empty.
        remarks: String,
    },
    /// The branches, in the order in which to show them: the one that is checked out, those that were used last, then those with the newest
    /// commits. All local ones come before the remote ones.
    Branches(Vec<Branch>),
    /// A switch to another branch is over.
    Switched {
        /// Whether the branch is checked out now. That can also be so after a stop, because a hook runs after the switch.
        switched: bool,
        /// Whether some files can be those of the other branch, also if it is not. Git writes them first.
        has_begun: bool,
        /// What Git and the hooks have printed. Git says nothing if all went well.
        said: String,
    },
    /// A fetch, a pull or a push is over.
    Remote {
        /// What became of it.
        outcome: Outcome,
        /// What was printed, without the passwords in addresses. If it has worked, only what is new to the user, such as the address for a
        /// pull request.
        said: String,
    },
    /// The files that are still where they were, each with the reason.
    LeftOut(Vec<(String, String)>),
    /// The changes in one file.
    Diff {
        /// The stamp of this diff, to pass to [`GitRequest::ApplyLines`] and [`GitRequest::ApplyFile`].
        stamp: Stamp,
        /// The changed parts, from top to bottom. If they have more than [`MOST_SHOWN_LINES`], they end soon after that.
        hunks: Vec<Hunk>,
    },
    /// What [`Request::UndoFile`] would replace.
    ToUndo(FileState),
    /// Where one file on disk differs from the last commit.
    ChangedLines {
        /// The stamp of the file that was compared. `None` if there was nothing to compare.
        stamp: Option<Stamp>,
        /// The changes, from top to bottom.
        changes: Vec<LineChange>,
    },
    /// The shell takes input. Its output comes after this.
    TerminalStarted {
        /// The path of the shell.
        shell: String,
        /// What to tell the user if the terminal cannot use the project's Python or Zig.
        left_out: Option<String>,
    },
    /// Programs besides the shell and its prompt helpers.
    Running {
        /// Terminal number and program name, without arguments.
        programs: Vec<(u64, String)>,
    },
    /// The tools of one language.
    Environment {
        /// What is used now, in a word for the bar, such as `.venv` or `1.95.0`. If nothing can be used, the reason, for the user.
        used: Result<String, String>,
        /// What can be chosen. Finding the tools automatically comes first.
        offers: Vec<Offer>,
    },
    /// The functions being run, innermost first.
    Frames(Vec<Frame>),
    /// Variables, or the groups of variables ("scopes") of a frame.
    Variables(Vec<Variable>),
    /// Files as they were recorded in the local history.
    Versions(Vec<Version>),
    /// What the local history of the open folder keeps.
    Kept {
        /// How many bytes it takes on the disk.
        bytes: u64,
        /// The paths of the files and folders that the user has left out, in order.
        left_out: Vec<String>,
    },
    /// The tests are running.
    TestsStarted {
        /// The command, for the user to read. What superedit adds to it to hear of each test is left out, because that works only here.
        command: String,
    },
}

/// Something that happened in the backend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// The backend is about to rename this file or folder.
    Moving {
        /// The number of the move request.
        id: u64,
        /// What an identity request should find afterwards.
        identity: String,
    },
    /// A file inside the folder changed on disk.
    FileChanged {
        /// The file's path.
        path: String,
        /// Its stamp now, or `None` if there is no file any more. If a whole folder goes away, only the folder may be named, with
        /// a stamp if a file took its place. So whichever it is, forget every file below this path. If another folder took its
        /// place, news of each file in that one follows. It leaves out files that cannot be read, files behind a link, and what
        /// tools write for themselves, such as `.git`.
        ///
        /// macOS does not always say that the open folder itself was swapped for another one.
        stamp: Option<Stamp>,
    },
    /// Something was added to or removed from a folder.
    DirChanged {
        /// The folder's path.
        path: String,
    },
    /// Of a new project, all but its Python environment is done, and that is being made.
    MakingEnvironment,
    /// Of a new project, all but pytest is done, and that is being downloaded.
    AddingPytest,
    /// What Git does now for a [`Request::Clone`].
    Cloning {
        /// In its own words, such as `Receiving objects`.
        step: String,
        /// How much of that is done.
        percent: u8,
    },
    /// The system reported more changes than anybody could take in, so any file or folder may be another one now. News is complete again
    /// from here on.
    ChangesMissed,
    /// Some of the files that a [`Request::ListFiles`] has found.
    Paths {
        /// The `id` of the request.
        id: u64,
        /// Their paths from the folder on, with `/` on every system.
        paths: Vec<String>,
    },
    /// Some of the lines that a [`Request::Search`] has found. A file with many lines can be in several of these.
    Found {
        /// The `id` of the request.
        id: u64,
        /// In the order of the search.
        files: Vec<FileMatches>,
    },
    /// The branch, the last commit or what is staged may be another one now, whoever did it. Earlier answers about Git may be out of date.
    /// It is only sent for a trusted folder. Commits inside a submodule, or another repository below the open folder, are not told,
    /// so the marks of the open files must be asked for again when the window gets the focus.
    GitChanged,
    /// The problems that one tool found in one file. They replace those that the same tool found there before, and no others.
    /// Of an open document this also comes when there are none, so that the user knows that the tool has reported.
    Diagnostics {
        /// The tool's name, as in [`Event::Tool`].
        tool: String,
        /// The file's path.
        path: String,
        /// The newest version of the open document that the tool has reported on. `None` if it has reported on none, if it has ended since, or
        /// if the file is not open.
        version: Option<u64>,
        /// Why this report does not cover JavaScript types.
        unchecked_types: Option<UncheckedTypes>,
        /// The problems.
        items: Vec<Diagnostic>,
    },
    /// A server needs to check the same text again. Even a partial report for the agent is now out of date.
    Rechecking {
        /// Which server.
        tool: String,
        /// The open document.
        path: String,
        /// Which snapshot is being checked again.
        version: u64,
    },
    /// A server could not finish checking this document for an agent.
    Unchecked {
        /// Which server.
        tool: String,
        /// The open document.
        path: String,
        /// Which snapshot was waiting.
        version: u64,
        /// Problems already published for this version before the request failed.
        items: Vec<Diagnostic>,
    },
    /// An outside tool started, stopped or could not be found. This also comes after each recording of the `local history`: `Ready` if it
    /// worked, and otherwise why not.
    Tool {
        /// The tool's name, such as `rust-analyzer`.
        name: String,
        /// What it is doing now.
        state: ToolState,
    },
    /// The program or the tests are running, or js-debug is, which starts the program next. Starts and ends always take turns.
    ///
    /// `Breakpoints` of the new program can come before this.
    DebugStarted {
        /// The number of its process group, needed to end it if the backend dies. For a JavaScript program this is js-debug's. `None`
        /// when the debugger does not say.
        pid: Option<u32>,
    },
    /// Programs were started in a process group of their own, such as Git with the hooks of a commit. If the backend dies, that must be
    /// ended too.
    GroupStarted {
        /// The number of the group.
        group: u32,
    },
    /// The work of such a group is over.
    GroupEnded {
        /// The number of the group, which can soon belong to a stranger.
        group: u32,
    },
    /// The starter is waiting for registration before it can run the shell.
    TerminalSession {
        /// The start request number.
        id: u64,
        /// The starter's process number, also that of its session.
        leader: u32,
    },
    /// What the programs in a terminal have printed. Nothing is left out between two of these.
    TerminalOutput {
        /// The start request number.
        id: u64,
        /// Not always whole characters.
        bytes: Vec<u8>,
    },
    /// An [`TerminalAction::Input`] did not fit beside what the program has not read yet. The program got nothing of it.
    InputRefused {
        /// The start request number.
        id: u64,
    },
    /// Cleanup of one terminal has finished. It comes once, after the last output, and always if there was a `TerminalSession`.
    /// A start that fails is over with its answer: this comes after that, or not at all if the backend refused at once.
    TerminalEnded {
        /// The start request number.
        id: u64,
        /// The exit code of the shell. `None` if it was stopped, never ran or was ended by a signal. Only after Stop, another
        /// `OpenFolder` or a loss of trust can `reason` be empty then.
        code: Option<i32>,
        /// Empty on success. Otherwise the error or the names of programs left running.
        reason: String,
    },
    /// Where the debugger really put the breakpoints of one file.
    Breakpoints {
        /// The file's path.
        path: String,
        /// One line for each breakpoint asked for, in the same order. `None` if it has no place yet.
        lines: Vec<Option<u32>>,
    },
    /// The debugged program paused.
    Stopped {
        /// The thread that caused the pause.
        thread: i64,
        /// Why, in the debugger's words: `breakpoint`, `step`, `pause` for a `debugger` statement of JavaScript, or else an error, such
        /// as `KeyError: 'a'`.
        reason: String,
    },
    /// The program or the tests printed something.
    Output {
        /// What it printed.
        text: String,
    },
    /// What became of some tests, in the order in which they ended.
    Tests(Vec<TestNews>),
    /// The program or the tests ended.
    ///
    /// This and other news of an old program can still come after the answer to `OpenFolder` or `Stop`, but all of it comes before
    /// the next `DebugStarted`. A program is the window's own from the `Done` to its `Launch` until the next `DebugEnded`.
    DebugEnded {
        /// Its exit code, if that is known. What was stopped has none, and neither has a program without a debugger that a signal ended.
        exit: Option<i32>,
    },
}

/// The columns between one tab stop and the next, if the project does not say it.
pub const TAB_COLUMNS: u8 = 4;

/// How a project wants a file to be indented. `None` where it does not say so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Indentation {
    /// With tabs, or else with spaces.
    pub tabs: Option<bool>,
    /// How many columns one level has.
    pub level: Option<u8>,
    /// How many columns there are from one tab stop to the next.
    pub tab: Option<u8>,
}

/// Why a request was not carried out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Failure {
    /// The user has not said that they trust this folder.
    Untrusted,
    /// The text changed since the question was asked, so the answer would be wrong.
    Stale,
    /// The file on disk is not the one we last saw. Nothing was written.
    Conflict,
    /// The document is larger than [`text::MAX_BYTES`].
    TooLarge,
    /// This cannot be done here. The text says what and why, for the user.
    Unsupported(String),
    /// It was tried and went wrong. The text says what happened, for the user.
    Failed(String),
}

// Files

/// One item in a folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its name, without the folder.
    pub name: String,
    /// Whether it is a folder itself.
    pub is_dir: bool,
}

/// The lines of one file in which something was found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMatches {
    /// After a search, its path from the searched folder on, with `/` on every system.
    pub path: String,
    /// From top to bottom.
    pub lines: Vec<Match>,
}

/// What an outside tool is doing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolState {
    /// It was started and is not ready yet.
    Starting,
    /// It answers requests.
    Ready,
    /// It is not installed.
    Missing {
        /// How to install it.
        hint: String,
    },
    /// It ended.
    Stopped {
        /// The last thing it said was wrong.
        last_error: String,
    },
}

/// Tools of a language that the user can choose for the open folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    /// What to send to choose it. `None` means that superedit finds the tools.
    pub choice: Option<String>,
    /// Its name, such as `.venv`.
    pub name: String,
    /// Its version, and whether it is the choice that counts now.
    pub detail: String,
    /// Its whole path and why it would be found, or why it cannot be used.
    pub about: String,
}

// Language servers

/// A place in one version of a document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// The document's path.
    pub path: String,
    /// The version the point belongs to.
    pub version: u64,
    /// Where in that version.
    pub point: Point,
}

/// A question for a language server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LanguageAsk {
    /// What could be typed here? Answered with `Completions`.
    Complete,
    /// Where is this defined? Answered with `Locations`.
    Definition,
    /// Where is this used? The definition is one of these places. Answered with `Uses`.
    Uses,
    /// Which tests can Cargo run in this file? Answered with `RustTests`.
    RustTests,
    /// What would have to change to rename this? Answered with `Rename`. Nothing is changed yet.
    Rename {
        /// The new name.
        name: String,
    },
    /// What would have to change so that the whole document is formatted as its project wants it? Answered with `Edits`.
    Format {
        /// How many columns one level of indentation has. Of the servers we know, only TypeScript's asks us. The others have settings.
        tab: u32,
        /// Whether it is made of spaces, and not of a tab.
        spaces: bool,
    },
    /// What is known about this name, such as its type and its documentation? Answered with `Documentation`.
    Hover,
    /// What can be done about the problems here? Answered with `Fixes`. Nothing is changed yet.
    Fixes {
        /// Which of the [`language_servers`](crate::language_servers) of this file is asked.
        server: String,
    },
}

/// Something that a language server can do about a problem. It only changes texts, like a rename.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fix {
    /// What it does, in the words of the server, as one line that is not too long.
    pub title: String,
    /// Where it belongs in a list.
    pub kind: FixKind,
    /// The edits, file by file.
    pub files: Vec<FileEdits>,
}

/// How well a fix suits the problem. The best comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FixKind {
    /// The server says that this is what most people want.
    Preferred,
    /// It solves the problem.
    Quick,
    /// Another change that is possible at this place.
    Other,
}

/// Replaces the text between two points. It is [`text::Edit`] in a language server's units.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEdit {
    /// Where the replaced text starts.
    pub start: Point,
    /// Where it ends. The character here is kept.
    pub end: Point,
    /// The text to put there.
    pub insert: String,
}

/// One suggestion for finishing a word.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Completion {
    /// What the list shows.
    pub label: String,
    /// More about it, such as its type.
    pub detail: Option<String>,
    /// What choosing it changes. This can include an import at the top of the file.
    pub edits: Vec<TextEdit>,
}

/// A stretch of text in some file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    /// The file's path.
    pub path: String,
    /// Where it starts.
    pub start: Point,
    /// Where it ends.
    pub end: Point,
}

/// Edits to one file, and the exact text they were made for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEdits {
    /// The file's path.
    pub path: String,
    /// The text the edits are for. Applied to any other text they would do damage.
    pub base: Base,
    /// The edits. Their points are all in the text before any of them.
    pub edits: Vec<TextEdit>,
}

/// Names the exact text some edits are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Base {
    /// This version of an open document.
    Version(u64),
    /// The content on disk with this stamp, for a file that is not open.
    Disk(Stamp),
}

/// What the user's new jsconfig.json says. The interface shows it in the question and the backend writes it.
/// Without `strict: false` most problems are missing annotations, and without `jsx` each tag is a problem.
/// TypeScript 7 passes over the installed type declarations, such as those of Node, unless `types` asks for them.
/// Without the depth, a file of a package fills the list with other people's mistakes as soon as it is opened. So TypeScript knows
/// packages only by their type declarations, as it does without this file. Build folders hold copies of the scripts, and then it
/// says in the originals that their names exist twice.
pub const JSCONFIG: &str = r#"{
  "compilerOptions": {
    "checkJs": true,
    "strict": false,
    "jsx": "preserve",
    "types": ["*"],
    "maxNodeModuleJsDepth": 0
  },
  "exclude": ["**/dist", "**/build"]
}
"#;

/// What stops TypeScript from checking types in a JavaScript file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UncheckedTypes {
    /// No configuration covers this file. The backend looks for a place to offer one.
    /// The revision changes when a package.json could have appeared or moved.
    NoProject(u64),
    /// Where to put a new jsconfig.json.
    Create(String),
    /// The project file there leaves this file out.
    Excluded(String),
    /// The project needs checkJs. Or it has noCheck, which overrides even @ts-check.
    Configure(String),
    /// The server named a configuration that needs TypeScript itself to read it.
    Unresolved {
        /// The configuration to ask about.
        path: String,
        /// Whether this file has its own @ts-check.
        check: bool,
        /// Changes to inherited settings matter even when the text and reports did not change.
        revision: u64,
    },
    /// The file opts out.
    Directive,
    /// The server could not identify the project.
    Unknown,
}

/// A problem in a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// Where it starts.
    pub start: Point,
    /// Where it ends.
    pub end: Point,
    /// How bad it is.
    pub severity: Severity,
    /// What is wrong.
    pub message: String,
    /// The tool that found it.
    pub source: String,
    /// The tool's own name for the rule that is broken, such as `F401` or `E0308`.
    pub code: Option<String>,
}

/// How bad a [`Diagnostic`] is, worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity {
    /// The code is wrong.
    Error,
    /// The code is probably wrong.
    Warning,
    /// Good to know.
    Info,
    /// A small suggestion.
    Hint,
}

// Git

/// Something to do with Git.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitRequest {
    /// Which files changed? Answered with `Status`. If the open folder is in no repository, that is `Unsupported`. In a bare
    /// repository, or in a folder `.git`, it is `Failed`.
    Status,
    /// What changed in one file? Answered with `Diff`. If Git does not follow the file yet, all of it is one change.
    Diff {
        /// The file's path.
        path: String,
        /// Which of its changes.
        side: Side,
    },
    /// Which lines of one file are not as in the last commit, staged or not? Answered with `ChangedLines`.
    /// There are none if Git does not track the file, or cannot compare its lines. A failure, whatever the reason, also means no
    /// marks, and is not worth a message.
    ChangedLines {
        /// The file's path.
        path: String,
    },
    /// What does the last commit have of one file? Answered with `File`: its text as Git would write it into the folder, so with the
    /// line endings that Git takes for the same as those of the file now. `Unsupported` if there is none to compare.
    LastCommit {
        /// The file's path.
        path: String,
    },
    /// Move some changed lines to the other side. Answered with `Done`.
    ApplyLines {
        /// The file's path.
        path: String,
        /// Where the changes are now: `Unstaged` ones get staged, `Staged` ones get unstaged.
        side: Side,
        /// The stamp of the diff the user chose from. If the diff changed since, nothing happens.
        diff: Stamp,
        /// The chosen lines that only the old version has, by their number in it, from zero.
        old: BTreeSet<u32>,
        /// The chosen lines that only the new version has, by their number in that one.
        new: BTreeSet<u32>,
    },
    /// Move all changes of a file that the user looks at to the other side. Answered with `Done`.
    ApplyFile {
        /// The file's path.
        path: String,
        /// Where its changes are now.
        side: Side,
        /// The stamp of the diff the user has seen. If it is another one by now, nothing happens.
        diff: Stamp,
    },
    /// Move whole files to the other side, as they are by then. For files of which the user has seen only the names.
    /// Answered with `LeftOut`.
    ApplyFiles {
        /// The paths of the files.
        paths: Vec<String>,
        /// Where their changes are now.
        side: Side,
        /// Whether the user knows that there may be files in conflict among them, and says that they are solved. Otherwise nothing
        /// happens if there are.
        solved: bool,
    },
    /// Commit what is staged. Answered with `Done`, or with `CommitStopped`.
    Commit {
        /// The commit message.
        message: String,
        /// The stamp of the `Status` the user has seen. If the branch, its last commit or what is staged is not like that any more,
        /// this is refused as `Stale`. After that, the user's hooks may still change what is staged.
        seen: Stamp,
    },
    /// Which branches are there? Answered with `Branches`.
    Branches,
    /// Check out a branch, and take along what is not committed. Answered with `Switched`. Git refuses if a file would be lost by it.
    Switch(SwitchTo),
    /// Ask the remote for its new commits. No file of the user changes. Answered with `Remote`, like the other two. All three are `Stale` if
    /// another branch is checked out than the one they name.
    Fetch {
        /// The current branch, if this is the first half of a pull. Then it fails if the remote no longer has what this branch follows.
        branch: Option<String>,
    },
    /// Take the commits that the last fetch has brought for this branch, if it has none of its own. This is the second half of a pull.
    /// Only this half writes files, so only this half takes turns with saves.
    FastForward {
        /// The name of the branch.
        branch: String,
    },
    /// Send the commits of this branch to the one that it follows, never by force.
    Push {
        /// The name of the branch.
        branch: String,
        /// What the last answer has asked for, see [`Outcome::AskFirst`].
        agreed: Option<PushTo>,
    },
}

/// What became of a fetch, a pull or a push.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    /// A fetch or a pull has worked.
    Done,
    /// The commits are at this place now.
    Pushed(PushTo),
    /// There was nothing to pull or to push.
    NothingNew,
    /// Nothing was pulled, because both sides have new commits.
    Apart(Apart),
    /// Nothing was pushed, because the branch that this one follows has commits that are not here.
    PullFirst,
    /// Nothing was pushed yet, because the user has to agree to this place first.
    AskFirst {
        /// The place.
        to: PushTo,
        /// Whether the push will also make the branch follow it. It does not if the branch follows it already, or if it is set up to push to
        /// another remote than it pulls from.
        will_follow: bool,
    },
    /// It did not work, or was stopped.
    NotDone {
        /// Whether something can have changed all the same: some files after half a pull, and the remote after half a push.
        has_begun: bool,
        /// Whether it was stopped. The user may not have done that: it is also stopped when they no longer trust the folder.
        was_stopped: bool,
    },
}

/// Where a push goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushTo {
    /// The name of the remote, such as `origin`. It can also be an address, and then without its password.
    pub remote: String,
    /// The name of the branch there.
    pub branch: String,
}

/// The branch that another one follows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Followed {
    /// Its name, such as `origin/main`.
    pub name: String,
    /// How far the two are apart, as of the last fetch. `None` if it is not here.
    pub apart: Option<Apart>,
}

/// How many commits one branch has and the other one does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Apart {
    /// Those that are only here.
    pub ahead: u32,
    /// Those that are only in the branch that this one follows.
    pub behind: u32,
}

/// A changed file as it was when the user was asked about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileState {
    /// The stamp of the file on disk. `None` if it is gone.
    pub file: Option<Stamp>,
    /// The stamp of its changes that are not staged, and of what comes in its place.
    pub changes: Stamp,
    /// Whether what comes in its place is only staged. Otherwise the last commit has it.
    pub is_staged: bool,
    /// Whether what comes in its place can be opened here, and with it the history of the file.
    pub is_text: bool,
}

/// Where a switch goes. The names are as in [`Branch::name`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SwitchTo {
    /// A local branch.
    Local(String),
    /// A new local branch that follows this remote one, and has its name from the first `/` on. Git does not ask whether the
    /// name of the remote has one too.
    Remote(String),
    /// A new branch with this name, from the last commit. Git decides whether the name is allowed.
    New(String),
}

/// A branch in the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    /// Its name, such as `main`, or `origin/main` if it is remote.
    pub name: String,
    /// Whether it is one of another repository, as it was when Git last asked there. One that a local branch of the same
    /// name follows is not listed.
    pub is_remote: bool,
    /// Whether it is checked out in the open folder.
    pub is_current: bool,
    /// The other folder in which it is checked out. Git allows that in one folder at a time.
    pub elsewhere: Option<String>,
}

/// The two places Git keeps changes before a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    /// Changed in the folder, but not chosen for the next commit.
    Unstaged,
    /// Chosen for the next commit.
    Staged,
}

/// How one file changed on each side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStatus {
    /// The file's path.
    pub path: String,
    /// Its staged change, if it has one.
    pub staged: Option<ChangeKind>,
    /// Its unstaged change, if it has one.
    pub unstaged: Option<ChangeKind>,
}

/// How a file changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeKind {
    /// It is new.
    Added,
    /// Its content changed.
    Modified,
    /// It is gone.
    Deleted,
    /// Git does not follow it yet.
    Untracked,
    /// A merge left it for the user to sort out.
    Conflicted,
}

/// Some lines of a file that were added, changed or removed since the last commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineChange {
    /// The first of the new lines. If there are none, the old ones were right above this line, which can be one past the end.
    pub start: u32,
    /// How many lines the file has here now.
    pub added: u32,
    /// How many lines the commit had here.
    pub removed: u32,
}

/// A diff with more lines than this is not shown, and the user can only stage all of it. Nobody would read it, and it would need a lot
/// of memory.
pub const MOST_SHOWN_LINES: usize = 100_000;

/// One changed part of a file: some lines that were removed or added together, with a few unchanged lines around them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    /// Its first line in the old file.
    pub old_start: u32,
    /// Its first line in the new file.
    pub new_start: u32,
    /// Its lines, from top to bottom.
    pub lines: Vec<HunkLine>,
}

/// One line of a [`Hunk`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HunkLine {
    /// Whether the line was added, removed or neither.
    pub kind: LineKind,
    /// The line, for showing only: bytes that are not valid Unicode became replacement marks.
    pub text: String,
    /// Whether a line ending follows it. Only the last line of a file can be without one.
    pub ends: bool,
}

/// What happened to a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineKind {
    /// Nothing; it shows where the change is.
    Context,
    /// It is only in the new file.
    Added,
    /// It was only in the old file.
    Removed,
}

// Debugger

/// Something to do with the debugger, or with the tests. Only one of the two runs at a time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DebugRequest {
    /// Start a program under the debugger. Answered with `Done` once it runs. Refused while another one runs, so to start it again,
    /// send `Stop` first. Nobody has to wait for the answer to that.
    Launch(Launch),
    /// Run a program in the open folder without a debugger, so breakpoints mean nothing to it. Answered and refused as `Launch` is.
    Run {
        /// The program or script. Its file extension decides what runs it.
        program: String,
        /// Its arguments.
        args: Vec<String>,
    },
    /// Run tests of the open folder, without a debugger. Answered with `TestsStarted` once they run. Refused as `Launch` is.
    RunTests(TestRunner, TestScope),
    /// Run one test of the open folder under the debugger, as `RunTests` would run it without one. Answered and refused like that. Then
    /// it can be paused like a program. If the scope has several tests, none runs, and each is told as [`TestOutcome::NotRun`].
    DebugTest {
        /// What runs the test.
        runner: TestRunner,
        /// Which test.
        scope: TestScope,
        /// As in [`Launch::breakpoints`].
        breakpoints: Vec<(String, Vec<u32>)>,
    },
    /// Replace all breakpoints of one file. Answered with `Done`; an [`Event::Breakpoints`] says where they landed.
    Breakpoints {
        /// The file's path.
        path: String,
        /// The lines to stop at.
        lines: Vec<u32>,
    },
    /// Let a paused program run on. Answered with `Done`.
    Step {
        /// The paused thread.
        thread: i64,
        /// How far.
        step: Step,
    },
    /// Which functions is this thread in? Answered with `Frames`.
    Stack {
        /// The paused thread.
        thread: i64,
    },
    /// Which groups of variables does this frame have? Answered with `Variables`.
    Scopes {
        /// The [`Frame::id`].
        frame: i64,
    },
    /// What is inside this variable? Answered with `Variables`.
    Variables {
        /// The [`Variable::reference`].
        reference: i64,
    },
    /// Work out what the user has typed, in this frame. It can change the program. Answered with `Variables`: one, which has the
    /// expression as its name.
    Evaluate {
        /// The [`Frame::id`].
        frame: i64,
        /// The expression, in the language of the program.
        expression: String,
    },
    /// What does this name hold in this frame? Answered as `Evaluate` is. The user has not asked for it to be worked out, so nothing
    /// but names gets to the debugger.
    Value {
        /// The [`Frame::id`].
        frame: i64,
        /// A variable, and the way to what is inside it: `self` and `items` for `self.items`.
        names: Vec<String>,
    },
    /// End the program and the debugger, or the tests. Answered with `Done`.
    Stop,
}

/// What finds and runs the tests of a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestRunner {
    /// `cargo test`, for Rust.
    Cargo,
    /// `python -m pytest`, in the Python environment of the folder.
    Pytest,
    /// `node --test`, for JavaScript.
    Node,
}

/// How many characters of a qualified test name our pytest plugin reports without shortening it.
pub const LONGEST_PYTEST_NAME: usize = 1000;

/// Most bytes in a test name that the Cargo report reader can match.
pub const LONGEST_CARGO_NAME: usize = 4_096;

/// A test that rust-analyzer can place in a file and name exactly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RustTest {
    /// Cargo features needed to run this test.
    #[serde(default)]
    pub features: Vec<String>,
    /// Package and target, such as `shop · test prices` or `shop · lib`.
    pub group: String,
    /// The full path of the test, including its modules.
    pub name: String,
    /// The start of its name.
    pub at: Point,
}

/// Cargo package IDs end in `#name@version`, or just `#version` if the folder gives the name.
pub fn cargo_package(id: &str) -> Option<&str> {
    let (path, version) = id.rsplit_once('#')?;
    match version.split_once('@') {
        Some((name, _)) => Some(name),
        None => path.rsplit('/').next(),
    }
}

/// Cargo prints the library name too. rust-analyzer knows only the package, which has at most one library.
pub fn cargo_group(group: &str) -> &str {
    group.split_once(" · lib ").map_or(group, |(package, _)| &group[..package.len() + " · lib".len()])
}

/// The longest name the editor can ask Node to run alone, counted in UTF-16 code units.
pub const LONGEST_NODE_NAME: usize = 1000;

/// Which tests are to run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestScope {
    /// Those that the tool finds in the open folder by itself.
    All,
    /// Those of a file, which is its path.
    File(String),
    /// A whole target from a complete run, or one whose harness gave no test names.
    CargoTarget {
        /// The package and target as in [`RustTest::group`].
        group: String,
        /// Cargo features from the original run.
        features: Vec<String>,
    },
    /// A selection from one Cargo target.
    Cargo {
        /// The package and target as in [`RustTest::group`].
        group: String,
        /// Cargo features for these tests.
        #[serde(default)]
        features: Vec<String>,
        /// Exact names, never a filter that matches other tests too.
        names: Vec<String>,
    },
    /// What has a name in a file: a class or suite, a test with all its cases, or one of the cases.
    Named {
        /// The path of the file.
        path: String,
        /// The name for the runner. Node joins suite and test names with a space, even when a name contains ` > `.
        name: String,
    },
}

/// What a tool tells about the tests that it runs. If it tells nothing, nobody knows how many ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestNews {
    /// Node reported the source of a test but no calling file. A row cannot narrow this run.
    UnknownCaller,
    /// So many tests will run. If this comes several times, the numbers add up. With Cargo, each comes only together with its results.
    Found(u32),
    /// One of them is over.
    Result(TestResult),
    /// There are too many results. Others can be in the output, and nothing comes after this.
    NoRoom,
    /// The tool has told everything. Without this, the report was cut off, and the run is no success.
    End,
}

/// What became of one test.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestResult {
    /// What it belongs to: the path of a file, or a package and its target.
    pub group: String,
    /// Its name in there. It is empty if this is about the whole group. Long names can be shortened.
    pub name: String,
    /// Node replaced an unpaired surrogate for display. This spelling cannot select the test again.
    #[serde(default)]
    pub name_repaired: bool,
    /// A Node suite can fail as expected just like a test, but a passing suite reports only its children.
    #[serde(default)]
    pub is_suite: bool,
    /// Byte offsets where the names of enclosing Node suites or tests short enough to run alone end, outermost first.
    /// A name can contain ` > ` itself.
    #[serde(default)]
    pub around: Vec<u32>,
    /// How it ended.
    pub outcome: TestOutcome,
    /// How long it took.
    pub microseconds: u64,
    /// What went wrong, together with what the test has printed, or why it was skipped. Mostly empty.
    pub message: String,
    /// The path and the line of the test, if they are known.
    pub place: Option<(String, u32)>,
}

/// How a test ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestOutcome {
    /// It is right.
    Passed,
    /// It did not run.
    Skipped,
    /// It went wrong, and its author knows that.
    ExpectedFailure,
    /// It is wrong.
    Failed,
    /// What it needs could not be prepared, so it did not run.
    SetupFailed,
    /// It is right, but cleaning up after it went wrong.
    CleanupFailed,
    /// The tool cannot read the file, so nobody knows which tests are in it.
    Unreadable,
    /// It ran, but its output does not say which tests there were.
    NotCounted,
    /// Node passed the file but reported no tests from it.
    NoTests,
    /// It was only found. Several were to be debugged, which is possible with one at a time.
    NotRun,
}

/// The program to debug.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    /// The program or script. Its file extension decides which debugger is used.
    pub program: String,
    /// Its arguments.
    pub args: Vec<String>,
    /// The folder it runs in.
    pub cwd: String,
    /// The lines to stop at, for each file.
    pub breakpoints: Vec<(String, Vec<u32>)>,
}

/// How far a paused program runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    /// To the next breakpoint.
    Continue,
    /// To the next line, running any function it calls.
    Over,
    /// Into the function this line calls.
    Into,
    /// Until this function returns.
    Out,
}

/// One function being run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    /// The debugger's number for it. It is only good until the program runs on.
    pub id: i64,
    /// The function's name.
    pub name: String,
    /// The file and line it is at, or `None` if there is no source for it.
    pub place: Option<(String, u32)>,
}

/// A variable, or a group of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variable {
    /// Its name.
    pub name: String,
    /// Its value, as the debugger shows it.
    pub value: String,
    /// What to ask for to see inside it, or 0 if there is nothing inside.
    pub reference: i64,
}

// Local history

/// A question about the local history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryRequest {
    /// Which versions of a file are there? Answered with `Versions`, the newest first. After a save, that one is among them.
    /// A version in which only the right to run the file has changed is left out. If there is none and nothing of the file is
    /// recorded as things are, such as because Git ignores it, that is `Unsupported`.
    Versions {
        /// The file's path.
        path: String,
        /// What the user has in the window, if the file is open there. Versions that hold the same are left out.
        text: Option<String>,
    },
    /// Which files are gone? Answered with `Versions`: the last one of each file, and first the file that was deleted last.
    /// A link is not among them, nor a file that only got another name.
    Deleted,
    /// What was in this version? Answered with `File`. It is `Unsupported` if that is no text.
    Read {
        /// The [`Version::at`].
        at: String,
        /// The [`Version::path`].
        path: String,
    },
    /// Record the file now, without a pause. Answered with `Done` if its last version is then the one with this stamp, so that the
    /// user finds it in the list. It is `Stale` if the file has another stamp by now, and otherwise `Unsupported` with the reason.
    Keep {
        /// The file's path.
        path: String,
        /// The stamp that the file has.
        stamp: Stamp,
    },
    /// Write a file that is gone back to its place, text or not, with its right to be run. Answered with `Done`. It is
    /// `Unsupported` if something has its name or its folder's by now, or if a folder on the way there is a link: nothing is written over.
    PutBack {
        /// The [`Version::at`].
        at: String,
        /// The [`Version::path`].
        path: String,
    },
    /// Leave a file, or a folder with all that is in it, out of every later recording, or take it in again. Answered with
    /// `Done`. What was recorded of it before stays until `Clear`.
    LeaveOut {
        /// Its path, in the open folder.
        path: String,
        /// Whether it is left out, and not taken in again.
        leave: bool,
    },
    /// Delete all that was recorded of the open folder, for every window. Answered with `Done`. Nothing brings it back.
    Clear {
        /// What to leave out from now on, as with `LeaveOut`. If that fails, nothing is deleted: the next recording would hold it
        /// again.
        leaving_out: Option<String>,
    },
    /// How much is kept, and what is left out? Answered with `Kept`.
    Kept,
}

/// A file as it was recorded once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    /// The recording that has it.
    pub at: String,
    /// When it was recorded, or for a deleted file, when it was found to be gone. In seconds since 1970.
    pub time: u64,
    /// Its full path.
    pub path: String,
}
