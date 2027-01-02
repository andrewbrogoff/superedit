# superedit design

Status: approved. In round 7 all three council members scored it 9.9.
The [spec](spec.md) says what to build. This document says how, and why where the choice was contested.
It describes the first build. [plan.md](plan.md) says what comes after it, and wins where the two differ.

## 1. Scope

In: milestones 1 to 7 of the spec, each at its smallest honest size.

| Area | Included |
| --- | --- |
| Editor | One window, one folder, lazy file tree, new file, tabs, mouse and keyboard editing, multiple cursors, clipboard, input methods, atomic save, syntax highlighting |
| Look and feel | A window and shortcuts that are familiar from other IDEs, three themes of our own, find in the file, go to a file by its name. See [look.md](look.md) |
| Backend | Second process for files, watching and tools; restart without losing text |
| Languages | Diagnostics, documentation, completion, go to definition, rename, reformat. Python, JavaScript, TypeScript, Rust, C/C++, Zig. Python also gets the problems that Ruff finds, and is reformatted by it |
| Git | Branch, changed files, marks at changed lines, unstaged and staged diff, stage or unstage a hunk or a whole file, commit |
| Debugger | Launch, line breakpoints, continue, step over/into/out, stack, variables, stop. Python, JavaScript, TypeScript, Rust, C, C++, Zig |

Out: findings (phase 3, so that crate is not created), terminal, searching the contents of a project, colour themes made by the user, colours for code embedded in HTML,
settings screen, split panes, line-level staging, push and pull, code signing, pausing or attaching a debugger.

Limits, each with a clear message: UTF-8 files only, Unicode paths only, at most 8 MiB per document, including after an edit.
A file with a zero byte counts as data and is not opened, so zero characters are left out of what is typed or pasted.
Of a larger file, only the first 8 MiB are shown, and they cannot be changed or saved.
To show all of it, the text would have to come in parts and only where the user looks, and the search and the line numbers would need the parts that are not there.
Of a long line, only the part in view is laid out. Widths of letters and words before it tell where it starts. Each editor reuses
up to 4,096 measured widths. Asking the text system for the places of 8 million letters would take seconds on each key.
In a diff, a line is drawn up to 10,000 characters and then marked as cut off.
A line of Hebrew or Arabic without a Latin letter, such as JSON, that is longer than 4,096 bytes shows its pieces from left to right, and only the
words in each from right to left.

## 2. Measured facts

