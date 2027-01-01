# Product spec (owner's brief, 2026-12-23)

An open source (GPL 3.0) alternative to the JetBrains suite, in Rust. Editor shell first; Linux, macOS and Windows from day one.
Languages: Python, JavaScript, HTML, CSS, Rust; plus strong mistake-catching for C, C++, Zig and unsafe Rust.
The project's own work is the editor and the layer joining existing tools: one findings list from every checker.

**Type safety means safety inside one language**, above all in those that do not ask for types themselves: ty checks Python, from phase 2 on TypeScript checks plain JavaScript,
and in phase 3 superedit says where a type is not known, so that nothing was checked. Nothing is type checked or linked from one language to another.
The one exception is small: class names and IDs in HTML, CSS and JavaScript are linked, to go from one to the other. At first nothing renames them by itself.

## Reuse
LSP first; embed an analyzer only if LSP is not deep enough.
Python: ty + Ruff. JavaScript: Oxc + TypeScript's language server. HTML/CSS: tree-sitter, then lightningcss.
Rust: rust-analyzer. C/C++: clangd + clang-tidy. Zig: ZLS (version must match Zig). UI: GPUI 0.3.0.
Zed GPL code may be reused if copyright and license notices are kept and provenance is recorded.

## Build path
Since 2026-12-24 there are six phases. [plan.md](plan.md) says what comes in each, in which order, and when it is done.

| Phase | Theme |
| --- | --- |
| 1 | The editor shell: editing, language servers, Git and debugging |
| 2 | Comfortable every day: terminal, tests, local history, tools for agents and the basics. The first public release comes after it |
| 3 | Shows its evidence: one findings list, sanitizers, whether tests notice mistakes, reviewing the work of agents |
| 4 | Safe by default: what wants to run in a folder, scanning, secrets, limits for agents |
| 5 | Finds deeper bugs: fuzzing, debugging backwards, web requests, and links between class names and IDs |
| 6 | Goes deep: an isolated backend, programs without source, proofs |

### What superedit promises its users
- Nothing from a folder runs until the user has trusted that folder. The answer is remembered, so a trusted folder starts its tools again when it is opened,
  and those tools can run its build scripts and fetch the packages it names. The user can take the trust back. Only the user decides, never an agent, a tool or a file in the folder.
- It never sounds more certain than its evidence. "Not checked" is an honest answer, and an empty list of problems says which tools report that there are none.
- None of the user's code or text leaves the computer without the user knowing. superedit itself downloads nothing unasked: no tool, no model and no update.
  There is no account.
- It does not interrupt while the user types, and checks never slow typing down.
- AI suggests, tools prove, the user decides. Everything in the editor works without AI, and what an AI thinks never counts as proof.
- New things appear in familiar places: beside the line numbers, in the list of problems, in the comparison.

### Phase 1 milestones (all pass on Linux, macOS and Windows)
| Milestone | Build | Done when |
| --- | --- | --- |
| 1 Foundation | Cargo workspace, empty GPUI window, automated builds | Every commit builds and opens a window on all three systems |
| 2 Text core | Buffer, undo, selections, multiple cursors | Thousands of random edits then undo always restore the original |
| 3 Editor view | Rendering, scrolling, tabs, file tree, saving | A 100,000-line file opens and scrolls without visible lag |
| 4 Separate backend | Interface and backend as two processes, file watching | Killing the backend loses no unsaved text |
| 5 Language servers | Completion, errors, go to definition, rename | The same scripted test passes with ty, rust-analyzer, TypeScript, clangd and ZLS |
| 6 Git | Diff view, staging, commits | Part of a file can be staged and committed |
| 7 Debugger | Breakpoints, stepping, variables via debug adapters | A breakpoint stops in Python, JS, Rust, C, C++ and Zig |

### Phase 3 findings
Merge duplicate reports from different tools. Confidence: confirmed when a bug happened in a real run, likely when only static analysis found it.
Explain where memory was created, freed and misused. New-code focus: old findings stay visible, only new ones block a commit.
Sources: clangd, clang-tidy, Clang lifetime analysis, ASan/UBSan/TSan, Clippy, Miri, Zig checked builds. Windows: only ASan natively; TSan through WSL.

## Crates
app (start, wiring), ui (GPUI views), text (buffer, undo, selections; no interface code), protocol (interface/backend messages),
backend (files, projects, background work), lsp, dap, git, findings (phase 3).

## Working rules
One crate, a short spec and a passing test per task. Text and protocol tests first. AGENTS.md holds crate rules, commands and style.
`unsafe` is banned in every crate by default; exceptions reviewed by hand. Protocol changes get extra review. Record borrowed Zed code.

## This delivery (owner's instructions)
- Highly polished, as good as a tool that people gladly pay for (since 2026-12-24; before that, a minimal version that is ready for production). [plan.md](plan.md) says what that means.
- Council: gpt-6.3-astra, claude-opus-5.6, claude-fable-5.2. They agree on the design before anything is built.
  Open questions are debated; what debate cannot settle goes to the owner.
