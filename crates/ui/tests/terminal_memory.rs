//! Memory that a terminal takes. In a program of its own with a single test, so that nothing else counts.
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

#[test]
fn neither_an_endless_title_nor_a_narrow_window_fills_the_memory() {
    let size = |columns| TerminalSize { columns, rows: 60, cell_width: 8, cell_height: 16 };
    let mut screen = Screen::new(size(200), [0; 259]);
    screen.print(b"\x1b]0;");
    let part = vec![b'x'; 1_000_000];
    let before = most_memory();
    (0..50).for_each(|_| screen.print(&part));
    let more = most_memory() - before;
    assert!(more < 10 << 10, "{more} kB more for a title");
    screen.print(b"\x07");

    // All cells hold a letter, so each row becomes many.
    screen.print(&vec![b'x'; 1_000_000]);
    let before = most_memory();
    screen.resize(size(12));
    assert_eq!(screen.total_rows(), 10_060);
    let more = most_memory() - before;
    assert!(more < 80 << 10, "{more} kB more");
}
