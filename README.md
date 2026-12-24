<img src="assets/icon.svg" width="64" height="64" alt="">

# superedit

A fast, open source code editor for Linux, macOS and Windows, written in Rust. The goal is an alternative to the JetBrains tools
that joins the best existing checkers, language servers and debuggers in one place.

**It is not usable yet.** The foundation is in place, and the editor comes next. [docs/design.md](docs/design.md) lists the steps.

To build it, install [Rust](https://rustup.rs) and run `cargo run`. [AGENTS.md](AGENTS.md) lists what else each system needs.
[docs/tour.md](docs/tour.md) explains how the program works.

superedit is free software under the [GNU General Public License](LICENSE), version 3 or, at your option, any later version.
The font for code, [Geist Mono](crates/ui/fonts), is part of the program under the [SIL Open Font License](crates/ui/fonts/OFL.txt), version 1.1.