| Fact | Evidence |
| --- | --- |
| A GPUI window draws a second frame on all three systems | GitHub's hosted Windows 2025, macOS 15, Ubuntu 24.04 and Ubuntu 26.04 runners; macOS 26 and ARM are tested by the first PR |
| GPUI 0.3.0 needs Rust 1.100.0 or newer. We use 1.101.0 | 1.99.1 fails on `trim_prefix` |
| One `lldb-dap` 23.1.8 stops and shows variables for C, C++, Rust and Zig | Scripted sessions. Zig needs a `-fllvm` build; its own backend shows no variables. On Windows, lldb does not know a Zig function that returns only `void`, so there the lines are right, but the variables are missing |
| js-debug works with one child session over TCP | A 50-line client read `sum = 42` |
| Highlighting is fast enough and needs no `unsafe` of ours | 8 grammars under `forbid(unsafe_code)`. 100,000 lines: first parse 154 ms, reparse 7 ms, visible page 0.2 ms |
| Whole snapshots are cheap | 8 MiB: 3.8 ms to encode, 8.2 ms to decode. All five language servers accept a change with no range |
| Journal appends are cheap, except now and then on btrfs | An 8 MiB document, 30 edits a second, a sync every second, a disk busy with other builds: 99% under 0.03 ms. But 20 of 5,381 took over 1 ms, the worst 0.3 s, because btrfs does not let anyone write to a part of a file that is on its way to the disk. In memory: worst 0.03 ms. In the whole interface, one key once took 1.4 s, most likely for this reason. A second measurement: middle 0.009 ms, 10 of 5,228 over 16 ms, worst 0.9 s. So a thread of its own writes, and the interface only copies: on the same busy machine a letter then took it 0.003 ms instead of 0.017, a whole text of 4 MB 0.9 ms instead of 3.2, and a paste of 8 MiB 1.6 ms instead of 12 |
| ty, TypeScript and rust-analyzer stay correct when told what changed on disk | New files must be announced as created: ty and TypeScript ignore "changed" for them |
| clangd and ZLS lose track of files; a fresh start fixes them | clangd ignores those notices. ZLS ignores new files and forgets a file whose tab was closed. After 200 of 400 C++ files changed, a restarted clangd was right in 1.5 s. With 10 unsaved tabs, it found 2 of 22 uses until it had reported on every tab, then all 22, 0.4 s after starting |
| Some projects hide files from their server | Without `jsconfig.json`, TypeScript renamed 1 of 2 files. Without `compile_commands.json`, clangd renamed 1 of 62 |
| A program that is being started holds on to our locks | Between its birth and its first own code it has our open files. While other threads started programs, 214 of 1,500 journals were still locked right after their files were closed. With `File::unlock` none were |
| A server asked to rename too early answers wrongly, without an error | clangd 0 of 200 files, ZLS 1 of 61, rust-analyzer 0 of 200. ZLS says when it is ready: under heavy load, all 147 runs it reported as "Success" were right and all 15 it reported as "Failed" were wrong |
| Zig 0.17.1 crashes in 3% to 6% of all loads, and in 22% on one busy core | A [known bug](https://codeberg.org/ziglang/zig/issues/37217) in its build server, which is not fixed yet. Another load of the same project often works |
| clangd refuses renames over 50 files, and names only 1,000 uses without a word, unless told otherwise | `--rename-file-limit=0` and `--limit-references=0` lift it. Without, it named 999 of 1,502 uses |
| Cargo marks the build folder it creates | `target/CACHEDIR.TAG` was there as soon as the folder was |
| Closing a tool's input, waiting two seconds, then killing leaves nothing running | Frozen lldb-dap and debugpy, each with a program that ignores polite signals; rust-analyzer during a long `cargo check`, which it runs in a group of its own |
| Git's reversed diff can split hunks differently from the forward one | 13 of 500 random repetitive files |
| TypeScript 7's own server, `tsc --lsp --stdio`, does rename and definition | It reports errors only when asked. The older separate wrapper fails with TypeScript 7 |

## 3. Processes and text safety

One binary. `superedit` runs the interface and starts `superedit --backend`, talking over stdin and stdout.
`superedit mcp` is a process of its own for one AI agent, without a window. It speaks the Model Context Protocol, version 2025-11-25, over stdin and stdout.

**The interface process owns every buffer, its undo history and its selections. The backend never holds the only copy of anything.**

| Failure | Why no text is lost |
| --- | --- |
| Backend dies | Buffers are untouched. The interface restarts it, reopens the folder and resends current text. Unanswered requests fail visibly, except saves, which are retried |
| Interface dies | Each accepted edit goes to a thread that appends it to that document's journal. While the disk works, it is in the kernel within 50 ms. While the disk is stuck, what was typed since then and in the 50 ms before can be lost, and a line in the window says so within three seconds. If more than 32 MiB of changes come at once, what found no room is written up to two seconds later |
| Power loss | A thread calls `fsync` on changed journals about once a second. This is a target, not a promise: a slow disk can take longer |

**Saving.** Each document has at most one save in flight. The interface keeps that exact snapshot and expected stamp, so a retry
after a restart sends the same thing. A second Ctrl+S keeps its own snapshot, which is sent once the first save has worked.
Saving is idempotent. File-change events for that document wait for the answer, so our own save is never mistaken for an outside change.
The backend saves on a thread of its own, one file after the other, so a save never waits for reading or watching, and of Git's work only for a switch to another branch and the second half of a pull.
If a save was sent while the file was being read, what was read counts for nothing, and the file is read again.
After a second without an answer, a line says that saving takes long. A save that failed gives the reason and offers "Retry" and "Save as".

**State folder.** The answers about trust, the theme, the commit messages, the folders with their tabs, and the place of the window
are small files that all windows share. A thread of its own writes
them, each as a new file that then takes the old one's name. Windows take turns with a lock on a separate file, because the lock on a file that
is replaced would go away with it. If a disk is slow, only the newest of the commit messages that wait is written.
Each open folder also has a directory under `windows` for requests from the command line. One thread checks it every 500 ms.
The window takes a request by locking the file and deleting it while locked. After 1.5 seconds the caller tries the same steps
and opens its own window if it wins.

**Journal.** One file per dirty document: a header (open folder, path, base stamp, base text), then one JSON line per `Change`, holding all its edits.
It is a small crate of its own, so that its tests and its fuzz target need not build the interface.
- Each document has a folder with a random name, which holds its files and a separate lock file. So its path does not matter, and the lock stays while files come and go.
- A line is written with `write_all`, ending in a newline. Recovery replays complete lines and stops at the first incomplete one.
- **Typing never waits for the disk.** One thread writes all journals. The interface sends it orders to create, append, replace, delete and let go, which it carries out one after the other.
  So a journal is unlocked only after everything of it is written. Syncing has a thread of its own, because nothing that is typed may wait behind it.
- What waits has a limit of 32 MiB for all documents together: the whole text of three of the largest and hours of typing. A change that does not fit is left out, and the journal then needs the whole text. It gets that with the next edit for which there is room. A change larger than 8 MiB, such as Undo of a paste over a whole large text, is replaced by the whole text at once.
- The interface looks at its journals every two seconds. One that has failed or left something out starts again from the whole text once the disk has done what was still waiting. An order that is not done after a second counts as an error too.
- When the window closes or the program quits, it does the same once more, and waits up to five seconds for what is still to be written. A sleeping drive is mostly awake by then. After that the program ends, and a disk that is still stuck does not get the rest.
- After `Saved`, the journal is deleted only if the buffer is clean. Otherwise it is atomically replaced by one based on the current text and new stamp:
  a second file is written beside the first, and counts as soon as its header is complete. The first is deleted once the second is synced, together with its folder, so a power cut finds one of them whole.
  While no sync works, each new start leaves another file. Then only the oldest and the newest stay, so that they do not fill the disk.
- If an append or a sync fails, appending stops and a warning says recovery is off, until a complete new journal has been written.
- Journals are private to the user (0600 on Unix) and locked with `File::try_lock`, so a second window cannot take a live one.
- A damaged journal is kept under another name, and the user is told where it is. There are no checksums: damage that still reads as a valid change is not noticed.
- Opening a folder opens its unlocked journals as unsaved tabs, including files outside it that were edited while it was open. The base stamp still guards the next save.

**Whole snapshots, not patches.** The interface sends a document's full text 50 ms after the last edit, and always before a
request that depends on it. There is no mirrored buffer, resync or patch translation. Messages wait in an `Outbox`,
where a new snapshot replaces the last unsent one of the same document, unless a request was queued in between and may need it. A writer thread sends them. A stuck backend cannot block typing or pile up copies.

**Trust.** Language servers, Git configuration and debuggers can run code from the folder. A new folder asks once.
Until trusted, the backend refuses every language, Git, debug and history request, and records no local history.
The user can take the trust back. Then the window starts another backend, and the old one ends with everything it has started, except for a program with a session of its own (`setsid`). So nothing that was asked under trust can still
open or start anything, whatever it hangs in. Windows and agents look at the answer on disk every two seconds, and a file that cannot be read ends nothing.
One yes can be for all working copies of a repository. It is in the same file, under the real path of its Git folder with a slash at the end, which no open folder has. The answer for a single folder counts first. What a folder says about itself counts for nothing,
because anyone can write a `.git` file that names a trusted repository. Either that Git folder is the `.git` in the folder, or its `worktrees/*/gitdir` names the folder. Git does not run for this, and a path on another computer is not followed.

## 4. Crates and API

`text` ← `protocol` ← `lsp`, `dap`, `git` ← `backend`. `journal` uses `text`. `ui` uses `text`, `journal` and `protocol`. `app` uses `ui` and `backend`.
`unsafe_code = "forbid"` and `missing_docs = "deny"` apply to the workspace. Line counts are estimates without tests; a PR explains a large overrun.

### text (600 lines): pure, no I/O

Offsets are UTF-8 bytes. `Point` is the LSP position: zero-based line and UTF-16 column. Every line number in the program is zero-based.
`text` derives serde for the types that cross the pipe or enter the journal.

```rust
pub const MAX_BYTES: usize = 8 << 20;
pub struct Point { pub line: u32, pub utf16: u32 }
pub struct Edit { pub range: Range<usize>, pub insert: String }      // offsets before the edit
pub struct Selection { pub anchor: usize, pub head: usize }
pub struct Change { pub before: u64, pub after: u64, pub edits: Vec<Edit>, pub removed: Vec<String> } // sorted; one removed text per edit
pub enum Group { New, Join }                                         // the caller decides, so no clock here
pub enum EditError { OutOfBounds, NotCharBoundary, Overlap, TooLarge }
pub enum Motion { Left, Right, Up, Down, WordLeft, WordRight, LineStart, LineEnd, PageUp(u32), PageDown(u32), Start, End }

impl Buffer {
    pub fn new(text: &str) -> Result<Self, EditError>;
    pub fn version(&self) -> u64;                    // rises on every edit, undo and redo
    pub fn len(&self) -> usize;
    pub fn line_count(&self) -> usize;
    pub fn line(&self, index: usize) -> Option<String>;          // without its ending
    pub fn text(&self) -> String;
    pub fn text_later(&self) -> impl FnOnce() -> String + Send;  // copies it on another thread
    pub fn slice(&self, range: Range<usize>) -> Option<String>;
    pub fn point(&self, offset: usize) -> Option<Point>;
    pub fn offset(&self, point: Point) -> Option<usize>;         // clamps past line end; None inside a surrogate pair
    pub fn offset_to_utf16(&self, offset: usize) -> Option<usize>; // whole-document, for input methods
    pub fn utf16_to_offset(&self, utf16: usize) -> Option<usize>;
    pub fn selections(&self) -> &[Selection];                    // sorted, disjoint, never empty
    pub fn set_selections(&mut self, selections: Vec<Selection>) -> Result<(), EditError>;
    pub fn move_selections(&mut self, motion: Motion, extend: bool);
    pub fn edit(&mut self, edits: Vec<Edit>, group: Group) -> Result<Change, EditError>;
    pub fn replace(&mut self, edits: Vec<Edit>, group: Group) -> Result<Change, EditError>; // with a caret behind each edit
    pub fn insert(&mut self, text: &str, group: Group) -> Result<Change, EditError>; // at every selection
    pub fn with_line_endings(&self, text: &str) -> String;       // those of the document
    pub fn delete(&mut self, motion: Motion, group: Group) -> Change; // selections, or one motion from each caret
    pub fn undo(&mut self) -> Option<Change>;
    pub fn redo(&mut self) -> Option<Change>;
    pub fn cancel(&mut self) -> Option<Change>;      // undo that cannot be redone, for a cancelled composition
    pub fn mark_saved(&mut self, state: u64);        // the state of an older text than the current one leaves the buffer dirty
    pub fn is_dirty(&self) -> bool;                  // by history position, so undoing to the saved state is clean
}

pub struct Query { pub text: String, pub case: bool, pub words: bool, pub regex: bool }
impl Pattern {                                       // looks at each line by itself, and is too slow for the interface to wait for
    pub fn new(query: &Query) -> Result<Self, String>;           // the reason is for the user
    pub fn find(&self, text: &str, is_wanted: &impl Fn() -> bool) -> impl Iterator<Item = Range<usize>>; // ends early if not
    /// The edits that replace all matches or only one, and their number. None if the text would get larger than `most`.
    /// One edit may replace several matches and what is between them, but none of the `kept` places, such as a caret.
    pub fn replacements(
        &self, text: &str, only: Option<&Range<usize>>, with: &str, most: usize, kept: &[usize],
    ) -> Option<(Vec<Edit>, usize)>;
}
```

The resulting size is checked before any text is copied. `removed` is what undo restores, and gives tree-sitter the old end position.

### protocol (450 lines): messages and framing

Paths are absolute UTF-8 strings. A frame is a little-endian `u32` length then JSON, at most 64 MiB
(8 MiB of text escapes to at most 48 MiB). Both ends are the same binary, so there is no version handshake.

```rust
pub struct Stamp(u64);                               // FNV-1a of the content; detects change, not attackers
impl Stamp { pub fn of(bytes: &[u8]) -> Self; }
pub struct RealPlace { pub path: PathBuf, .. }       // where a file is without links, found once: read and write there
impl Stamp { pub fn of_file(place: &RealPlace, bytes: &[u8]) -> Self; } // behind a link: also of the real place, so a save cannot go elsewhere
pub struct Snapshot { pub path: String, pub version: u64, pub text: String }
pub enum ToBackend {
    Sync(Snapshot), Close { path: String }, Request { id: u64, body: Request },
    Cancel { id: u64 },                                          // nobody waits any more for this answer of a language server
    Terminal { id: u64, action: TerminalAction },                // id: the number of the StartTerminal
}
pub enum TerminalAction { Registered, Input(Vec<u8>), Answer(Vec<u8>), Resize(TerminalSize), Parsed { through: u64 }, Stop }
pub struct TerminalSize { pub columns: u16, pub rows: u16, pub cell_width: u16, pub cell_height: u16 }
pub const MOST_TERMINAL_INPUT: usize = 1 << 20;      // more is refused whole
pub enum Request {
    OpenFolder { path: String, trusted: bool, chosen: Vec<(String, String)>, history: Option<String> },
    // chosen: the tools of a language, as in ChooseEnvironment. history: the state folder, if local history is to be recorded there
    ReadDir { path: String }, ReadFile { path: String },
    Identity { path: String },                       // what is there? Answered after earlier saves
    Trash { path: String, identity: String },        // only if it is still that one. Never repeated: afterwards, Identity says whether anything is still there
    Ignored { root: String, path: String },          // which names in one folder does ListFiles leave out of root? ReadDir does not wait for that
    Indentation { path: String },                    // what do the .editorconfig files around a file say about it?
    ListFiles { path: String },                      // all files in a folder and below, except what Git ignores; ends an earlier one
    // The lines with this text in these files; ends an earlier one. unsaved: files that the window searches itself
    Search { path: String, query: Query, only: String, unsaved: Vec<String> },
    Save { snapshot: Snapshot, expected: Option<Stamp> },        // None: the file must not exist
    Language { at: Place, ask: LanguageAsk }, Git(GitRequest), Debug(DebugRequest), History(HistoryRequest),
    StartTerminal { size: TerminalSize }, Running { terminals: Vec<u64> }, // Running: which programs would closing them end?
    UndoFile { path: String, seen: Option<FileState> },          // back to what is staged. None: only say what would be lost, with ToUndo
    CreateProject { path: String, kind: ProjectKind, parent: bool, repository: bool, environment: NewEnvironment }, // parent: make the folder around it too. environment: No, Empty or WithPytest
    // finished: a clone that only has to get its name, from an earlier Cloned
    Clone { address: String, path: String, parent: bool, finished: Option<String> },
    StopGit,                                                     // goes past the worker for Git, which is busy with a commit, a switch, a new project or a clone
    StopRemote,                                                  // the same for Fetch, FastForward and Push
    Environment { language: String },                            // Python, Rust or Zig: which tools does it use here, and which others are there?
    RestartTool { name: String },                                // a language server, also one that has ended too often
    ChooseEnvironment { language: String, choice: Option<String> }, // an Offer::choice or what the user typed. None: find them again
}
pub struct Place { pub path: String, pub version: u64, pub point: Point }
pub enum LanguageAsk { Complete, Definition, Uses, Hover, Rename { name: String }, Format { tab: u32, spaces: bool }, Fixes { server: String } }
pub enum GitRequest {
    Status, Diff { path: String, side: Side }, Commit { message: String, seen: Stamp }, // seen: from the Status on the screen
    ChangedLines { path: String },                   // the file on disk against the last commit, staged or not
    ApplyLines { path: String, side: Side, diff: Stamp, old: BTreeSet<u32>, new: BTreeSet<u32> }, // stages Unstaged lines, unstages Staged ones
    ApplyFile { path: String, side: Side, diff: Stamp },    // the whole file, if its diff is still the one that was seen
    ApplyFiles { paths: Vec<String>, side: Side, solved: bool }, // whole files, as they are now. solved: the user knows of a conflict
    LastCommit { path: String },                     // its text there, as Git would write it into the folder. Answered with File
    Branches, Switch(SwitchTo),
    Fetch { branch: Option<String> }, FastForward { branch: String }, // together a pull. branch: the one that the user sees; on another one the answer is Stale
    Push { branch: String, agreed: Option<PushTo> }, // agreed: the place that the user has said yes to, as in AskFirst
}
pub struct FileState { pub file: Option<Stamp>, pub changes: Stamp, pub is_staged: bool, pub is_text: bool } // file: None if it is gone. changes: of the diff that is not staged, and of what will be written. The others are about that too
pub enum SwitchTo { Local(String), Remote(String), New(String) } // Remote: makes the local branch that follows it. New: from the current commit
pub struct Branch { pub name: String, pub is_remote: bool, pub is_current: bool, pub elsewhere: Option<String> } // elsewhere: the folder of another worktree that has it
pub enum Side { Unstaged, Staged }
pub enum DebugRequest {
    Launch(Launch), Run { program: String, args: Vec<String> }, Breakpoints { path: String, lines: Vec<u32> }, Step { thread: i64, step: Step },
    Stack { thread: i64 }, Scopes { frame: i64 }, Variables { reference: i64 }, Stop,
    Evaluate { frame: i64, expression: String }, Value { frame: i64, names: Vec<String> }, // Value is for the mouse: nothing but names gets to the debugger
}
pub enum HistoryRequest { Versions { path: String, text: Option<String> }, Deleted, Read { at: String, path: String }, Keep { path: String, stamp: Stamp }, PutBack { at: String, path: String }, LeaveOut { path: String, leave: bool }, Clear { leaving_out: Option<String> }, Kept } // Keep records now, and is Done if the last version then has this stamp. PutBack writes a deleted file to its place, never over something. text: what the window has; versions that hold it, and where a link led, are left out. Read answers with File
pub struct Version { pub at: String, pub time: u64, pub path: String } // at: the recording. time: in seconds since 1970
pub enum Step { Continue, Over, Into, Out }
pub struct Launch { pub program: String, pub args: Vec<String>, pub cwd: String, pub breakpoints: Vec<(String, Vec<u32>)> }

pub enum ToUi { Response { id: u64, result: Result<Response, Failure> }, Event(Event) }
pub enum Response {
    Done, Identity(Option<String>), Entries(Vec<Entry>), Ignored(BTreeSet<String>), Indentation(Indentation),
    Paths { more: bool, left_out: u32 },                         // left_out: folders that were not read
    Searched { left_out: Vec<(String, u32)>, unread: u32, more: bool }, // files not searched for each reason, and folders not read
    File { text: String, stamp: Stamp, through_link: bool }, Start { text: String, stamp: Stamp }, Saved { version: u64, stamp: Stamp },
    Completions(Vec<Completion>), Locations(Vec<Location>),
    Uses { files: Vec<FileMatches>, left_out: Vec<(String, u32)>, more: bool, warning: Option<String> }, // with whole paths, and the definition too
    Rename { files: Vec<FileEdits>, warning: Option<String> },   // warning: why other files may have been missed
    Fixes(Vec<Fix>),                                             // the best first. Each has a title, a kind and the FileEdits of a rename
    Status { branch: String, follows: Option<Followed>, files: Vec<FileStatus>, stamp: Stamp }, // branch: the short commit if none is checked out
    Remote { outcome: Outcome, said: String },                   // to Fetch, FastForward and Push
    Cloned { folder: String, elsewhere: Option<Failure>, remarks: String }, // elsewhere: why the whole clone is still in a folder with another name
    CommitStopped { made: Option<bool>, said: String },          // made: also true if the hook after the commit hung. None: nobody can tell
    Branches(Vec<Branch>),                                       // in the order of the list
    Switched { switched: bool, has_begun: bool, said: String }, // has_begun: some files can be those of the other branch, also if not switched. said: what Git and the hooks printed, also after a switch that worked
    LeftOut(Vec<(String, String)>),                              // the files that are still where they were, each with the reason
    ChangedLines { stamp: Option<Stamp>, changes: Vec<LineChange> }, // stamp: of the text that was compared
    Diff { stamp: Stamp, hunks: Vec<Hunk> }, ToUndo(FileState),
    TerminalStarted { shell: String, left_out: Option<String> }, // left_out: why a broken Python environment is not used
    Running { programs: Vec<(u64, String)> },
    Frames(Vec<Frame>), Variables(Vec<Variable>),                // Scopes also answers with Variables
    Environment { used: Result<String, String>, offers: Vec<Offer> }, // used: a word for the bar, or why nothing can be used
    Versions(Vec<Version>),                                      // the newest first
    Kept { bytes: u64, left_out: Vec<String> },                  // what the whole history takes, and the paths that the user has left out
}
pub struct Followed { pub name: String, pub apart: Option<Apart> } // apart: None if the remote branch is not here, as before the first fetch
pub enum Outcome { Done, Pushed(PushTo), NothingNew, Apart(Apart), PullFirst, AskFirst { to: PushTo, will_follow: bool }, NotDone { has_begun: bool, was_stopped: bool } } // has_begun: as for Switched
pub struct Apart { pub ahead: u32, pub behind: u32 }
pub struct PushTo { pub remote: String, pub branch: String }
pub enum Event {
    FileChanged { path: String, stamp: Option<Stamp> }, DirChanged { path: String },
    MakingEnvironment, AddingPytest,                             // what CreateProject does now
    Cloning { step: String, percent: u8 },                       // step: in the words of Git or of the server
    ChangesMissed,                                               // look at every open file and folder again
    Paths { id: u64, paths: Vec<String> },                       // a part of the answer to ListFiles, at most 256 KiB
    Found { id: u64, files: Vec<FileMatches> },                  // a part of the answer to Search, in the order of the paths
    GitChanged,                                                  // ask again: branch, last commit or staging area
    // Replaces what this tool found in the file. `version` is the newest text of the open document that the tool has reported on.
    Diagnostics { tool: String, path: String, version: Option<u64>, items: Vec<Diagnostic> },
    Tool { name: String, state: ToolState },                     // also after each recording of the "local history"
    DebugStarted { pid: Option<u32> },                           // ends all of it if the backend dies; None when the debugger does not say
    GroupStarted { group: u32 }, GroupEnded { group: u32 },      // a process group beside the backend's own, such as that of a commit
    TerminalSession { id: u64, leader: u32 },                    // Unix waits for Registered, so both processes can clean up
    TerminalOutput { id: u64, bytes: Vec<u8> }, InputRefused { id: u64 },
    TerminalEnded { id: u64, code: Option<i32>, reason: String }, // once, after the last output
    Breakpoints { path: String, lines: Vec<Option<u32>> }, // where each landed, None if nowhere yet
    Stopped { thread: i64, reason: String }, Output { text: String }, DebugEnded { exit: Option<i32> },
}
pub enum Failure { Untrusted, Stale, Conflict, TooLarge, Unsupported(String), Failed(String) }

pub struct Entry { pub name: String, pub is_dir: bool }
pub struct Offer { pub choice: Option<String>, pub name: String, pub detail: String, pub about: String } // None: found automatically
pub struct TextEdit { pub start: Point, pub end: Point, pub insert: String }
pub struct Completion { pub label: String, pub detail: Option<String>, pub edits: Vec<TextEdit> } // includes added imports
pub struct Location { pub path: String, pub start: Point, pub end: Point }
pub struct FileEdits { pub path: String, pub base: Base, pub edits: Vec<TextEdit> }
pub enum Base { Version(u64), Disk(Stamp) }          // the text the edits are for: an open document, or an unopened file
pub struct Diagnostic { pub start: Point, pub end: Point, pub severity: Severity, pub message: String, pub source: String, pub code: Option<String> }
pub enum Severity { Error, Warning, Info, Hint }
pub enum ToolState { Starting, Ready, Missing { hint: String }, Stopped { last_error: String } }
pub struct FileStatus { pub path: String, pub staged: Option<ChangeKind>, pub unstaged: Option<ChangeKind> }
pub enum ChangeKind { Added, Modified, Deleted, Untracked, Conflicted }
pub struct LineChange { pub start: u32, pub added: u32, pub removed: u32 } // added 0: they were right above `start`
pub const MOST_SHOWN_LINES: usize = 100_000;         // a larger diff is not shown
pub struct Hunk { pub old_start: u32, pub new_start: u32, pub lines: Vec<HunkLine> }
pub struct HunkLine { pub kind: LineKind, pub text: String, pub ends: bool } // ends: with a line ending. Bytes that are not UTF-8 are replacement marks
pub enum LineKind { Context, Added, Removed }
pub struct Frame { pub id: i64, pub name: String, pub place: Option<(String, u32)> }
pub struct Variable { pub name: String, pub value: String, pub reference: i64 } // 0: nothing inside

pub struct ToolCommand { pub program: String, pub args: Vec<String> }  // reusable, unlike std's Command
pub mod frame {
    pub fn write_frame(out: &mut impl Write, message: &impl Serialize) -> io::Result<()>;
    pub fn read_frame<T: DeserializeOwned>(input: &mut impl Read) -> io::Result<Option<T>>;   // None at a clean end
}
pub struct Outbox { /* a queue and a wake-up */ }    // sits in front of the writer thread
impl Outbox {
    pub fn new() -> Self;
    pub fn push(&self, message: ToBackend);          // drops an older unsent Sync of the same path, but never one from before a Request or Close
    pub fn next(&self) -> Option<ToBackend>;         // waits; None once closed
    pub fn close(&self);
}
pub mod content_length { /* the same two functions for LSP and DAP framing, with header and size caps */ }
```

### journal (550): unsaved text on disk

```rust
pub struct Document<Stamp> { pub folder: String, pub path: Option<String>, pub stamp: Option<Stamp>, pub text: String }
impl Journals {
    pub fn new(state_folder: &Path) -> Self;                       // starts the threads that write and sync
    pub fn create(&self, document: Document<Stamp>) -> Journal;
    pub fn recover(&self, folder: &str) -> io::Result<Recovery<Stamp>>; // waits for the disk, so only when a folder is opened
    pub fn wait(&self, patience: Duration) -> bool;                // until all that waits is written
    pub fn finish(&self, patience: Duration) -> bool;              // the same, and then lets go of all journals
}
pub struct Recovery<Stamp> { pub documents: Vec<(Document<Stamp>, Journal)>, pub damaged: Vec<PathBuf> }
impl Journal {
    pub fn append(&mut self, change: &Change) -> bool;             // after an error, does nothing until `replace` succeeds; false if there was no room
    pub fn has_room(&mut self, bytes: usize) -> bool;              // ask before copying a whole text for `replace`
    pub fn replace(&mut self, document: Document<Stamp>);
    pub fn delete(self);
    pub fn error(&self) -> Option<String>;                         // why a crash would lose text at the moment
    pub fn must_restart(&self) -> bool;                            // it has stopped, and needs `replace`
}
```

`Stamp` is a type parameter, so that the crate needs nothing from `protocol`. The interface uses `protocol::Stamp`.

### lsp (650), dap (500), git (350): one tool family each

Each converts an outside tool's output into `protocol` types. Each request gets exactly one answer.

```rust
// lsp
impl Client {
    pub fn start(name: &str, command: &ToolCommand, root: &Path, variables: &Variables, send: SyncSender<ToUi>) -> Result<Client, Failure>;
    pub fn sync(&self, snapshot: &Snapshot);         // opens on first sight, then full-text change
    pub fn saved(&self, path: &str);
    pub fn changed_on_disk(&self, paths: &[String]);
    pub fn close(&self, path: &str);
    pub fn request(&self, id: u64, at: Place, ask: LanguageAsk);
    pub fn stop(self);                               // shutdown, exit, wait 2 s, kill
}
// dap
impl Session {
    pub fn launch(id: u64, adapter: Adapter, launch: Launch, send: SyncSender<ToUi>) -> Session; // at once; answers `id` when it runs
    pub fn has_ended(&self) -> bool;                 // then another program may start
    pub fn request(&self, id: u64, request: DebugRequest);
    pub fn stop(self);                               // terminate the program and what it started, then the adapter
}
pub enum Adapter { Debugpy(ToolCommand, Option<Python>), JsDebug(ToolCommand), Lldb(ToolCommand) }
// git: blocking, run on a worker thread
impl Repo {
    pub fn find(folder: &Path) -> Result<Option<Repo>, Failure>;
    pub fn run(&self, request: GitRequest) -> Result<Response, Failure>;
}
```

- **LSP types are a dozen small serde structs.** `lsp-types` has had no release since 2024, and server output needs tolerant parsing.
- **Diagnostics:** pull from a server that offers it, accept pushes from any. The client joins both lists before sending.
  After an edit it asks again about every open document, except where the server says that files do not depend on each other, as Ruff does.
  What rust-analyzer pushes, rustc found in the saved text. It is moved to where that text is now, by comparing the saved text with the
  newest one: first by lines, then by words. Known limit: if the only word of a problem is replaced, the problem goes
  away until the next save. The same happens if that word is only changed and lines are added or taken out right beside it.
- **An empty list says only what was reported**, such as "ty and ruff report no problems." It cannot say that a file is checked, because a tool also reports none
  for a file that its configuration leaves out. Each report must be about the text on the screen, or it does not count.
  A pull is about the text at the time of the question. It does not count if the text has changed since or the tab was closed, or while the server loads the
  project. When the server begins to load it again, what it reported before no longer counts either.
  A push names the text by a number, and none is used twice, also if the tab was closed and opened again. It is shown only while its text is on the screen.
  clangd skips a text that it knows already, so after a typo and Undo its last report is shown again, or shown at last if it arrives only then.
- **ZLS names no text**, so its report counts for the newest one. After quick typing this can be wrong for a few milliseconds, until the next report.
  Its reports cannot be counted instead: it sends one for each text, but one more when it has built a project whose `build.zig` has a `check` step.
- **Python has two servers.** `language_servers` in `protocol` lists the servers of each kind of file. All of them get the texts, and only the first one is asked questions.
  The last one reformats, because ty cannot. Each is asked for fixes.
  Ruff runs no other program for this, only its own rules with the user's configuration. A syntax error that both find is shown twice, each with the name of its tool. ty alone is not enough:
  it can be missing, and reports nothing for a file that its configuration leaves out.
- **A fix is a rename that the server thought of.** It takes the same checks and the same way into the texts. We do not claim `resolveSupport`, so all six servers send the edits with the list,
  and nobody can choose a fix that turns out to be impossible. Ruff and rust-analyzer would otherwise want a second question, `codeAction/resolve`. Commands are never run.
  | Server | What it needs or does |
  | --- | --- |
  | ty, clangd | Their own problems at the caret, sent back to them |
  | TypeScript | The same. It also sends "Add all missing imports" as a fix, which we leave out: it names no problem that it solves |
  | Ruff | The same, with its `data`: it takes the edits from there. So it is asked only after its report on the newest text. After ten seconds without one it is asked all the same, with no problems at all |
  | rust-analyzer | It sends the fixes of rustc without a version, and they are about the saved text. They count only while that is on the screen, and only if the file is older than the last start of rustc, which it reports as progress: what rustc found before a save can come after it. They do not count if the report names an older version than the newest. If a fix would make a file, as for `mod new;`, it refuses to answer at all |
  | ZLS | It names the fixes for the whole file and does not say which is for which. `fixes` in `lsp` finds those for the caret by their place and name |
- **Outside changes reach the servers**, or their answers about unopened files go stale after, say, a branch switch. ty and TypeScript ignore
  "changed" for a file they have not seen, so `lsp` sends only "deleted" if the path is gone and "created" otherwise.
- **clangd and ZLS are restarted before every rename** (section 2 shows why). They are asked to stop first, so they clean up after themselves.
  The backend keeps the latest snapshot of each open document and sends them again, so unsaved text counts.
- **A rename waits up to 30 seconds for the server to finish loading**, or it would silently miss files. After that it
  fails and says the server is still loading. If the project's configuration is missing or broken, the rename does not wait for the project,
  and a warning says which files it may have missed and how to fix the setup. If the server refuses, its own reason is shown.

  | Server | It is ready when | It warns when |
  | --- | --- | --- |
  | ty | It has started | The `pyproject.toml` above the file is below the open folder and has a `src` next to it. ty does not find `src` then |
  | TypeScript | It has started | Its `custom/projectInfo` names no config file: add a `jsconfig.json`, or `allowJs` to your `tsconfig.json`. For a TypeScript file: add a `tsconfig.json`, or include the file in yours |
  | rust-analyzer | Its status notice says it is quiet | That notice reports a problem, such as no `Cargo.toml` |
  | clangd | It has sent diagnostics, even an empty list, for the newest text of every open document. With a usable `compile_commands.json`, its index progress has also ended | It can find no `compile_commands.json`, or only one that is unreadable or in which no file exists |
  | ZLS | With a `build.zig` in the file's folder or above: it reports "Success". It loads only when asked something, so we ask for references first. If Zig crashed, we make it load again, up to 19 times. Without one: at once | It reports "Failed", or that it cannot find `zig`. Also if `build.zig` has several modules, as `zig init` makes it: ZLS searches only one module of the file, not those that import it |

  The uses of a name wait in the same way, but only ten seconds. Then the list says that some may be missing, because nothing is lost by that.
  clangd and ZLS are restarted for them only if a file that they read was closed or changed on disk since they started, and not before an open rename has its answer.
  Measured: after a tab was closed without saving, clangd named a line that was gone, and ZLS left the file out. A file that changes on disk before the answer is left out and counted.
  A definition is asked for at once. While rust-analyzer loads, it finds none and does not say why, so an empty answer is held back and asked for again: each second, and when the project is loaded.
  If the project covers only a part of the open folder, such as `lib` next to `app` with a `tsconfig.json` each, all but ty and rust-analyzer look no further.
  A warning then names that part. It also comes where nothing is missed, such as with `references` between the two.
- **Known limits of a rename, found by the council:** a server also misses some files without a warning, mostly those that the project's own settings
  leave out: tests outside `include` in `tsconfig.json`, sources missing from `compile_commands.json`, code in an inactive `#ifdef`, a crate in `exclude`.
  ty misses the users of a `src` below the open folder that has no `pyproject.toml` next to it.
  Every editor with these servers has the same limits. Naming all files that still contain the old name was measured and rejected: in our own code, 94% of
  the local names are also in other files, half of those in 25 or more. These limits go in the user documentation.
  If another program puts a different text into a file that is not open and gives it exactly its old time, as tools that restore times do, a rename can
  edit the wrong place in it. ty compares only the time, so it does not notice later either.
- **Known clangd limit, accepted by the owner:** after a type alias changes in a header, files that include it keep their old meaning in clangd's index,
  so a rename can pick the wrong callers. If the new class also has the new name, nothing reports an error. Edited files open as unsaved tabs, so the user can check them first. This goes in the user documentation.
- **A rename applies only to the text it was made for.** `lsp` stamps each unopened file when the answer arrives. The interface compares that with what it
  reads, and one mismatch rejects the whole rename as `Stale`. So does a change notice for any named file while the request runs,
  and a change to any open document, because the answer may be from before it.
  A stamp alone is not enough, because the server may still know an older text than the one on disk: the watcher reports a change after 50 ms or
  more. So the backend looks through the folder before each rename, compares the size and time of every file with what it knew, and tells the server.
  When the answer is there, it compares only the files that the answer names. A second look at all files would not help: a file that starts to use
  the old name after the question is missed just as if it had done so after the answer.
- **Staging uses `git apply --cached`, as `git add -p` does.** Git applies its own filters, so CRLF settings just work.
- **To unstage, we ask Git for the diff that would undo what is staged** (`git diff --cached -R`). The panel shows that same diff with added
  and removed swapped, so each line on screen is one in the patch. From there staging and unstaging are the same: one pure function keeps only the lines
  the user chose, then corrects the start lines of the hunks below, because what was left out no longer moves them.
  A whole change is all of its lines, so there is no second way.
  The diff is recomputed first and must match the stamp the user saw. That also holds for the button for the whole file in the view.
- **Part of a file can need another diff than the whole.** A last line without an ending gets one if a line now follows. A file that keeps some lines is not
  deleted, so that is taken out of the header.
- **From the list, a file is staged as it is now**, because the list shows only names. There is one call of Git for each kind:
  `update-index --force-remove` for files that are gone, `update-index --remove` for folders in the place of a file, and `add --ignore-errors` for the rest. The last one
  stages what it can and still fails if a file is ignored or cannot be read. So after a failure we ask `status` what is really left, sort again because an agent
  may have deleted something, and try up to three times, but not at a lock. 5,000 files with 500 gone, 200 ignored and one that cannot be read take about 1.2 s.
  If a filter that Git requires fails, such as Git LFS when it is not installed, Git stages none of the files. Neither do we: the reason names the file.
- **A file that came into conflict unseen is not moved,** nor anything that was to be moved with it. Staging would tell Git that the conflict is solved.
  If the conflict comes between two tries, only that file is left out.
- **What is staged can be the only copy, so no other file takes it along.** Git cannot keep a file and a folder of the same name: with `folder` it drops what is
  staged of `folder/file`, and the other way round. So `diff-index --cached --diff-filter=d` says which files have a staged version that no commit has. If one of
  them is above or below the file to be moved, and was not chosen too, that file stays, and the reason says what to do first.
  A file is gone only if the system says that there is none. If it may not look, or `ls-files -v` says that Git was told to leave the file alone, it stays too.
- **Git has no diff for a file that it does not follow.** We make one in which every line is new, so that it is shown, and staged only as it was seen.
  To stage some of its lines, `git diff --no-index` says how Git would keep it. If a filter changes the lines, or a setting such as `-diff` hides them, only the whole file can be staged.
- **A commit takes what the panel shows.** `Status` has a stamp of the branch, its commit and what is staged, and `Commit` brings it back.
  Changes that are not staged do not count, and what a hook changes after the check is Git's business. The stamp comes from `diff-index --cached`, which does
  not look at the files in the folder: a slow filter would hold up the check, and an agent could stage something meanwhile.
  Each round asks for the status first and shows it after the diff in front. So a change in between makes the commit fail, and never slips into it.
  The view keeps the stamp of the status that its content came with. If that is not the one of the list, because the view was behind another tab or its question
  failed, there is no commit, and everything is asked again.
- **Between checking a stamp and Git's own lock, another program can still change what is staged.** The gap is one or two starts of Git: about 2 ms,
  and 3 to 4 ms with 20,000 files. A lock of our own would only stop our own program.
- **A commit can be stopped.** Git and its hooks get a process group of their own, because ending only Git leaves the hook running. The group gets SIGINT, and SIGKILL after
  five seconds. SIGINT is what Ctrl+C sends: pre-commit and lint-staged then bring back the unstaged changes that they have put away, but not after SIGTERM. What a shell starts with `&`
  ignores SIGINT, so a hook that leaves such a program behind takes all five seconds. A program with a session of its own (`setsid`) is not in the group and goes on. Windows ends its
  job at once. The hook after a commit can hang too. So we look afterwards: the same branch and last commit mean that there is no new one. If the branch is the same, and its
  last commit has the old one as its first parent, starts with our message and has all that is staged, that is ours. For anything else nobody knows, because agents commit and switch branches meanwhile.
  Git and the hooks write into one pipe, which is always read, and only the last MiB is kept. A stop in the moment in which Git makes a lock can leave an empty `index.lock` or
  `HEAD.lock` behind, as Ctrl+C can (5 of 400 stops within the first 40 ms). On Windows, where Git cannot tidy up, any lock that it holds then stays. Git names the file the next time.
- **A switch to another branch never puts anything away.** Git refuses if a change would be lost, and the user reads which files it names. We never stash, force or merge.
  Git alone would replace files that it ignores without a word, such as a `.env` that the other branch has, so we pass `--no-overwrite-ignore`. It would also leave commits behind that
  no branch has, if a single commit was checked out. Then we refuse, and a new branch keeps them. During a rebase that is no help, so Git's own refusal comes first.
  With `submodule.recurse` Git would overwrite what nobody has added in a submodule, so a switch never goes into those. A name always stands behind `--` or `=`, so it is never an option.
  Stopping works as for a commit. But a switch writes the files first and the branch last, so after a stop, or if a filter fails, some files can be those of the other branch.
  The window says that this may be so, unless Git ended with 1. Then it has refused before it touched a file.
- **A switch and everything of ours that writes files of the folder take turns.** Git looks only at its start whether a file would be lost, and could replace what we write after that.
  So `Turns` in the backend puts a switch in order with saves, with new, renamed and trashed files, and with files that come back from the history. What writes gets its turn with the request, and a switch when Git begins with it: Git can be busy with
  a commit whose hook takes minutes, and no save waits for that.
  For the window, a save that waits is a save like any other slow one. Reading and Stop do not wait. Questions to the history wait behind a file that comes back.
  A closing window stops the switch and stays until the saves are done. If the window crashes and a hook ignores Ctrl+C, the backend ends before the save, and the text is in the journal.
- **What needs the network has a worker of its own.** A server can take minutes, and the status, the marks and a commit must not wait for that. Git itself allows both at once, because a
  fetch writes only objects, remote branches and `FETCH_HEAD`, and each ref has its own lock. A pull is two requests of the window: `Fetch` there, and then `FastForward` on the worker that
  does all else for Git, in turn with what we write. What can happen between the two: after a commit both sides have commits, and nothing changes. After a switch the answer is `Stale`.
  A push sends the last commit as it was when Git began. The numbers of the panel can be old until the next question. After a push in a terminal, that is when something else changes or the window gets the keyboard.
- **A pull only goes forward.** `git merge --ff-only`, without what `branch.*.mergeOptions` adds: `--squash` or `-s ours` there would undo it. It also gets `--no-autostash`, and
  `--no-overwrite-ignore` as a switch does. Before the first commit, Git ignores that option and replaces the files. So then a switch to a new branch of the same name does the work.
  Git counts the commits of both sides first, so the numbers are those that it decides by. `merge` also ends with 1 if it could write only some files. So only its own words, where it prints them, tell that it
  has refused before it touched one: filters and hooks can print the same later. In all other cases the window says that some files may be new.
- **A pull only goes on to what its own fetch has brought.** Git calls a fetch a success also if the branch is gone on the remote or left out by the settings, and the pull would end at
  an old commit. So the line of `FETCH_HEAD` that is for merging must be there, and be the commit of `@{upstream}`. Only `@{upstream}` is ever pulled, because another Git can write `FETCH_HEAD` at any time.
  If another Git fetches between the two requests, the pull goes on to that newer commit, as `git pull` would a moment later.
  What a branch follows is read from `branch.*.remote` and `branch.*.merge`, because in a clone of a single branch Git's status does not know it. There the pull gives the reason.
- **Without trust, nothing goes on over the network.** If the folder or the trust changes, a fetch, a pull or a push is stopped as with "Stop", and the window says why.
- **A push names both branches in full** and never begins with `+`, so nothing is forced and no name is an option or a tag. `--no-follow-tags` keeps tags here, because one that is public cannot be taken
  back, and `--no-recurse-submodules` leaves submodules alone. The table at `target` in [`push.rs`](../crates/git/src/push.rs) says what goes where. A branch made from `origin/main` follows that, but is not pushed into it:
  the window asks for a branch of its own name there. Only `push.default=upstream` says that the user wants the other. Whoever pushes to another remote than they pull from
  (`remote.pushDefault`, `branch.*.pushRemote`) has set that up, so nothing is asked and nothing set.
  With `push.default=nothing`, `remote.*.push`, `remote.*.mirror`, several addresses of one remote or several `branch.*.merge` a push means something else than this branch, such as `refs/for/main` of Gerrit. Then the window refuses and points to the terminal.
  The question names the branch and the place, and no other branch is ever pushed after it and nothing to another place, whatever has changed meanwhile.
- **Nobody is asked for a password.** `GIT_TERMINAL_PROMPT=0`, no askpass program, and `BatchMode` for SSH, put first in the user's own `core.sshCommand` or `GIT_SSH_COMMAND`. Another program than `ssh` or `plink`
  is left as it is, because nobody knows its options. An unknown host key ends it too. Credential helpers still run, and the one for Windows opens a window of its own. For the usual reasons, a sentence
  before Git's own says what to do. Names and passwords in addresses are taken out of everything that is shown.
- **A clone needs no trust, because nothing of the repository runs.** Git starts filters and hooks only if the user's own settings name them, as Git LFS does for its filter, and never the hooks in the clone that a relative `core.hooksPath` leads to. Submodules are left out.
  Git starts at the root of the disk, so no repository around the new folder has a say. Only addresses of three forms are taken, because Git would run a program for some others, such as `ext::`.
  It works in a private folder that is renamed at the end, so nobody meets a half of it, and a clone that is whole is never deleted.
- **Only silence on HTTP has a limit:** less than one byte a second for five minutes. Git would wait for ever. SSH has its own settings for that, and the user has "Stop" for all.
- **A change is a run of removed and added lines.** Git puts edits with up to six unchanged lines between them into one hunk. We cut that hunk between
  the edits, but only to show them. For staging it stays whole, because Git takes a hunk without lines below its edit for the end of the file.
  `-U0` is no way to get single edits. Without unchanged lines around the edits, Git staged
  something else in 19 of 2,000 random files. A diff of more than 100,000 lines is not shown, so it is not cut either.
- **The user's Git settings must not change what is staged.** Always run at the top of the work tree, with
  `--literal-pathspecs -c diff.suppressBlankEmpty=false -c diff.autoRefreshIndex=false diff --no-ext-diff --no-textconv --no-color --no-renames --no-relative --submodule=short --src-prefix=a/ --dst-prefix=b/ --inter-hunk-context=0 -U3`
  and `apply --cached --whitespace=nowarn`. `GIT_DIFF_OPTS` is removed from the environment, because it overrules `-U3`.
  Commits run without `--literal-pathspecs`: Git passes it on to hooks, where a pattern such as `'*.py'` would then find nothing.
  A diff must not lock the repository, and `GIT_OPTIONAL_LOCKS=0` alone does not stop that; `diff.autoRefreshIndex=false` does.
  `status --no-renames --untracked-files=all` shows a rename as a deletion and an addition, each staged on its own.
  File-mode changes are left out of a hunk patch, and a file that became a link is staged only whole. Whole files, also new and binary ones, are staged with
  `git --literal-pathspecs add` and unstaged with `git --literal-pathspecs reset`. (`update-index` is faster with thousands of files, but it also adds ignored ones.) If a folder took the place of a deleted file, `git add` would also stage
  what is in the folder, so there it gets `-u`, which stages only what Git already follows.
- **Marks compare the disk with the last commit in one step** (`git diff -U0 HEAD`). Adding up the unstaged and the staged diff would need line numbers
  moved from one to the other. Before the first commit, Git's empty tree takes the place of `HEAD`.
- **Undoing one change compares with the last commit, as the marks do.** It edits the text and leaves what is staged alone, so a staged part cannot be lost.
- **Undoing a whole file goes back to what is staged, as `git restore FILE` does.** So only what the list shows under "Changes" goes. But we do not let that program write:
  it takes whatever is there by then, and deletes a folder that has the name of a deleted file. `git cat-file --filters` gives the same bytes, with line endings,
  encoding and filters, and our own save puts them in place only if the file, its diff and those bytes still have the stamps of the question.
  The file's stamp is needed besides that of the diff, because a filter can hide from the diff what would be lost, such as the outputs of a notebook.
  The right to run the file is set after that, only if it has changed.
  The history has to record the text before the question and again after it, because another window can clear it in between. Then nothing is written.
- **js-debug's child session stays inside `dap`.** The rest of the program sees one session.
- **js-debug shares a process group, or a job on Windows, with its program,** and its own number stands for both, because it never says which
  process it started. So the program ends even if js-debug has crashed or is frozen. For the other two, the program has a group of its own.
- **Known js-debug limits:** it leaves an empty folder in the temporary folder at each start, and its socket too if it is killed by force. The path of that
  socket must fit into about 100 characters, so JavaScript cannot be debugged with a very long `TMPDIR`.
- **`dap` answers a list of breakpoints that it has already sent by itself.** js-debug would say that none of them has a place. The interface may
  send a list as often as it likes, and need not know what the debugger has.
- **The adapter follows the program:** `.py` uses debugpy, JavaScript and TypeScript that Node can run use js-debug, `.jsx` and `.tsx` are refused, anything else uses lldb-dap.
- **An error that the program does not handle pauses it.** debugpy and js-debug have a filter for that. For Rust, lldb stops at the first instruction of the function `rust_panic`,
  which every panic goes through, so one that the program catches pauses it too. `sys.exit(3)` is such an error for debugpy, and is let go on.
- **What is typed is evaluated as `watch`, and a name as `hover`.** With `repl`, or without a context, lldb-dap takes its own commands, such as `platform shell`, and debugpy answers with a traceback of its own code.
  But `hover` protects nobody: js-debug runs even calls and assignments with it. So `Value` carries a list of names, and `dap` refuses anything else. Properties and getters still run, because no adapter says which name is one.
- **lldb takes `.` or `->` only where it fits.** So `dap` tries both for each name on the way, also in Rust and Zig. Inside a longer expression it reads `pair.0` as `pair` and the number `.0`, and would answer with a wrong value. So that is refused there, and `pair.__0` works.

### backend (500): `pub fn run(input: impl Read, output: impl FnMut(&ToUi) -> io::Result<()> + Send + 'static) -> io::Result<()>`

`output` writes a message to the pipe. `app` provides it, so that it also sees which program is being debugged.

One dispatcher thread, one worker for Git and one for what it does over the network, one per tool. At end of input it stops its tools and returns within five seconds, even if a worker is stuck.
One file each for language, Git, debug and history requests.
Each opened folder that is recorded has a thread of its own for that. The end of the backend does not wait for it.
Each language server has a thread of its own. One that ended is started again for the next text or question, but not after three in a row that answered and reported nothing.
Each terminal has a worker that never waits for the window and a thread that sends its output. A Unix socket or a Windows channel wakes the worker.
Only Unix needs registration before the shell runs. On Windows the backend first puts a private console host in a job of its own.
At most 256 KiB or 16 output messages may be unconfirmed. Then reads pause until the window sends `Parsed`. Stop still wakes the worker.
On Windows the host waits for a quarter of a second of quiet after shell exit. If output continues for a second and programs remain,
the worker closes the console as on Stop, giving them a second to save. It warns that the last output may be missing.
Neither reading limit counts time waiting for the window.
On Unix the worker reads while ending the session, then allows up to 1 MiB more in case another session keeps the terminal open.
Its bytes are a list of numbers in the JSON. Base64 would be shorter, but it is another dependency, and has text that is wrong. On Linux `seq 1 2000000`, 17 MB, takes 0.8 s, and the backend grows by less than 1 MB.
One program is debugged at a time. A second start is refused, because the user may be looking at the first; `Stop` and then `Launch` start it again.
Another folder, or the end of the backend, ends the program, also while it is still being started.
`Run` starts the program without a debug adapter. Their own `noDebug` was tried: js-debug still attaches to Node and never learns the exit code, and lldb-dap holds the
program and pauses it at a signal. Python and Node print into a pipe, as under their debuggers, and a built program prints into a terminal of its own on Unix.
The backend watches the open folder except what tools write for themselves: `.git`, `.cache`, `.zig-cache`, and any `target` holding the `CACHEDIR.TAG`
file that Cargo puts there. In a trusted folder it also watches three folders of Git without what is below them, wherever they are,
and on Linux `.git` in the open folder, where a repository may be in the making. It tells
`GitChanged` when `HEAD`, `index`, `logs/HEAD`, `FETCH_HEAD` or `reftable/tables.list` was written. Asking again when the window gets the focus would not be enough:
a commit whose hook ends after the user came back changes no file of theirs. If the watcher reports lost events, the language servers are restarted,
and `ChangesMissed` makes the interface read everything that is open again. It also does so whenever its window gets the keyboard, because the system
says nothing at all about some disks in the network.
If the system's watch limit is reached, a lasting warning says outside changes may be missed.
Tools are found on `PATH` (including `.cmd` files on Windows), or through an optional `tools.json` in the user's own settings folder,
never the opened folder. That is also so for debugpy and ty.
macOS apps do not inherit the shell's `PATH`, and js-debug is not on it.

**Environments.** `environment.rs` alone decides which Python belongs to the open folder: that of the environment in which superedit was started
(`VIRTUAL_ENV`, if it is absolute), or else of `.venv` in the open folder, or else the user's own. A `.venv` further down does not count, so another tab never means other tools.
The debugged program runs in that Python, and it and ty get `VIRTUAL_ENV` and a `PATH` that begins with the environment's programs. debugpy itself stays in its own Python.
Ruff gets nothing, because it neither runs Python nor looks for libraries. If the environment is broken, the user is told, and ty and the program do not start:
another Python would only fail later, for a reason that is hard to see. Only files are looked at. No program is started to find out.
A folder with a `:` in its name cannot be on `PATH`, so there a Python that the program starts by name is the one of the user.
An environment that conda made has no `pyvenv.cfg`, and ty refuses a `VIRTUAL_ENV` without one, so for that one the variable is `CONDA_PREFIX`.
ty is started again if `.venv` comes or goes, or if its `pyvenv.cfg` or the real folder of its libraries is another one, also behind a link. ty looks for that folder only when it starts, and superedit compares when something in the open folder has changed.
If the same environment is made again so fast that nobody saw it gone, ty hears of the new files, and that is enough. A program that runs keeps what it has.
What the user chose in the bar comes first, for Python, Rust and Zig: a Python environment by its folder or its `python`, a Rust toolchain by the name that rustup
knows, a Zig by its path. A path that is not whole counts from the open folder, and `~` is the user's own folder. A chosen `python` is used exactly as named once it says that it is a Python, and
a Zig that cannot be asked for its version is not handed to ZLS. No program is run to name a Python environment: without one, the server and the debugger each
find a Python of their own, so the bar says "no environment". The interface keeps the choice by folder and language in `environments.json` of its state folder
and sends it with the open folder. A choice that cannot be used is never replaced: the server and the program do not start, and the reason says how to choose again.

### ui (3,000) and app (300)

```rust
// ui
pub struct Link { pub outbox: Arc<Outbox>, pub receive: futures::channel::mpsc::Receiver<ToUi> } // ends when the backend does
pub struct Options { pub folder: Option<PathBuf>, pub state_dir: PathBuf, pub smoke: bool }
pub fn run(connect: impl Fn() -> io::Result<Link> + 'static, options: Options); // calls connect again after an end, at most 5 times a minute, then offers a Restart button
```

`ui`: editor element (rendering, input, mouse), highlighting, tabs and tree, problems and completion, Git panel, debug panel
and document. Views hold no logic that can live in `text`. `app`: arguments, and `connect`, which starts a backend and its two pipe threads.

**A terminal** also has a thread in the window's process. It keeps the rows and makes a picture of them to draw, so the window does not wait for it.
Only a paste does, usually for about a millisecond and never for more than 200, because it has to know what the program has asked for last.
A program can fill only so much memory. A million cells of plain text take 25 MB, and about 160 MB if each has eight accents.
100 MB of output take about 2 s, and a picture of 200 × 60 cells takes 0.25 ms (2026-12-26).

**Highlighting** is one `ui` module using tree-sitter and each grammar's own query (C++ also uses C's). Every `Change` moves the old
syntax tree at once, so colours follow the text. One reparse per document runs on a thread of its own. If the text changed meanwhile, the result
is dropped and a new parse starts. After five seconds without a change, a new thread parses all of it once more and the old one ends, because memory
that a thread has freed stays with it, and a new tree is built in the holes of the old one: 600 letters in 100,000 lines of `x = 1` then need about 200 MB
instead of 850. The C library of Linux must also give each thread an area of memory of its own. By default it makes as many as there are processors, so some
reading thread shares one with the window, and the space of its tree stays: 100 to 400 MB after some rests. So on Linux `superedit` starts itself again,
in the same process, with a setting for more areas. That takes 2 ms. The backend and what it starts do not get the setting.
Nor may the window free anything that a reading thread allocated: it would keep those few bytes, and with them the space of the tree before them. So that
thread waits for work at a channel of the standard library, not at one of GPUI, where the sender frees what the waiting thread wrote.
A result for a closed tab has nowhere to go. Only the nodes in and around the visible lines are queried.
Markdown has a second grammar for the inside of a paragraph. Over all of a 1.1 MB file it took 84 s, so the window reads only the paragraphs in view, and keeps
the colours of the last ones by their text. Each script or style in a page has a tree that counts from its own start, not one with tree-sitter's included ranges:
those count from the start of the document, so a key at the top would have to change each of 10,000 trees. Now it only moves 10,000 pairs of numbers (2027-01-02).
YAML's grammar ends the program if more than 253 levels are open, so such a file is not given to it. A crash in a C grammar
would end the interface; the journal means that at most the last moment of typing is lost, or what was typed while the disk is stuck.

