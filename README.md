<img src="assets/icon.svg" width="64" height="64" alt="">

# superedit

A fast, open source code editor for Linux, macOS and Windows, written in Rust. The goal is an alternative to the JetBrains tools
that joins the best existing checkers, language servers and debuggers in one place.

**It is not finished yet**, and there is no release. It can be tried, and it is built in the open.

## What works today

As of 26 December 2026, in Python, JavaScript, TypeScript, Rust, C, C++ and Zig:

| | |
| --- | --- |
| Editing | Tabs, many carets, undo, brackets and comments that help while typing, find and replace, go to a file by a few letters. Colours for these languages, HTML, CSS, JSON, TOML, YAML, Markdown and shell scripts. Three themes, each dark and light |
| Your text | After a crash, superedit restores unsaved text. You can lose the last 50 ms of typing, or more if the disk stalls. The window warns you when writing falls behind. If another program changes a file you are editing, you can compare both versions and choose |
| Language servers | Problems, completion, go to definition, rename, reformatting. The tools are ty, Ruff, TypeScript, rust-analyzer, clangd and ZLS, which you install yourself |
| Git | What has changed, staging one change or line alone, commits |
| Debugger | Breakpoints, steps, variables and output |
| AI agents | `superedit mcp` is the way in for them, only in folders that you trust. So far it only tells an agent which folder it works in |

Nothing in a folder runs until you say that you trust it.

**What is being worked on:** the [open pull requests](https://github.com/andrewbrogoff/superedit/pulls) are built and wait for their last checks. They bring
new files and renaming in the tree, moving to the trash, local history with deleted files, searching the whole project, a terminal on Linux and macOS,
running all tests or one, the choice of Python, Rust and Zig, long lines, and `problems`, a tool that tells an agent what is wrong in a file.

## What comes when

[docs/plan.md](docs/plan.md) has the details. Phase 1 still lacks long lines, which wait in a pull request, and its last tests on Macs. Phase 2 is under way.

| Phase | What it brings |
| --- | --- |
| 1 The shell | Editing, language servers, Git and debugging |
| 2 Comfortable every day | First terminal, tests, local history, searching, working with files, and tools for agents. Then branches, push and pull, more for the debugger, type checks for plain JavaScript, quick fixes, split panes, installers. **The first public release comes at its end** |
| 3 Shows its evidence | One list of findings from all checkers, whether tests notice mistakes, and a place to review the work of an agent |
| 4 Safe by default | What in a folder wants to run, known holes, leaked keys, and limits for agents |
| 5 Finds deeper bugs | Fuzzing from the window, debugging backwards, web requests, and simple links between class names and IDs in HTML, CSS and JavaScript |
| 6 Goes deep | Programs without source, a backend in an isolated machine, and proofs |

## Working on it

Install [Rust](https://rustup.rs) and what [AGENTS.md](AGENTS.md) lists for your system. Then:

```sh
cargo run                 # open the editor
cargo run -- some/folder  # open it with a folder
cargo test --workspace    # run the tests; some open a window for a moment
```

| To find out | Read |
| --- | --- |
| How the program works, step by step through the code | [docs/tour.md](docs/tour.md) |
| The rules for code, tests and pull requests, and all commands | [AGENTS.md](AGENTS.md) |
| What superedit must do, and what was decided | [docs/spec.md](docs/spec.md) |
| How each part is built, and why | [docs/design.md](docs/design.md) |
| How it looks, and all shortcuts | [docs/look.md](docs/look.md) |

A change is a small pull request, for one crate if possible. Full tests run on Linux and Windows, and several AI models and CodeRabbit review it.
CI samples up to six mutations per shard before merge and runs the full mutation sweep for every change pushed to `main`. The sweep reports surviving
mutations in the push run, where they can be fixed without holding up every pull request.

## Trying a package

The workflow [Release build](.github/workflows/release.yml) makes packages to try: an AppImage and a Flatpak for Linux, a disk image for macOS and a
folder for Windows. The Flatpak runs outside of Flatpak's sandbox, because an editor needs the compilers and the Git of the computer.
Before the first start:

- Linux: allow the AppImage to run, with `chmod +x superedit-*.AppImage`. Both packages need glibc 2.35 or newer, as in Ubuntu 22.04.
  If the window stays black, the computer has no graphics card and an older Mesa, as in Ubuntu 22.04 and Debian 12. Then start the
  AppImage with `VK_ICD_FILENAMES=/none` in front. For the Flatpak, run this once:
  `flatpak override --user --env=VK_ICD_FILENAMES=/none io.github.andrewbrogoff.superedit`.
- macOS: the app has no paid signature, so macOS refuses it at first. Then choose "Open Anyway" under System Settings, Privacy & Security.
- Windows: for the same reason Windows warns. Choose "More info", then "Run anyway".

## Licence

superedit is free software under the [GNU General Public License](LICENSE), version 3 or, at your option, any later version.
The [fonts](crates/ui/fonts) Geist Mono, for code, and a changed copy of Noto Emoji, for emoji on Linux, are part of the program under the
[SIL Open Font License](crates/ui/fonts/OFL.txt), version 1.1.
