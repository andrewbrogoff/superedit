# From a first build to a polished editor

The owner's instruction of 2026-12-24: superedit is no longer a minimal product. It should be highly polished, as good as a tool that people gladly pay for.
It stays free and open source. All three council members then used the program for a while, and this plan comes from
what they ran into. [design.md](design.md) says how things are built, and [look.md](look.md) how they look.

**What polished means here:** what is there works fully, fast and without surprises. It does not mean many features that are half done.

## Before the release

What section 9 of [design.md](design.md) lists comes first. Each row here is one or more small pull requests.

| Part | What comes |
| --- | --- |
| Typing | Enter goes a level deeper after a bracket, closing brackets and quotes, `#` comments, Home stops at the first letter, the matching bracket is marked |
| Solid | Memory for large code files, saves that stay fast and say what they do, long lines drawn around the caret, no editing of binary files, little work while idle, typing that never waits for the disk, messages in plain words |
| Place | Tabs, carets, sizes of the window and the panel, and the size of the text come back. Recent folders. `superedit file:12` |
| Files | New file and folder, rename, delete to the trash and copy the path, in the tree. Colours for JSON, TOML, YAML, Markdown and shell. TypeScript. Indentation from `.editorconfig` |
| Moving | Find and replace, go to file with the recent ones first, go to line, a list of all commands, a scrollbar with marks for problems and changes, search in the whole project |
| Language | The message and the documentation at the caret, quick fixes, where something is used, reformat, hints for parameters, Ruff, a button to restart a server |
| Git | What design.md says, and push, pull, branches, undoing one change from the margin, and a comparison when a file has changed on disk |
| Debugger | What design.md says, and arguments for the program, evaluating an expression, running without the debugger, the project's own `.venv` |
| Access | Everything by keyboard, a screen reader tried on each system |
| Release | Installers, an icon, a page that says which tools are missing and how to get them, a notice of a new version that can be switched off, an update tested with unsaved text, the Macs back in CI |

Signing uses only what is free. For Windows, the [SignPath Foundation](https://signpath.org) signs open source projects that it accepts.
The macOS version is not signed, and the release notes say how to open it anyway.

## Promises that tests measure

A pull request that breaks one is not merged, just as with a failing test. The first pull request of "Solid" adds the tests.

| Promise | Limit |
| --- | --- |
| From the start to a window with the folder in it | 0.5 s |
| Opening 100,000 lines of Python | Text in 0.25 s, colours in 1 s |
| From a key to the finished drawing, in that file | 95% within 16 ms, none over 100 ms, also while the disk is stuck |
| A small save while another program fills the folder | 95% within 150 ms |
| Memory of both processes with three small files | 200 MB |
| Memory of the window after 600 letters typed into 100,000 lines | 250 MB, and no more after doing it again |
| Processor time while idle, on each system | Under 1% of one core |
| Files found by name among 100,000 | 0.1 s after the key |

The timed ones run in a release build, and the best of three counts. The machines in CI are shared with others, so there a test may allow twice the time.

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