**Cleanup: ask, then force.** When the backend stops or dies, its tools see their input close, and most then exit by themselves, along with what they started.
The debugged program's group is killed at once, if it is still running (`DebugStarted` without `DebugEnded`) and its first program is not
known to be in another session. The same goes for the group of a commit (`GroupStarted` without `GroupEnded`).
After two seconds we kill whatever is left of the backend's own group, which holds the tools. If the
backend died, `app` does this, and a new one can start meanwhile. It collects the dead backend's exit status only afterwards, so the
group's number cannot be reused by a stranger. If the interface died, the backend does it as its last act.
A backend that was asked to end cleans up itself, so nobody waits after its end. If it is still there after four seconds, it is killed too.
On Windows a kill-on-close job holds every descendant, so ending the job is enough. It is ended at once, because there tools inherit the backend's
output, and `receive` could not end before they do. What can escape on Linux and macOS is listed in `cleanup.rs`.

## 5. Dependencies

| Need | Choice |
| --- | --- |
| Interface | `gpui` and `gpui_platform` =0.3.0, `futures` (already in GPUI's tree) |
| Text | `ropey` 1.6.1 without default features, plus `cr_lines` and `simd`, so its lines are exactly LSP's |
| Cursor movement | `unicode-segmentation` 1 |
| Finding text | `regex` 1 (already in GPUI's tree). It has no expression that takes forever, but the time can grow with the square of the length of a line: `,(.*zzz)?` took 2.9 s on one line of 256 KiB. So it runs off the window's thread, and a search that nobody waits for ends at the next line or match |
| Rules for the indentation | 200 lines of our own, which make an expression for `regex` of each glob in an `.editorconfig`. `ec4rs` (Apache 2.0) tries all possibilities: 24 times `{a,aa}` took it 1.3 s, and each further one doubles that. `ignore` and `globset` have no `{1..3}`. The worst file of 256 KiB, the most that is read, takes about a second, off the window's thread |
| Which characters a name can have | `unicode-ident` 1 (already in GPUI's tree) |
| Highlighting | `tree-sitter` 0.27 and the published grammars for Python, JavaScript, TypeScript, HTML, CSS, Rust, C, C++, Zig, JSON, TOML, YAML, Markdown and shell scripts, all under the MIT licence |
| Messages | `serde` 1, `serde_json` 1 |
| Comparing two texts | `similar` 3 without default features. It needs no other crate, and stops looking after a given time. `ui` uses it too, to find the lines of breakpoints again |
| File addresses | `url` 2 |
| Finding files | `ignore` 0.4, which reads the rules of Git without Git |
| Moving files to the trash | On Windows and macOS `trash` 5.4.2 (MIT), which asks the system. Its authors have ended the work on it. On Linux our own rename, because there the crate copies a file to another disk and then deletes it. `jiff` 0.2 (MIT or Unlicense), which GPUI brings too, gives the local time for the note |
| Watching | `notify` 9. Version 8 does not notice when Windows loses events, because it ignores the empty report that says so |
| Session or Windows job for the backend | `process-wrap` 11. The standard library has no jobs, and its `setsid` is unfinished |
| Waiting for Windows test programs and hooks to release files | `win32job` 2 lists the job members and `winsafe` waits on their process handles |
| Killing groups of programs, and noticing a dead one without freeing its number | `rustix` 1, on Linux and macOS. The standard library can do neither |
| Starting a shell in a terminal, and the rows that its programs print | `alacritty_terminal` =0.26.0 without default features (Apache 2.0) |
| A terminal for what a built program prints | `rustix-openpty` 0.2, which `alacritty_terminal` uses too |
| How many cells a character fills | `unicode-width` 0.2, which `alacritty_terminal` uses too, so both agree |
| Asking for the session of a program | `nix` 0.32, which `process-wrap` uses too. In a container the answer can be 0, and `rustix` cannot return that |
| Tests only | `proptest` 1 |

Development only, never shipped: Lean, `cargo-llvm-cov`, `cargo-mutants`, `cargo-fuzz`.
Standard library for the rest: atomic save, locks, threads, channels, state folder, hashing, errors.

## 6. Traps, each pinned by a test

- **Positions:** accents, emoji, combining marks, byte order mark, all three line endings. Never panic, never split a character.
- **Line endings:** bytes outside an edit never change. Enter uses the file's own ending. The caret never sits between CR and LF.
- **Many cursors:** selections stay sorted and disjoint. One keystroke with many cursors is one undo step, and so is one input-method composition.
- **Size:** paste into many cursors, rename and recovery at exactly 8 MiB and one byte over.
- **Typing during a save:** the older save is confirmed, then the interface is killed: the newer text comes back. The same with the backend killed before it answers.
- **Journal:** including edits with many cursors, cut at every byte, recovery gives a text that was once on screen, or nothing if the header is cut.
  The same after random orders with writes that are stuck, slow or refused. A stuck disk is a pipe that nobody reads: typing goes on, the user is told, and once it is read everything arrives and the message goes.
- **Queued messages:** snapshot, rename, snapshot with a blocked pipe still gives the rename the first snapshot.
- **Stale answers:** a completion, definition or rename for an old version, or for a closed tab, is dropped. Diagnostics may be old; they only decorate.
- **Rename:** real servers, including Rust's shorthand fields, `r#type` and Zig's `@"odd name"`. Files changed, created or deleted on disk just before are treated as they now are, for all five servers. So is a rename straight after opening a large project. A file changed between the answer and reading it rejects the rename. A file whose tab was opened, edited, saved and closed is still renamed. Unsaved uses in ten other open tabs are renamed too, for all five servers. A JavaScript folder without a config file, a C folder whose `compile_commands.json` is missing, empty or unreadable (also with ten unsaved tabs), and one with a broken `build.zig` get an answer with a warning, not a wait. `build/compile_commands.json` and a `build.zig` below the opened folder count as found. All files change or none. Unopened files open as unsaved tabs, so nothing is written silently. Links are resolved before checking that a file is inside the folder. File creation and deletion are refused.
- **Save:** resolve links. If the disk already holds the text, report success. If the stamp is not the expected one, or a link stands in the resolved place by now, report a conflict before anything is created. A file grown past the size limit is an error. Otherwise write a temporary file beside it, never open to more people than the old file, keep the group and permissions, sync, look at the file again in the same way, rename, sync the folder on Unix. After any error, such as a Windows sharing violation, start again from the links for about a second. If the group cannot be kept, group and others get only the rights that both had. Hard links are broken by the rename, and a small race with other writers remains; `save.rs` documents these and the other limits.
- **Outside changes:** a clean buffer reloads as an undoable edit. A changed one shows a conflict and is never overwritten without a choice.
- **Staging, both directions:** repeated identical blocks with an earlier hunk left out, single lines on their own, missing final newline, CRLF, spaces, leading dashes, wildcard characters in names, mode changes, added and deleted files, renamed files, and hostile user Git settings. The diff must be one whose forward and reversed hunks differ.
- **Windows addresses:** drive-letter case, `%3A`, network paths, spaces, `#`.
- **Hostile tool output:** size caps on headers and bodies. Bad JSON, bad ranges or duplicate answers stop that tool, not the backend. Unknown server requests get `MethodNotFound`.
- **Highlighting:** after random edits, an incremental reparse gives the same colours as a fresh parse.
- **Cleanup:** after killing either process, no server, grandchild, adapter or debugged program survives five seconds. Cases: a frozen debugger whose program ignores polite signals, and a backend killed during a long `cargo check`.

## 7. Lean

Lean is a development tool. It checks our algorithms while we build and in CI. It is not shipped, not linked, and not needed to
compile, install or use superedit.

Core Lean 4.37.1, no Mathlib. Text and files are lists; definitions are executable. Only algorithms where a mistake loses or corrupts work.
`State` holds text, undo and redo stacks and a version. An invalid edit leaves it unchanged, and so does one that inserts and removes nothing.
`Covered` includes both ends, so carets count. `Selected` is about characters, so it leaves out the end. `Before` is strict, so equal carets must merge.

```lean
theorem undo_exact (h : Valid t es) : apply (apply t es) (invert t es) = t
theorem undo_all (ops : List Op) : (undoAll (run (start t) ops)).text = t                 -- milestone 2
theorem normalize_disjoint (ss : List Sel) : (normalize ss).Pairwise Before
theorem normalize_covers (ss : List Sel) (p : Nat) : Covered (normalize ss) p ↔ Covered ss p
theorem normalize_selects (ss : List Sel) (p : Nat) : Selected (normalize ss) p ↔ Selected ss p
theorem recover_exact (ops : List Op) : replay (journal t ops) = (run (start t) ops).text
theorem cut_hunks (h : Hunks old (gs.map whole)) : Hunks old (gs.flatMap cut)
theorem sides_of_ordered : oldLines (ordered first olds news lines) = olds ++ oldLines lines ∧ … -- and the same for the new ones
theorem stage_exact (h : Hunks old (gs.map whole)) : gitApply old (select choice first gs) = some (rebuild old choice first gs) -- milestone 6
```

`gitApply` puts each hunk at its new start line, as Git does, so a wrong shift breaks the proof. It gives `none` if the hunk's old lines
are not there, so the `some` says that Git never has to look for them elsewhere. Git's rules for the top and the end of a file are not in it;
a test tries them on every file of up to three lines. `rebuild` is written separately:
it walks the old file and puts in exactly the chosen lines. `Hunks` requires ordered, separate ranges whose old lines match the file,
and each new start equal to its old start plus the net lines added by the hunks before it.
`cut_hunks` says that cutting the hunks of a correct diff gives a correct diff, so the numbers of the lines that the user sees are right.
`sides_of_ordered` says that putting new lines beside the old ones whose place they take neither loses nor changes one.
One theorem serves both directions because Git reverses the diff.

**Tie to Rust:** `lake exe oracle` runs the same definitions the theorems describe. On Linux CI a property test sends 10,000 random
editing sessions, 10,000 sets of selections and 10,000 choices of lines through both and requires equal answers. CI fails on `sorry` or
a new axiom. Before merging, a planted off-by-one must be caught.

**Not covered:** that Rust equals the model beyond those samples, joining edits into one undo step, ropey, UTF-16 conversion, JSON,
disk behaviour, threads, GPUI, Git's fallback search when a hunk does not fit, and the tools.

## 8. Tests and review

The [spec](spec.md) sets the rules. This is how they are met.

| Check | Runs | Passes when |
| --- | --- | --- |
| Tests | Every push, three systems (Ubuntu and macOS on ARM and Intel). The Macs are paused until phase 1 is about to end | All pass |
| Coverage | Every push, results of all systems merged | At least 95% of lines in each crate; each exclusion is explained in the PR |
| Mutation testing | Sample on pull requests and a full sweep on pushes to main, only on changed code, Linux | Surviving mutations are caught by a new test or explained in the pull request that follows up |
| Fuzzing | Two minutes per target on every PR, one hour each night, Linux | No crash, hang or broken property |
| Lean | Every push, Linux | Proofs build and 10,000 cases agree |
| CodeRabbit | Every PR | Finished on the latest commit, each finding fixed or answered |
| Council | Every PR | 9.5 or higher from each member, and no fault that a user could meet is open |

Fuzz targets check a property, not just survival: frames and `content_length` (what is written is read back), lines (cut in the same places as by the standard library), LSP and DAP replies (every range is valid
or refused, and no problem is lost because of the name of its rule), Git diffs (a parsed diff prints back the same raw bytes), journals (recovery gives a text that existed), file addresses (round trip), and editing
sequences (same result as a plain `String`, and undo returns to the start). The interface is tested through GPUI's own test window with real
keystrokes and mouse events, and the assembled program by scripts that start it.

## 9. Pull requests

Every test runs on Windows 2025, and on Ubuntu 26.04 and macOS 26, both on ARM and Intel, unless it says otherwise.
One exception: GitHub's Intel Mac cannot open a window, so the ARM Mac opens the window of the Intel version.
The Macs are paused since 2026-12-24, because GitHub often has none free. They come back, and must pass, before phase 1 counts as done.

| PR | Needs | Passes when |
| --- | --- | --- |
| 1 Foundation: workspace, all of `protocol`, the data types of `text`, CI with every check above except Lean, `.coderabbit.yaml`, AGENTS.md, `docs/tour.md`, licence | | A real window draws a second frame; damaged and oversized frames return errors |
| 2 text | 1 | 10,000 random edits undo to the original and redo to the end |
| 3 git | 1 | Random files and choices of lines match real Git in both directions; part of a file is committed |
| 4 lsp | 1 | A hostile fake server, then one script against the five real servers that are asked questions. Ruff's problems have a test of their own |
| 5 dap | 1 | A fake adapter, then a breakpoint with variables in all six languages |
| 6 backend | 1 | Save, watch, conflict and trust over in-memory pipes; killed mid-save leaves the old or new file |
| 7 editor | 2 | Typing, input methods, mouse, colours. 100,000 lines: 95% of our layout and paint times under 16 ms, measured on Linux in release |
| 8 Lean (Linux) | 2, 3 | Proofs build, oracle agrees, planted bug caught |
| 9 app | 6, 7 | Kill either process while typing and while saving: all text is there that was typed more than 50 ms before (100 ms in CI), nothing is left running |
| Look and feel: several, listed in [look.md](look.md) | 9 | See there |
| 10 language, 11 Git and 12 debugger panels | 4, 3, 5, 9 and the new look | Milestones 5, 6 and 7 through the real program |
| 13 release | 10, 11, 12 | Packaged builds pass PR 9's test |

Two to six run in parallel, as do ten to twelve. A panel PR is two tasks, one per crate: one file in `backend` and one in `ui`.
PR 6 and PR 7 create those files as stubs and register them, so panel PRs share no file.

## 10. Likeliest failures

1. **Works on Linux, broken elsewhere.** Every PR runs on all three systems, and from PR 7, when there is something to see, uploads a screenshot. CI cannot judge feel or input methods, so someone should try a real Windows machine before release. Nobody on the project has a Mac: the release notes say that no person has tried the macOS version yet, and ask for reports.
   Nor has anyone tried GNOME on Wayland, which leaves the title bar to us. Ours was tried in KWin with its own decorations turned off: moving, resizing at every edge and corner, and all buttons.
2. **Crates pass alone and fail together.** The protocol lands first. The kill test lands before any panel, and every later PR must pass it.
3. **The editor is underestimated.** It starts as soon as `text` merges and builds on GPUI's Apache-2.0 input example, with notices kept.
