# From a first build to a polished editor

superedit is no longer a minimal product. It should be highly polished, as good as a tool that people gladly pay for, and it stays free and open source.
This plan joins two things: what the three council members ran into when they used the program, and what the owner wrote on 2026-12-24 about the phases to come.
The [spec](spec.md) names the six phases, [design.md](design.md) says how things are built, and [look.md](look.md) how they look.

**What polished means here:** what is there works fully, fast and without surprises. It does not mean many features that are half done.

There are three finish lines:

1. **The shell is done** (phase 1): languages, Git and the debugger work in the window, and "Solid" holds.
2. **Ready for every day** (first half of phase 2): the owner can work in superedit all day. They do so for five days in a row and note each time they had to go back to another editor, and why.
3. **First public release** (end of phase 2): those notes are dealt with, and so is the rest of this page up to "Later phases".

Each row below is one or more small pull requests. A pull request that adds a key also adds it to the table in [look.md](look.md).

## Phase 1: the shell

What section 9 of [design.md](design.md) lists, except for the release, and then "Solid". The Macs come back in CI before this phase counts as done.

| Part | What comes |
| --- | --- |
| Typing | Enter goes a level deeper after a bracket, closing brackets and quotes, `#` comments, Home stops at the first letter, the matching bracket is marked |
| Languages, Git, debugger | Milestones 5, 6 and 7 in the window |
| Solid | Less memory for large code files. Typing that never waits for the disk. Saves that come before other work, say when they take long, and offer Retry and "Save as" when they fail. Long lines drawn around the caret. Binary files are not edited, and files over 8 MiB open for reading only. Open files are read again after changes were missed. Messages in plain words, a question of trust that names the folder, a box for a sign that no font has |

To save a rewrite later, these parts follow a few rules that cost nothing now:

- The view of differences takes two texts and buttons. It does not know about Git, because conflicts, local history and the changes of an agent will use it too.
- The panel with a program's output is a part of its own, because tests will use it. It shows plain text up to a limit.
- Panels name a document by its path, never "the tab in front", because two can be in front once panes are split.
- With long lines, a row on the screen becomes a part of a line. Soft wrap needs the same.
- A problem keeps the name that its tool gives to the rule. Quick fixes and the merging of reports need it.
- Everything that starts a program for a folder goes through one check of trust. One test opens a hostile folder in the real program and sees that nothing starts.

We do not build ahead: no crates, message fields, empty columns or general frameworks for something that no feature uses yet.

## Phase 2, first half: ready for every day

| Part | What comes |
| --- | --- |
| Local history | A private Git store in our own folder takes a snapshot when a trusted folder is opened, when its files come to rest, and before our own large changes. Earlier versions and deleted files come back through the view of differences. The project's own Git never notices. What Git ignores is left out, so secrets are not copied, and the user is told so. It has limits on age and size, and can be cleared |
| Place | The last folder, its tabs and carets, the sizes of the window and the panel, and the size of the text come back. Recent folders, with the worktrees of one repository together. "Open folder" also while one is open. `superedit file:12`, also into a window that runs already. Whoever trusts a repository can include its other worktrees, which is off at first |
| Files | New file and folder, rename, delete to the trash and copy the path, in the tree and by keyboard. Typing a name finds it, the row of the open file is chosen, and what Git ignores is dimmed. An empty folder offers a new file. Colours for JSON, TOML, YAML, Markdown and shell. TypeScript |
| Moving | Find and replace, go to file with the recent ones first, go to line, search in the whole project |
| Changed outside | A comparison when a file has changed on disk, because agents do that all day. A Git hook that hangs can be stopped, and what it prints is kept only up to a limit |
| Code | The message and the documentation at the caret, where something is used, reformat. A slow question can be cancelled, and a server started again |
| Environments | One place finds the right Python environment, Rust toolchain, Zig version and C or C++ build settings. Servers, debuggers, tests and the terminal all ask it. The window shows what was found, and the user can choose another |
| Tests | Run all, one file or one test, run the failed ones again, debug one. Results beside each test for Rust, Python and JavaScript, and for the whole run in C, C++ and Zig. A run that found no test is not a success |
| Tools for agents | `superedit mcp`, a server for T3 Code and other programs that run agents. It answers for the copy of the code that the agent works in. First problems, uses and "show the user this line", then rename. An answer says what was not checked. A change to the user's own copy needs the user's consent. The number of language servers that run at once is limited |
| Terminal | A shell in the panel at the bottom, in the project's environment. It starts only when the user asks, and after a restart no command runs again. Copy, paste, scrolling back, and a click on `file:12`. Full-screen programs work on all three systems |
| What ran | One list of the programs that superedit has started and the addresses it has spoken to |