- The design scores 9.9/10 or greater from each council member. Every PR scores 9.5 or greater, and no fault that a user could meet is open.
- No bloat: fewest crates, dependencies, types and lines that meet the milestones. A reviewer asking for more must name the
  milestone or data-loss, security or correctness failure it prevents, or what a daily user runs into without it. Needless code lowers the score.
- Code is very readable and well documented: plain names, short functions, module docs that say what and why, a doc comment
  on every public item, and comments for reasons rather than restating code.
- Type and memory safe wherever possible. Core invariants formalized in Lean, as a development check only; users never need it.
- Syntax highlighting is required.

### Owner decisions (2026-12-23)
- If the backend is force-killed while debugging, the debugged program is ended too, by its process ID.
- Unstaging uses a diff that Git itself reverses, so staging and unstaging share one code path.
- The repo is public. Every push to a PR and to main is tested on Linux, macOS and Windows.
- macOS means macOS 26 and Ubuntu means 26.04, each tested on both ARM and Intel processors.
- When a language server cannot see the whole project, a rename still runs, with a clear warning that other files were not checked and how to fix that.
- clangd's stale index after a header's type alias changes is an accepted, documented limit. The index is not rebuilt for it.
- superedit is familiar to people who come from JetBrains' tools, but has a look of its own: three themes to choose from, each dark and light (2026-12-24). [look.md](look.md) says how.
- The first public release comes after phase 2. Before that, the owner switches to superedit for daily work, and needs four things for it first:
  the terminal, the test runner, local history and the tools for agents. Searching the whole project is part of phase 2 as well (2026-12-24).
- Typing never waits for the disk. If the interface itself crashes, the last letters can be lost: those of the last 50 ms, or, while the disk is stuck, all since 50 ms before that began (2026-12-24).
- No type checking and no links across languages, so no shared index and no prototype for one. Only class names and IDs are linked between HTML, CSS and
  JavaScript, at first without automatic renaming. What was meant from the start is type safety in languages that do not have it themselves (2026-12-26).
- Installers are signed only with what is free, so the macOS version has no certificate from Apple (2026-12-24).
- The licence is GPL 3.0 or later. If a dependency or borrowed code does not comply with it or with these rules, we write our own.
- Code is cheap. Any code in this repo may be rewritten or replaced freely, as long as the result is properly validated.
- Every crate has at least 95% line coverage, from real tests and fuzzers. Coverage is a floor, not the goal.

### Test rules
- A test checks behaviour a user or a calling crate relies on, and must fail when that behaviour breaks.
- Prefer, in this order: a property over random input, a comparison with the real tool (Git, language servers, debuggers) or the
  Lean model, a scripted run of the real program, a small example for a known trap.
- Not accepted: tests that restate the code, only check that something does not crash or is not null, assert on a mock's own answer,
  test derives or constructors, or exist to reach a line. A line that no honest test reaches is deleted, or its exclusion is explained in the PR.
- Mutation testing checks the tests: a tool breaks the changed code on purpose, and the tests must notice. Each surviving
  break is fixed with a better test or explained. Pull requests sample mutations. A full sweep runs after merge, and survivors it finds go into a follow-up PR.
- Our own parsers and our own checks of outside data have a fuzzer: message frames, LSP and DAP replies, Git diffs and history, journals,
  file addresses and random editing sequences. Fuzzers run briefly on every PR and for longer each night. Every crash found becomes a permanent test.
  Plain JSON that serde turns into a type needs no fuzzer, because that would only test serde.

### Review rules
- Reviewers validate each finding before reporting it, by running it where possible, and give the evidence. An unverified worry is labelled as one and does not affect the score.
- The lead reproduces or traces each finding before acting on it, and records the result.
- Reviewers and the lead push back on anything that adds bloat. The smallest fix that removes the real failure wins; deleting code beats adding it.
- CodeRabbit reviews every PR, set up by `.coderabbit.yaml` in the first PR. Wait for it to finish on the latest commit before merging.
  Verify each finding, then fix it or reply with the reason it is declined. Its findings follow the same evidence and bloat rules.

### Readability rules
The owner must be able to follow what the program does without asking its authors.
- Every source file opens with a short plain-English note: what it is for, why it exists, and where it sits in the program.
- Names are whole words that say what a thing is. A function does one thing and reads top to bottom.
- Comments give the reason, the trap being avoided, or a small example. They never repeat the code.
- Prefer the plain version over the clever one. Avoid macros, deep generics and dense chains when a simple loop reads better.
- `docs/tour.md` follows real actions through the code, such as a keystroke, a save and a backend crash, with links to each step. A PR that changes a path updates it.
- Every PR description explains in plain words what changed, why, and where to start reading.
- Each reviewer names the hardest part to understand. If a newcomer could not follow it, it is rewritten simply, not covered with more comments.
- If a workaround needs a long explanation (about fifty words), the code is wrong. Fix the cause or change the design so that no workaround is needed.
