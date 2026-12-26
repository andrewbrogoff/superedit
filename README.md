<img src="assets/icon.svg" width="64" height="64" alt="">

# superedit

A fast, open source code editor for Linux, macOS and Windows, written in Rust. The goal is an alternative to the JetBrains tools
that joins the best existing checkers, language servers and debuggers in one place.

**It is not finished yet.** You can edit files in colour, but language servers, Git and the debugger are still on their way into the window. [docs/plan.md](docs/plan.md) lists what comes before the first release.

To build it, install [Rust](https://rustup.rs) and run `cargo run`. [AGENTS.md](AGENTS.md) lists what else each system needs.
[docs/tour.md](docs/tour.md) explains how the program works.

The workflow [Release build](.github/workflows/release.yml) makes packages to try: an AppImage and a Flatpak for Linux, a disk image for macOS and a
folder for Windows. The Flatpak runs outside of Flatpak's sandbox, because an editor needs the compilers and the Git of the computer.
Before the first start:

- Linux: allow the AppImage to run, with `chmod +x superedit-*.AppImage`. Both packages need glibc 2.35 or newer, as in Ubuntu 22.04.
  If the window stays black, the computer has no graphics card and an older Mesa, as in Ubuntu 22.04 and Debian 12. Then start the
  AppImage with `VK_ICD_FILENAMES=/none` in front. For the Flatpak, run this once:
  `flatpak override --user --env=VK_ICD_FILENAMES=/none io.github.andrewbrogoff.superedit`.
- macOS: the app has no paid signature, so macOS refuses it at first. Then choose "Open Anyway" under System Settings, Privacy & Security.
- Windows: for the same reason Windows warns. Choose "More info", then "Run anyway".

superedit is free software under the [GNU General Public License](LICENSE), version 3 or, at your option, any later version.
The [fonts](crates/ui/fonts) Geist Mono, for code, and a changed copy of Noto Emoji, for emoji on Linux, are part of the program under the
[SIL Open Font License](crates/ui/fonts/OFL.txt), version 1.1.
