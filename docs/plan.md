# From a first build to a polished editor

The owner's instruction of 2026-12-24: superedit is no longer a minimal product. It should be highly polished, as good as a tool that people gladly pay for.
It stays free and open source. All three council members then used the program for a while, and this plan comes from
what they ran into. [design.md](design.md) says how things are built, and [look.md](look.md) how they look.

**What polished means here:** what is there works fully, fast and without surprises. It does not mean many features that are half done.

## Before the release

The order: first what section 9 of [design.md](design.md) lists, except for the release itself. Then the rows below, with "Solid" at the front, and the release last.
Each row is one or more small pull requests. A pull request that adds a key also adds it to the table in [look.md](look.md).

| Part | What comes |
| --- | --- |
| Solid | Less memory for large code files. Typing that never waits for the disk. Saves that come before other work, say when they take long, and offer Retry and "Save as" when they fail. Long lines drawn around the caret. Binary files are not edited, and files over 8 MiB open for reading only. Open files are read again after changes were missed. Messages in plain words, a question of trust that names the folder, a box for a sign that no font has |
| Typing | Enter goes a level deeper after a bracket, closing brackets and quotes, `#` comments, Home stops at the first letter, the matching bracket is marked |
| Place | The last folder, its tabs and carets, the sizes of the window and the panel, and the size of the text come back. Recent folders, and "Open folder" also while one is open. `superedit file:12` |
| Files | New file and folder, rename, delete to the trash and copy the path, in the tree and by keyboard. Typing a name finds it, the row of the open file is chosen, and what Git ignores is dimmed. An empty folder offers a new file. Colours for JSON, TOML, YAML, Markdown and shell. TypeScript. Indentation from `.editorconfig` |
| Moving | Find and replace, go to file with the recent ones first, go to line, a list of all commands, which also fills the menu on macOS, a scrollbar with marks for problems and changes, search in the whole project |
| Language | The message and the documentation at the caret, quick fixes, where something is used, reformat, hints for parameters, Ruff. A slow question can be cancelled, and a server started again |
| Git | What design.md says, and push, pull, branches, undoing one change from the margin, and a comparison when a file has changed on disk. A hook that hangs can be stopped, and what it prints is kept only up to a limit |
| Debugger | What design.md says, and arguments for the program, evaluating an expression, running without the debugger, the project's own `.venv`. Stop works during the start too |
| Access | Everything by keyboard. A screen reader reads the line of the caret, the tree, the tabs and the questions, tried on Linux and Windows. Nobody on the project has a Mac, so there it stays untried |
| Release | Installers, an icon, a page that says which tools are missing and how to get them. Tools that work in the user's terminal are also found when macOS starts superedit from the Finder or the Dock. A notice of a new version that can be switched off, an update tested with unsaved text, the Macs back in CI |

Signing uses only what is free. For Windows, the [SignPath Foundation](https://signpath.org) signs open source projects that it accepts.
The macOS version has no certificate from Apple, and the release notes say how to open it anyway.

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

## After the release

The terminal, split panes, soft wrap, shortcuts of the user's own, encodings other than UTF-8, folding, local history, Git history and blame, conditional breakpoints.
Then the later steps of the [spec](spec.md): one list of findings, the index, and links between languages. The owner will say more about these.

## Never

Accounts, usage statistics, advertising, a plugin system, themes made by the user, a settings screen with hundreds of options, and tools that run before the user trusts the folder.