The rows before "Environments" can be built side by side. Environments come before tests. The tools for agents use "Code" and `superedit file:12`.
The terminal is the largest risk, above all on Windows, so a small trial of it comes first and the terminal itself last.

## Phase 2, second half: up to the public release

What the owner noted comes first. Then, unless those notes say otherwise:

| Part | What comes |
| --- | --- |
| Git | Push, pull without a merge, branches, staging single lines, undoing one change from the margin |
| Debugger | Arguments for the program, evaluating an expression, running without the debugger, pausing, attaching to a program |
| Language | Quick fixes, Ruff, hints for parameters, completion and checks for HTML and CSS, the colours of scripts and styles in a page. Indentation from `.editorconfig` |
| Window | A start screen with the recent folders, "Open", "Clone" and "New", from which nothing in a folder runs. A list of all commands, which also fills the menu on macOS. A scrollbar with marks for problems and changes. Soft wrap, split panes, and one small page of settings once there are enough to need it |
| Access | Everything by keyboard. A screen reader reads the line of the caret, the tree, the tabs and the questions, tried on Linux and Windows. Nobody on the project has a Mac, so there it stays untried |
| Release | The final name, chosen before anyone else gets a build. Installers, an icon, a short guide for users with the known limits, a page that says which tools are missing and how to get them. Tools that work in the user's terminal are also found when macOS starts superedit from the Finder or the Dock. GitHub's attestations prove which code each file was built from. A notice of a new version that can be switched off, and an update tested with unsaved text |

Two things need a trial before they get a place:

- **Suggestions for the next word**, by a small model on the user's own computer. The trial replays real commits and counts how often the word was right and in time. If that is not clearly better than the language server's first suggestion, the idea is dropped.
- **Updates that install themselves**, after the user agrees each time. They need a key of their own, a second one in reserve, and a way back from a bad version.

