<img src="assets/icon.svg" width="64" height="64" alt="">

# superedit

A fast, open source code editor for Linux, macOS and Windows, written in Rust. The goal is an alternative to the JetBrains tools
that joins the best existing checkers, language servers and debuggers in one place.

**It is not finished yet.** You can edit files in colour, but language servers, Git and the debugger are still on their way into the window. [docs/plan.md](docs/plan.md) lists what comes before the first release.

To build it, install [Rust](https://rustup.rs) and run `cargo run`. [AGENTS.md](AGENTS.md) lists what else each system needs.
[docs/tour.md](docs/tour.md) explains how the program works.

superedit is free software under the [GNU General Public License](LICENSE), version 3 or, at your option, any later version.
The [fonts](crates/ui/fonts) Geist Mono, for code, and a changed copy of Noto Emoji, for emoji on Linux, are part of the program under the
[SIL Open Font License](crates/ui/fonts/OFL.txt), version 1.1.
