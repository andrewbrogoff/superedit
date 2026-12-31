//! Prints random bytes into a terminal, and changes its size meanwhile. Nothing may crash, the limits hold, and what is seen lies on the
//! screen. Where the output is cut makes no difference. A selection keeps its text or goes.

#![no_main]

use libfuzzer_sys::arbitrary::{self, Arbitrary};
use libfuzzer_sys::fuzz_target;
use protocol::TerminalSize;
use unicode_width::UnicodeWidthChar;

#[allow(dead_code, reason = "the thread of the terminal uses the rest")]
#[path = "../../crates/ui/src/terminal/screen.rs"]
mod screen;
use screen::{Picture, Place, Screen, Scroll};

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
    /// Switches a mode that the screen has, and whether it is on.
    Mode(u8, bool),
    /// The rows that scroll, from the first to the last, and how many are printed there. Random numbers would hardly ever fit the screen.
    Region(u8, u8, u8),
    Resize(u16, u16, u16, u16),
    EndUpdate,
    Scroll(i16),
    ScrollTo(u32),
    /// How many clicks, and where they are and where the mouse goes then.
    Select(u8, [u8; 2], [u8; 2]),
    /// Output that the worker reads before it gets the mouse events.
    Delayed(u8, [u8; 2], [u8; 2], &'a [u8]),
}

fn place([row, column]: [u8; 2]) -> Place {
    Place { row: row.into(), column: usize::from(column / 2), is_right: column % 2 == 1 }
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
    assert!(picture.back <= picture.history && picture.history == screen.total_rows() - rows);
    assert!(picture.cursor.row < rows + picture.back && picture.cursor.column < columns);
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

/// Prints at most so many bytes at once.
fn take(step: &Step, screen: &mut Screen, most: usize) {
    match *step {
        Step::Print(bytes) => bytes.chunks(most).for_each(|piece| screen.print(piece)),
        Step::Control(one, two, letter) => {
            let control = format!("\x1b[{one};{two}{}", char::from(b'@' + letter % 64));
            control.as_bytes().chunks(most).for_each(|piece| screen.print(piece));
        }
        Step::Mode(number, is_on) => {
            let mode = [3, 6, 7, 25, 47, 1047, 1049, 2026][usize::from(number % 8)];
            screen.print(format!("\x1b[?{mode}{}", if is_on { 'h' } else { 'l' }).as_bytes());
        }
        Step::Region(first, last, lines) => {
            let (first, last) = (first % 12, last % 12);
            let lines = "\r\n".repeat(lines.into());
            screen.print(format!("\x1b[{first};{last}r\x1b[{last}H{lines}").as_bytes());
        }
        Step::Resize(columns, rows, width, height) => screen.resize(size(columns, rows, width, height)),
        Step::EndUpdate => screen.end_update(),
        Step::Scroll(rows) => screen.scroll(Scroll::Delta(rows.into())),
        Step::ScrollTo(back) => screen.scroll_to(back as usize),
        Step::Select(clicks, from, to) => {
            screen.select(clicks.into(), place(from));
            screen.extend_selection(place(to));
        }
        Step::Delayed(clicks, from, to, bytes) => {
            let seen = screen.picture();
            screen.print(bytes);
            screen.press(&seen, clicks.into(), place(from), clicks == 0);
            screen.drag(&seen, place(to));
        }
    }
}

fuzz_target!(|input: ([u16; 4], Vec<Step>)| {
    let ([columns, rows, width, height], steps) = input;
    let new = || Screen::new(size(columns, rows, width, height), [0x123456; 259]);
    // The third one is for selections. A program can take text away and bring it back, and only small pieces show that.
    let (mut whole, mut cut, mut selected) = (new(), new(), new());
    // There are older rows from the beginning, or most inputs would never scroll back.
    let history = "one two\r\n".repeat(20);
    for screen in [&mut whole, &mut cut, &mut selected] {
        screen.print(history.as_bytes());
    }
    for step in steps.iter().take(20) {
        let text = selected.selected_text();
        take(step, &mut selected, usize::MAX);
        check(&mut selected);
        if matches!(step, Step::Select(..) | Step::Delayed(..)) {
            continue;
        }
        let now = selected.selected_text();
        assert!(now.is_none() || now == text, "{text:?} became {now:?}");
        take(step, &mut whole, usize::MAX);
        take(step, &mut cut, 3);
        assert_eq!(check(&mut whole), check(&mut cut));
    }
    whole.finish();
    cut.finish();
    assert_eq!(check(&mut whole), check(&mut cut));
});