Signing uses only what is free. For Windows, the [SignPath Foundation](https://signpath.org) signs open source projects that it accepts. Its [terms](https://signpath.org/terms) ask for a project that is already released,
so the first version for Windows is not signed. The macOS version has no certificate from Apple. How to open it anyway must be tried on a real Mac before the release notes promise it.

**Unsaved text when typing no longer waits.** A thread of its own writes the journal. While the disk works, what was typed is there within 50 ms, and so it survives a crash
of the interface. While the disk is stuck, what was typed since then and in the 50 ms before can be lost in such a crash. The text that waits has a limit, and the user is told when writing falls behind.
If only the backend ends, nothing is ever lost. The pull request that does this changes sections 2 and 3 and the tests in row 9 of [design.md](design.md), and the [tour](tour.md).

## Promises that tests measure

A pull request that breaks one is not merged, just as with a failing test. Several do not hold yet, so each test comes with the pull request that makes it pass.
All of them hold before the release.

| Promise | Limit |
| --- | --- |
| From a warm start to the visible window, with a folder given | 0.5 s |
| Opening a Python file of 100,000 lines and 4 MB, made of real code | Text in 0.25 s, colours in 1 s |
| From a key to the end of our own drawing, in that file | 95% within 16 ms, none over 100 ms, also while the disk is stuck |
| From a key to the moment when the system has taken the frame that shows it, in that file | 95% within 50 ms |
| Saving a small file while another program makes 12,000 files in the folder | 95% within 150 ms |
| Memory of both processes with three small files | 200 MB |
| Memory of the window after 600 letters typed into code, and 30 seconds of rest: once in that file, and once in 100,000 lines of `x = 1`, which cost far more on 2026-12-24 | 250 MB, and at most a tenth more after doing it all again |
| Processor time over 10 seconds without any input | Under 1% of one core. On Windows, no more than an empty window of GPUI, which alone takes about 4% on a fast screen |
| Files found by name among 100,000, once the folder has been walked through | 0.1 s after the key |

They run in a release build on one kind of machine, `ubuntu-26.04`, with drawing in software, and the best of three rounds counts. Memory is what belongs to the process alone, with what was swapped out.
For a disk that is stuck, the journal writes into a pipe that nobody reads. Machines in CI are shared, so there a timed test may take twice the limit.
These are the only tests that a slow machine may fail. Such a failure is run again, and a second one blocks the merge. Windows at rest is measured by hand on a real PC before the release.

## Rules that change with this

- "It is only a first version" is no reason to leave something out. A limit that a daily user meets in the first weeks is fixed before the release.
  A limit may stay if it is rare, harmless and written down.
- A reviewer may ask for more by naming what a daily user runs into, with evidence from using the program.
- A pull request that changes the window is tried in the real program, once with the keyboard alone. It shows its empty, waiting, failed and very long states.
- A message names the file once, gives the reason in plain words, and says what to do.

What does not change: no needless code, and everything else in [spec.md](spec.md) about safety, tests, reviews and readability.

## Later phases

Each phase gets its own design, agreed by the council, before anything of it is built. These rows say what it is for and when it is done. The ideas in them are not promises.

| Phase | What it brings | Done when | First |
| --- | --- | --- | --- |
| 3 Shows its evidence | One list of findings from all checkers, sanitizers and Miri. Whether tests notice mistakes that are planted in the changed code. A place to review the work of an agent, and to undo a whole session of one. `superedit check` for CI | For one real change, the window and the command say the same: what ran, what failed, what is out of date and what nobody checked | "Check my changes" for Rust, with `cargo mutants` on our own repository |
| 4 Safe by default | What in a folder wants to run, scanning for known holes, leaked keys and bad packages, secrets in the system's keychain, limits for agents | The limits are enforced by the operating system and tested on all three | Whether that can be done on each system |
| 5 Understands everything | The index across languages: Python to JavaScript types, HTML, CSS and scripts. Web requests, fuzzing, debugging backwards | Renaming a field in Python changes the JavaScript that reads it | The [prototype](spec.md) with FastAPI. Without real finds and with many false alarms, the idea gets smaller |
| 6 Goes deep | A backend in an isolated machine, programs without source, proofs written by AI and checked by a small program | Opening a hostile program does no harm, and a proof always shows the promise it covers | Kani on one function of ours |

What the first look at phase 3 already settled:

- A passing test, a planted mistake that was noticed and a proof are three different things. One never counts as another.
- Marks appear for changed code only. A mark on every function would be noise.
- Planting mistakes runs broken code, which can delete the wrong thing. So it runs only when the user asks, until phase 4 can limit it.
- Not every tool exists on every system. "Cannot be checked here" is an answer too.

Without a place so far: shortcuts of the user's own, encodings other than UTF-8, folding, Git history and blame, conditional breakpoints,
a definition shown in place, pieces of many files on one page, the threads of T3 Code in the window. Each phase looks at this list again.

## Not planned

A plugin system and a marketplace. That can be asked again after phase 5; until then, tools join through MCP and common file formats. Working on one text together with others, a database client, notebooks.

**Never:** accounts, usage statistics, advertising, a settings screen with hundreds of options, a crash report that is sent without the user, and tools that run before the user trusts the folder.
