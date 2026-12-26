//! Prints random bytes into a terminal, and changes its size meanwhile. Nothing may crash, the limits hold, and what is seen lies on the
//! screen. Where the output is cut makes no difference.

#![no_main]

use libfuzzer_sys::arbitrary::{self, Arbitrary};
use libfuzzer_sys::fuzz_target;
use protocol::TerminalSize;

#[path = "../../crates/ui/src/terminal/screen.rs"]
mod screen;
use screen::{Picture, Screen};

/// The same as in `ui`, which would bring all of GPUI with it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CellColour {
    Default,
    Numbered(u8),
    Exact(u32),
}

#[derive(Arbitrary, Debug)]
enum Step<'a> {
    Print(&'a [u8]),
    Resize(u16, u16, u16, u16),
    EndUpdate,
}

/// Mostly small, because a large screen takes a hundred times as long. One in sixteen can be anything.
fn size(columns: u16, rows: u16, cell_width: u16, cell_height: u16) -> TerminalSize {
    let is_wild = cell_width % 16 == 1;
    let (columns, rows) = if is_wild { (columns, rows) } else { (columns % 40, rows % 12) };
    TerminalSize { columns, rows, cell_width, cell_height }
}

fn check(screen: &mut Screen) -> Picture {
    let picture = screen.picture();
    let (columns, rows) = (picture.columns, picture.rows.len());
    assert!((2..=1000).contains(&columns) && (1..=500).contains(&rows));
    assert!((screen.total_rows() + rows) * columns <= 1_000_000);
    assert!(screen.take_answers().len() <= 64 << 10);
    assert!(picture.title.len() <= 4 << 10);
    assert!(picture.cursor.is_none_or(|cursor| cursor.row < rows && cursor.column < columns));
    for row in &picture.rows {
        let mut column = 0;
        for run in row {
            assert!(run.column >= column);
            let count = run.text.chars().count();
            // Signs without a width stand with their character alone.
            let has_room = run.column + count <= columns && !run.is_wide;
            assert!(has_room || count <= 9, "{run:?}");
            column = run.column + 1;
        }
        assert!(column <= columns);
    }
    picture
}

fuzz_target!(|input: ([u16; 4], Vec<Step>)| {
    let ([columns, rows, width, height], steps) = input;
    let new = || Screen::new(size(columns, rows, width, height), [0x123456; 259]);
    let (mut whole, mut cut) = (new(), new());
    for step in steps.iter().take(20) {
        match *step {
            Step::Print(bytes) => {
                whole.print(bytes);
                bytes.chunks(3).for_each(|piece| cut.print(piece));
            }
            Step::Resize(columns, rows, width, height) => {
                [&mut whole, &mut cut].map(|screen| screen.resize(size(columns, rows, width, height)));
            }
            Step::EndUpdate => {
                [&mut whole, &mut cut].map(Screen::end_update);
            }
        }
        assert_eq!(check(&mut whole), check(&mut cut));
    }
    [&mut whole, &mut cut].map(Screen::finish);
    assert_eq!(check(&mut whole), check(&mut cut));
});
