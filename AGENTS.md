# Working on superedit

superedit is a code editor in Rust. [docs/tour.md](docs/tour.md) shows how it works, [docs/spec.md](docs/spec.md) says what it must do,
[docs/design.md](docs/design.md) says how each part is built and in which order, [docs/look.md](docs/look.md) says how it looks and which key does what,
and [docs/plan.md](docs/plan.md) says what comes in which phase and which promises on speed and memory hold.

## Crates

| Crate | Job | May use |
| --- | --- | --- |
| `text` | The text being edited: positions, selections, cursor movement, edits and undo. Also what a program prints, as plain text. No files, windows or clocks | |
| `journal` | A copy on disk of unsaved text, and getting it back after a crash | `text` |
| `protocol` | Messages between the interface and the backend, and how they are put on a pipe. Also the stamp of a file, for which it looks on the disk where the file really is | `text` |
| `git` | The branch, changed files and lines, staging, commits and the local history, through the user's own `git` program | `text`, `protocol` |
| `dap` | Runs a program under a debugger: debugpy, js-debug or lldb-dap | `text`, `protocol` |
| `backend` | The second process: reads, saves and watches files, and passes work to outside tools. It never holds the only copy of anything | `text`, `protocol`, `git`, `lsp`, `dap` |
| `lsp` | Runs one language server: tells it about the open documents, asks it questions and checks its answers | `text`, `protocol` |
| `ui` | The window and everything in it. It owns the user's text | `text`, `journal`, `protocol` |
| `app` | The `superedit` program: startup, the second process, cleaning up after both, and the answers to AI agents | `ui`, `backend`, `protocol` |

## Setup

rustup installs the right Rust by itself. On Ubuntu, install the packages that `LINUX_PACKAGES` lists in
[ci.yml](.github/workflows/ci.yml). macOS needs Xcode, and Windows needs the Visual Studio C++ build tools.
The tests of `dap` and `backend` run real debuggers and pytest, which `ci/install-debuggers.sh FOLDER` downloads. It prints what to set so the tests find them.
Those of `backend` also mount a small disk that only they see. Ubuntu allows that after `sudo sysctl kernel.apparmor_restrict_unprivileged_userns=0`.
The tests of `lsp` and `backend` talk to six real language servers, which `ci/install-language-servers.sh FOLDER` installs.
The `ui` tests also use the Python with pytest from `ci/install-debuggers.sh`. Put it first on `PATH`.

## Commands

```sh
cargo run                                                   # open the editor
cargo test --workspace                                      # opens a real window for a moment
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
cargo llvm-cov --workspace --lcov --output-path target/all.lcov && python3 ci/coverage.py target/all.lcov
RUSTC_BOOTSTRAP=1 cargo fuzz run frame -- -max_total_time=120
(cd lean && lake build --wfail)                             # checks the proofs
cargo test --package oracle-test -- --include-ignored       # compares the Rust code with what is proved
```

Coverage, mutants and fuzzing need `cargo install cargo-llvm-cov cargo-mutants cargo-fuzz`. Fuzzing works on Linux and macOS.
The last two need [Lean](https://lean-lang.org/install/). [lean/Superedit.lean](lean/Superedit.lean) says what is proved and how to read it.
If you change how `text` makes edits, undoes them or merges selections, or how `git` chooses hunks, change the Lean definitions too.

Pull requests run the full test suites and sample at most six mutations in each required mutation job.
CI runs the full mutation sweep for changes pushed to `main` after merge. Fix or explain survivors in a follow-up pull request.
If a sweep times out, check out the pushed commit and run the command below with `git diff BEFORE HEAD` in place of `git diff main...`. Use the commit that `main` pointed to before the push for `BEFORE`.
Use the command below for a full sweep of your branch before merge when needed.

Run mutation tests on Linux with Bubblewrap (`bwrap`) installed. A mutation in terminal cleanup can signal unrelated programs.
The [test runner](ci/run-mutant-test.sh) gives terminal and process tests their own process lists.

```sh
mkdir -p target && git diff main... > target/changes.diff &&
host=$(rustc --print host-tuple | tr '[:lower:]-' '[:upper:]_') && test -n "$host" &&
env "CARGO_TARGET_${host}_RUNNER=$PWD/ci/run-mutant-test.sh" cargo mutants --in-diff target/changes.diff
```

## Rules for code

- Write the least code that does the job. Use the standard library first, then a dependency we already have.
- `unsafe` is forbidden in every crate.
- Every source file opens with a short note: what it is for, why it exists and where it fits.
- Names are whole words. A function does one thing and reads from top to bottom.
- Comments give a reason, a trap or a small example. They never repeat the code.
- If a workaround needs a long explanation, fix the cause instead.
- Code taken from another project keeps its copyright notice, and the file's opening note says where it came from.
- If a dependency or borrowed code does not fit our licence (GPL 3.0 or later) or these rules, write our own.

## Rules for tests

- A test checks behaviour that a user or another crate relies on, and fails when that breaks.
- Best first: a property over random input, a comparison with the real tool, a run of the real program, a small example of a known trap.
- Tests live in each crate's `tests` folder and use only what the crate makes public.
- Every crate keeps at least 95% of its lines covered. A line that no honest test reaches is deleted, or the pull request says why it stays.
- A parser of our own, and every check of our own on outside data, has a fuzz target. Plain JSON that serde turns into a type needs none.
  A crash that a fuzzer finds becomes a normal test too.

## Pull requests

- Change one crate at a time where possible, and update `docs/tour.md` when a path through the code changes.
- Say in plain words what changed, why, and where to start reading.
- Check a review finding by running or tracing it before acting on it. Fix it, or answer with the reason it is declined. This includes CodeRabbit's.
- Merge once every check passes and CodeRabbit has finished with the latest commit. It reviews when a comment says `@coderabbitai review`. Ask when nothing else is left
  to do, because it allows only a few reviews in an hour. Pull requests that are ready can be merged together: a branch that joins them needs one review.
