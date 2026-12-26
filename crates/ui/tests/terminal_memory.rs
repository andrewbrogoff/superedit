//! Memory that a terminal takes when the user makes it narrower. In a program of its own, so that nothing else counts.
#![cfg(target_os = "linux")]

use protocol::TerminalSize;
use std::fs;
use ui::terminal::Screen;

/// The most this process has had until now, in kilobytes.
fn most_memory() -> u32 {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let most = status.lines().find_map(|line| line.strip_prefix("VmHWM:")).unwrap().trim();
    most.strip_suffix(" kB").unwrap().parse().unwrap()
}

/// All cells hold a letter, so each row becomes many.
#[test]
fn a_full_terminal_can_become_very_narrow() {
    let size = |columns| TerminalSize { columns, rows: 60, cell_width: 8, cell_height: 16 };
    let mut screen = Screen::new(size(200), [0; 259]);
    screen.print(&vec![b'x'; 1_000_000]);
    let before = most_memory();
    screen.resize(size(12));
    assert_eq!(screen.total_rows(), 10_060);
    let more = most_memory() - before;
    assert!(more < 80 << 10, "{more} kB more");
}
