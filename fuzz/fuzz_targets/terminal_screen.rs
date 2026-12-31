//! Prints random bytes into a terminal, and changes its size meanwhile. Nothing may crash, the limits hold, and what is seen lies on the
//! screen. Where the output is cut makes no difference.

#![no_main]

use libfuzzer_sys::arbitrary::{self, Arbitrary};
use libfuzzer_sys::fuzz_target;
use protocol::TerminalSize;
use unicode_width::UnicodeWidthChar;

#[allow(dead_code, reason = "the thread of the terminal uses the rest")]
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
    /// A control sequence, which random bytes hardly ever are.
    Control(u16, u8, u8),
    Resize(u16, u16, u16, u16),
    EndUpdate,
}

/// Mostly small, because a large screen takes a hundred times as long. One side in sixteen can be anything, but never both at once:
/// a single input would then take seconds.
fn size(columns: u16, rows: u16, cell_width: u16, cell_height: u16) -> TerminalSize {
    let (columns, rows) = match cell_width % 16 {
        1 => (columns, rows % 12),
        2 => (columns % 40, rows),
        _ => (columns % 40, rows % 12),
    };
    TerminalSize { columns, rows, cell_width, cell_height }
}

fn check(screen: &mut Screen) -> (Picture, Vec<u8>) {
    let picture = screen.picture();
    let (columns, rows) = (picture.columns, picture.rows.len());
    assert!((2..=1000).contains(&columns) && (1..=500).contains(&rows));
    assert!((screen.total_rows() + rows) * columns <= 1_000_000);
    let answers = screen.take_answers();
    assert!(answers.len() <= 64 << 10);
    assert!(picture.title.len() <= 4 << 10);
    assert!(picture.cursor.is_none_or(|cursor| cursor.row < rows && cursor.column < columns));
    for row in &picture.rows {
        let mut column = 0;
        for run in row {
            assert!(run.column >= column);
            let marks = run.text.chars().filter(|c| c.width() == Some(0)).count();
            assert!(marks <= 8, "{run:?}");
            let characters = run.text.chars().count() - marks;
            if run.is_wide || marks != 0 {
                assert_eq!(characters, 1, "{run:?}");
            }
            column = run.column + characters + usize::from(run.is_wide);
            assert!(column <= columns, "{run:?}");
        }
    }
    (picture, answers)
}

fuzz_target!(|input: ([u16; 4], Vec<Step>)| {
    let ([columns, rows, width, height], steps) = input;
    let new = || Screen::new(size(columns, rows, width, height), [0x123456; 259]);
    let (mut whole, mut cut) = (new(), new());
    for step in steps.iter().take(20) {
        let mut print = |bytes: &[u8]| {
            whole.print(bytes);
            bytes.chunks(3).for_each(|piece| cut.print(piece));
        };
        match *step {
            Step::Print(bytes) => print(bytes),
            Step::Control(one, two, letter) => {
                print(format!("\x1b[{one};{two}{}", char::from(b'@' + letter % 64)).as_bytes());
            }
            Step::Resize(columns, rows, width, height) => {
                whole.resize(size(columns, rows, width, height));
                cut.resize(size(columns, rows, width, height));
            }
            Step::EndUpdate => {
                whole.end_update();
                cut.end_update();
            }
        }
        assert_eq!(check(&mut whole), check(&mut cut));
    }
    whole.finish();
    cut.finish();
    assert_eq!(check(&mut whole), check(&mut cut));
});
