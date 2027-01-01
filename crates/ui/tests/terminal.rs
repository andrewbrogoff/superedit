//! What a terminal shows, and the thread that works it out.

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::{Config, Term, TermMode, cell::Flags, test::TermSize};
use alacritty_terminal::vte::ansi::{Processor, Rgb};
use futures::executor::block_on_stream;
use proptest::{collection::vec, prelude::*, sample::Index, sample::select};
use protocol::{Outbox, TerminalAction, TerminalSize, ToBackend};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use ui::CellColour::{Default, Exact, Numbered};
use ui::terminal::{Colours, Cursor, CursorShape, End, Picture, Place, Run, Screen, Scroll, Style, Terminal, possible};

const SIZE: TerminalSize = sized(20, 5);
const PLAIN: Style = Style {
    letters: Default,
    behind: Default,
    bold: false,
    dim: false,
    reverse: false,
    underline: false,
    selected: false,
};
/// Longer than this only takes something that hangs.
const PATIENCE: Duration = Duration::from_secs(60);

const fn sized(columns: u16, rows: u16) -> TerminalSize {
    TerminalSize { columns, rows, cell_width: 8, cell_height: 16 }
}

fn colours() -> Colours {
    std::array::from_fn(|number| 0x123400 + number as u32)
}

fn screen_with(output: impl AsRef<[u8]>) -> Screen {
    let mut screen = Screen::new(SIZE, colours());
    screen.print(output.as_ref());
    screen
}

/// The text of each row, with the empty cells between two parts of it.
fn rows(picture: &Picture) -> Vec<String> {
    let row = |runs: &Vec<Run>| {
        let (mut text, mut column) = (String::new(), 0);
        for run in runs {
            assert!(run.column >= column, "{run:?} begins inside the one before");
            text += &" ".repeat(run.column - column);
            text += &run.text;
            let is_alone = run.is_wide || run.text.chars().any(|c| c == '\u{301}');
            column = run.column + if is_alone { 1 + usize::from(run.is_wide) } else { run.text.chars().count() };
        }
        assert!(column <= picture.columns);
        text.trim_end().to_string()
    };
    picture.rows.iter().map(row).collect()
}

fn first_row(output: impl AsRef<[u8]>) -> String {
    rows(&screen_with(output).picture()).swap_remove(0)
}

/// alacritty_terminal without anything of ours, and what it answers.
#[derive(Clone)]
struct Plain(Rc<RefCell<String>>);

impl EventListener for Plain {
    fn send_event(&self, event: Event) {
        let size = WindowSize { num_lines: 5, num_cols: 20, cell_width: 8, cell_height: 16 };
        *self.0.borrow_mut() += &match event {
            Event::PtyWrite(text) => text,
            Event::TextAreaSizeRequest(answer) => answer(size),
            Event::ColorRequest(number, answer) => {
                let [_, r, g, b] = colours()[number].to_be_bytes();
                answer(Rgb { r, g, b })
            }
            _ => String::new(),
        };
    }
}

/// Something that a program could print.
fn output() -> impl Strategy<Value = String> {
    const WHOLE: &str = "a|x\x1b[3b|\r\n\n\n\n\n\n|word |界|e\u{301}|🙂|\u{85}|\r|\n|\t|\x08|\x07|\x0e|\x0f|\x1a|\x1b|\x1b7|\x1b8|\x1bD|\x1bE|\x1bH|\x1bM|\x1bZ|\
        \x1bc|\x1b=|\x1b>|\x1b(0|\x1b)0|\x1b(B|\x1b#8|\x1b\\|\x1b\x07|\x1b\u{e9}|\x1b\x7f|\x1b[!p|\x1b[?2026h|\x1b[?2026l|\x1b]0;title\x07|\
        \x1b]2;other\x1b\\|\x1b]2;cut\x18|\x1b]10;?\x07|\x1b]4;3;?;200;?\x1b\\|\x1b]12;?\x07|\x1b[22;0t|\x1b[23;0t|\x1bPq#1~\x1b\\|\x1b_text\x1b\\";
    // Not `P`: there we differ on purpose, see `deleting_more_than_the_rest_of_a_row_leaves_what_is_before_the_cursor`.
    let numbered = "ABCDEFGHIJKLMSTXZ`acdefghlnrstu";
    prop_oneof![
        select(WHOLE.split('|').collect::<Vec<_>>()).prop_map(String::from),
        (0..30_u32, 0..30_u32, select(numbered.chars().collect::<Vec<_>>()))
            .prop_map(|(one, two, letter)| format!("\x1b[{one};{two}{letter}")),
        (1..6, 1..6).prop_map(|(top, bottom)| format!("\x1b[{top};{bottom}r")),
        (select(vec!["", "?"]), select(vec![1, 3, 4, 6, 7, 20, 25, 1047, 1049, 2004]), select(vec!["h", "l", "$p"]))
            .prop_map(|(mark, mode, change)| format!("\x1b[{mark}{mode}{change}")),
    ]
}

proptest! {
    /// The parts that we leave out of alacritty_terminal and those we add change nothing for ordinary output.
    #[test]
    fn a_program_sees_the_terminal_that_alacritty_makes(parts in vec(output(), 1..60)) {
        let output = parts.concat();
        let plain = Plain(Rc::default());
        let mut term = Term::new(Config::default(), &TermSize::new(20, 5), plain.clone());
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, output.as_bytes());
        parser.stop_sync(&mut term);
        let mut screen = screen_with(&output);
        screen.finish();

        prop_assert_eq!(String::from_utf8(screen.take_answers()).unwrap(), plain.0.take());
        let picture = screen.picture();
        let wanted = (0..5).map(|row| {
            let (mut text, mut column) = (String::new(), 0);
            while column < 20 {
                let cell = &term.grid()[Line(row)][Column(column)];
                let is_wide = cell.flags.contains(Flags::WIDE_CHAR);
                let has_both = column < 19 && term.grid()[Line(row)][Column(column + 1)].flags.contains(Flags::WIDE_CHAR_SPACER);
                let is_blank = cell.flags.contains(Flags::HIDDEN) || is_wide && !has_both;
                text.push(if is_blank || cell.c == '\t' { ' ' } else { cell.c });
                text.extend(cell.zerowidth().into_iter().flatten().filter(|_| !is_blank));
                column += if is_wide && has_both { 2 } else { 1 };
            }
            text.trim_end().to_string()
        });
        prop_assert_eq!(rows(&picture), wanted.collect::<Vec<_>>());
        let is_shown = term.mode().contains(TermMode::SHOW_CURSOR);
        let Cursor { row, column: shown, shape } = picture.cursor;
        prop_assert_eq!(shape != CursorShape::Hidden, is_shown);
        let Point { line, column } = term.grid().cursor.point;
        let is_second_half = term.grid()[line][column].flags.contains(Flags::WIDE_CHAR_SPACER);
        prop_assert_eq!(line, row);
        prop_assert!(column == shown || is_second_half && column == shown + 1);
    }

    /// A pipe cuts the output anywhere, also inside of a character.
    #[test]
    fn it_does_not_matter_how_output_is_cut(
        parts in vec(prop_oneof![4 => output().prop_map(String::into_bytes), 1 => vec(128..=255_u8, 1..4)], 1..40),
        cuts in vec(any::<Index>(), 0..20),
    ) {
        let output = parts.concat();
        let mut whole = screen_with(&output);
        whole.finish();
        let mut cuts: Vec<_> = cuts.iter().map(|cut| cut.index(output.len() + 1)).collect();
        cuts.sort_unstable();
        let mut cut = Screen::new(SIZE, colours());
        let (mut start, mut answers) = (0, Vec::new());
        for end in cuts.into_iter().chain([output.len()]) {
            cut.print(&output[start..end]);
            answers.extend(cut.take_answers());
            start = end;
        }
        cut.finish();
        answers.extend(cut.take_answers());
        prop_assert_eq!(answers, whole.take_answers());
        prop_assert_eq!(cut.picture(), whole.picture());
    }
}

/// tmux 3.8 recorded these programs in a terminal of 100 × 30 cells: the bytes that they sent, and then the text on its own screen.
#[test]
fn full_screen_programs_look_as_in_tmux() {
    for name in ["vim", "less", "htop"] {
        let read = |end| std::fs::read(format!("{}/tests/recorded/{name}.{end}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        for length in [17, usize::MAX] {
            let mut screen = Screen::new(sized(100, 30), colours());
            read("bin").chunks(length).for_each(|piece| screen.print(piece));
            let shown = rows(&screen.picture());
            let wanted = String::from_utf8(read("txt")).unwrap();
            assert!(wanted.lines().filter(|row| !row.is_empty()).count() > 20);
            assert_eq!(shown, wanted.lines().map(str::trim_end).collect::<Vec<_>>(), "{name}");
        }
    }
}

/// With the first bytes, vte 0.15.0 alone loses the space.
#[test]
fn invalid_bytes_are_seen_and_hide_nothing() {
    let mut screen = screen_with(b"e\xcc");
    screen.print(b"\x81 \xe2\x96\xb6");
    assert_eq!(rows(&screen.picture())[0], "e\u{301} ▶");
    assert_eq!(first_row(b"a\xffb\x81c\xe2\x96d\xf0\x9f\x1b[1me"), "a�b�c�d�e");
    let mut screen = screen_with(b"a\xf0\x9f\x99");
    assert_eq!(rows(&screen.picture())[0], "a");
    screen.finish();
    assert_eq!(rows(&screen.picture())[0], "a�");
}

#[test]
fn a_picture_says_how_each_cell_looks() {
    let run = |column, text: &str, style| Run { column, text: text.into(), is_wide: false, style };
    let mut screen = screen_with(
        "ab\x1b[1;31;44mcd\x1b[0;2;4;38;5;200m界e\u{301}f\x1b[0;7;48;2;1;2;3m  \x1b[0;8mxy\u{301}\x1b[0m.\r\n\n\x1b[42mz ",
    );
    let bold = Style { letters: Numbered(1), behind: Numbered(4), bold: true, ..PLAIN };
    let dim = Style { letters: Numbered(200), dim: true, underline: true, ..PLAIN };
    let picture = screen.picture();
    assert_eq!(
        picture.rows[0],
        [
            run(0, "ab", PLAIN),
            run(2, "cd", bold),
            Run { is_wide: true, ..run(4, "界", dim) },
            run(6, "e\u{301}", dim),
            run(7, "f", dim),
            run(8, "  ", Style { behind: Exact(0x010203), reverse: true, ..PLAIN }),
            run(10, "  .", PLAIN),
        ]
    );
    assert_eq!(picture.rows[1..4], [vec![], vec![run(0, "z ", Style { behind: Numbered(2), ..PLAIN })], vec![]]);
    assert_eq!((picture.columns, picture.rows.len()), (20, 5));
    // An underlined space can be seen. A bold one cannot.
    screen.print(b"\x1b[H\x1b[0;4m \x1b[2;1H\x1b[0;1m \x1b[3;1H\x1b[0;7m ");
    let picture = screen.picture();
    assert_eq!(picture.rows[0][0], run(0, " ", Style { underline: true, ..PLAIN }));
    assert_eq!(picture.rows[1], []);
    assert_eq!(picture.rows[2][0], run(0, " ", Style { reverse: true, ..PLAIN }));
}

/// ncurses asks for this after the window got narrower. alacritty_terminal 0.26.0 alone clears some of that.
#[test]
fn deleting_more_than_the_rest_of_a_row_leaves_what_is_before_the_cursor() {
    let row = "abcdefghijklmnopqrst";
    for (before, count) in (0..20).flat_map(|before| (1..=25).map(move |count| (before, count))) {
        let left = row[..before].to_owned() + row.get(before + count..).unwrap_or("");
        assert_eq!(first_row(format!("{row}\x1b[1;{}H\x1b[{count}P", before + 1)), left);
    }
}

/// A program can delete one half of a wide character.
#[test]
fn half_a_character_is_blank() {
    let picture = screen_with("界ab\x1b[1;1H\x1b[P").picture();
    assert_eq!(rows(&picture)[0], " ab");
    assert_eq!(picture.cursor.column, 0);
    assert_eq!(first_row("界ab\x1b[1;2H\x1b[P"), " ab");
}

#[test]
fn the_cursor_is_where_the_program_wants_it() {
    let mut screen = screen_with("a\r\n界\x08");
    let mut cursor_after = |output: &str| {
        screen.print(output.as_bytes());
        screen.picture().cursor
    };
    let cursor = Cursor { row: 1, column: 0, shape: CursorShape::Block };
    assert_eq!(cursor_after(""), cursor);
    assert_eq!(cursor_after("\x1b[4 q"), Cursor { shape: CursorShape::Underline, ..cursor });
    assert_eq!(cursor_after("\x1b[6 q\x1b[3;7H"), Cursor { row: 2, column: 6, shape: CursorShape::Beam });
    // It keeps its place, because an input method still writes there.
    assert_eq!(cursor_after("\x1b[?25l"), Cursor { row: 2, column: 6, shape: CursorShape::Hidden });
}

#[test]
fn a_program_can_ask_for_colours_and_change_them() {
    let mut screen = screen_with("\x1b]11;?\x07\x1b]4;1;rgb:ff/80/00;1;?\x1b\\\x1b[31ma\x1b[14t");
    let answers = "\x1b]11;rgb:1212/3535/0101\x07\x1b]4;1;rgb:ffff/8080/0000\x1b\\\x1b[4;80;160t";
    assert_eq!(String::from_utf8(screen.take_answers()).unwrap(), answers);
    assert_eq!(screen.picture().rows[0][0].style.letters, Exact(0xff8000));
    screen.print(b"\x1b]104;1\x07");
    assert_eq!(screen.picture().rows[0][0].style.letters, Numbered(1));
}

#[test]
fn a_program_cannot_reach_the_clipboard() {
    let mut screen = screen_with("\x1b]52;c;c2VjcmV0\x07\x1b]52;c;?\x07a");
    assert!(screen.take_answers().is_empty());
    assert_eq!(rows(&screen.picture())[0], "a");
}

/// A long text for the terminal is not cut: a part of it could mean something else.
#[test]
fn a_long_title_is_left_out() {
    let title_after = |pieces: &[&str]| {
        let mut screen = screen_with("\x1b]2;first\x07");
        pieces.iter().for_each(|piece| screen.print(piece.as_bytes()));
        assert_eq!(rows(&screen.picture())[0], "after");
        screen.picture().title
    };
    // With the `2;` that is as much as fits.
    let most = "x".repeat(4094);
    assert_eq!(title_after(&["\x1b]2;", &most, "\x07after"]), most);
    assert_eq!(title_after(&["\x1b]2;", &most, "x\x07after"]), "first");
    assert_eq!(title_after(&["\x1b", "]2;", &most, &most, "\x1b\\after"]), "first");
    // These may stand inside.
    for sign in ["\x07", "\x7f", "\x1b"] {
        assert_eq!(title_after(&["\x1b", sign, "]2;short\x07after"]), "short");
        assert_eq!(title_after(&["\x1b", sign, "]2;", &most, "x\x07after"]), "first");
    }
    assert_eq!(title_after(&["\x1b]2;\x07after"]), "");
    assert_eq!(title_after(&["\x1bcafter"]), "");
    // The program puts the title aside and takes it back, but there was none.
    assert_eq!(screen_with("\x1b[22;0t\x1b]2;title\x07\x1b[23;0t").picture().title, "");
}

#[test]
fn a_character_takes_only_a_few_signs() {
    let marks = "\u{301}".repeat(100);
    let last = "\x1b[1;20H";
    for (output, base) in [
        (format!("a{marks}"), 'a'),
        (format!("界{marks}"), '界'),
        // This repeats the last sign.
        ("a\u{301}\x1b[65535b".into(), 'a'),
        // The cursor comes back.
        (format!("a\u{301}{}", "\x1b[1;2H\u{301}".repeat(100)), 'a'),
        (format!("{last}b{marks}"), 'b'),
        // Without wrapping, a wide character finds no room there, and the one before it gets the signs.
        (format!("\x1b[?7l{last}c{}", format!("界{marks}").repeat(9)), 'c'),
    ] {
        let mut screen = screen_with(&output);
        let run = screen.picture().rows[0].pop().unwrap();
        assert_eq!(run.text, format!("{base}{}", "\u{301}".repeat(8)));
        screen.print(b"\x1b[2;1Hok");
        assert_eq!(rows(&screen.picture())[1], "ok");
    }
}

#[test]
fn a_program_that_never_stops_asking_gets_only_some_answers() {
    let mut screen = screen_with("\x1b[c".repeat(100_000));
    let answers = screen.take_answers();
    assert!((60_000..=65_536).contains(&answers.len()), "{}", answers.len());
    screen.print(b"\x1b[c");
    assert_eq!(screen.take_answers(), b"\x1b[?6c");
}

/// Both screens and the history together have at most a million cells.
#[test]
fn the_history_is_what_the_screen_leaves() {
    let lines = "x\r\n".repeat(11_000);
    for ((columns, rows), total) in [((200, 60), 4_940), ((80, 24), 10_024), ((1000, 500), 500), ((900, 500), 611)] {
        let mut screen = Screen::new(sized(columns, rows), colours());
        screen.print(lines.as_bytes());
        assert_eq!(screen.total_rows(), total, "{columns} × {rows}");
        // In this order the history once has to become smaller first, and once can only grow later.
        for size in [sized(1000, 500), sized(200, 60), sized(400, 60)] {
            screen.resize(size);
            screen.print(lines.as_bytes());
            let most = 1_000_000 / usize::from(size.columns) - usize::from(size.rows);
            assert_eq!(screen.total_rows(), most);
        }
    }
}

/// A narrow row takes fewer cells, so there is room for more of them.
#[test]
fn a_narrower_screen_keeps_what_fits() {
    let mut screen = Screen::new(sized(200, 60), colours());
    screen.print(&vec![b'x'; 960_000]);
    assert_eq!(screen.total_rows(), 4_800);
    screen.resize(sized(100, 60));
    assert_eq!(screen.total_rows(), 9_600);
}

/// Old rows come back when there is more room.
#[test]
fn a_larger_screen_shows_the_history() {
    let mut screen = screen_with("one\r\ntwo\r\n3\r\n4\r\n5\r\nsix seven eight");
    assert!(screen.take_change() && !screen.take_change());
    assert_eq!(rows(&screen.picture())[0], "two");
    screen.resize(sized(20, 8));
    assert!(screen.take_change());
    assert_eq!(rows(&screen.picture()), ["one", "two", "3", "4", "5", "six seven eight", "", ""]);
    screen.resize(sized(10, 8));
    assert_eq!(rows(&screen.picture())[4..6], ["six seven", "eight"]);
    assert_eq!(screen.picture().columns, 10);
}

#[test]
fn wild_sizes_become_possible_ones() {
    let size = |columns, rows, cell_width, cell_height| TerminalSize { columns, rows, cell_width, cell_height };
    assert_eq!(possible(size(0, 0, 0, 0)), size(2, 1, 1, 1));
    assert_eq!(possible(size(u16::MAX, u16::MAX, u16::MAX, u16::MAX)), size(1000, 500, 65, 131));
    assert_eq!(possible(sized(200, 60)), sized(200, 60));
    let mut screen = Screen::new(size(0, 0, 9, 9), colours());
    screen.print("界\x1b[14t".as_bytes());
    assert_eq!(rows(&screen.picture()), ["界"]);
    screen.resize(size(u16::MAX, u16::MAX, 65, 131));
    screen.print(b"\x1b[14t");
    assert_eq!(screen.take_answers(), b"\x1b[4;9;18t\x1b[4;65500;65000t");
}

#[test]
fn a_half_finished_update_is_not_shown() {
    let start = Instant::now();
    let mut screen = screen_with("old\x1b[?2026h\rnew");
    assert!(screen.take_change());
    assert_eq!(rows(&screen.picture())[0], "old");
    let end = screen.update_ends().unwrap();
    assert!(end >= start + Duration::from_millis(150));
    // To begin once more does not give it more time.
    screen.print(b"\x1b[?2026h!");
    assert_eq!(screen.update_ends(), Some(end));
    assert!(!screen.take_change());
    // This one is finished, and the next begins.
    screen.print(b"\x1b[?2026l\x1b[?2026h\rnext");
    assert!(screen.take_change());
    assert_eq!(rows(&screen.picture())[0], "new!");
    assert!(screen.update_ends().unwrap() > end);
    screen.end_update();
    assert!(screen.take_change() && screen.update_ends().is_none());
    assert_eq!(rows(&screen.picture())[0], "next");
}

/// The second update starts in the same command that shows the cursor.
#[test]
fn the_next_update_holds_back_both_text_and_answers() {
    let output = b"\x1b[?2026hone\x1b[?2026l\x1b[?25;2026h\rtwo\x1b[6n";
    for cut in 0..=output.len() {
        let mut screen = screen_with(&output[..cut]);
        screen.print(&output[cut..]);
        assert_eq!(rows(&screen.picture())[0], "one", "cut at {cut}");
        assert!(screen.take_answers().is_empty());
        assert!(screen.update_ends().is_some());
        screen.finish();
        assert_eq!(rows(&screen.picture())[0], "two");
        assert_eq!(screen.take_answers(), b"\x1b[1;4R");
    }
}

/// The repeated start still fits in vte's buffer, with room for at most one more byte. Splitting the first é
/// there would make vte swallow the t. Starting a new update would hide the whole word and its reply.
#[test]
fn filling_an_update_does_not_begin_another_one() {
    let start = b"\x1b[?2026h";
    let padding = vec![0; (2 << 20) - 2 - start.len()];
    let last = "\x1b[?2026hété\x1b[6n".as_bytes();
    for spare in 0..=1 {
        for cut in [0, start.len(), start.len() + "é".len()] {
            let mut screen = screen_with(start);
            screen.print(&padding[spare..]);
            screen.print(&last[..cut]);
            assert_eq!(screen.update_ends().is_some(), cut <= start.len());
            screen.print(&last[cut..]);
            assert_eq!(rows(&screen.picture())[0], "été");
            assert_eq!(screen.take_answers(), b"\x1b[1;4R");
        }
    }
}

/// A terminal with its thread, seen from the window and from the backend.
struct Window {
    terminal: Terminal,
    signals: mpsc::Receiver<()>,
    outbox: Arc<Outbox>,
    sent: mpsc::Receiver<TerminalAction>,
}

impl Window {
    fn open(size: TerminalSize) -> Self {
        let outbox = Arc::new(Outbox::new());
        let (terminal, signals) = Terminal::new(7, size, colours(), outbox.clone());
        let (signal, next) = mpsc::channel();
        thread::spawn(move || block_on_stream(signals).for_each(|()| signal.send(()).unwrap_or_default()));
        let (send, sent) = mpsc::channel();
        let queue = outbox.clone();
        thread::spawn(move || {
            while let Some(ToBackend::Terminal { id: 7, action }) = queue.next() {
                let _ = send.send(action);
            }
        });
        Self { terminal, signals: next, outbox, sent }
    }

    fn next_sent(&self) -> TerminalAction {
        self.sent.recv_timeout(PATIENCE).expect("the thread sent nothing more")
    }

    /// All that is sent until some output is confirmed, with the confirmation at the end.
    fn sent_until_parsed(&self) -> Vec<TerminalAction> {
        let mut sent = vec![self.next_sent()];
        while !matches!(sent.last(), Some(TerminalAction::Parsed { .. })) {
            sent.push(self.next_sent());
        }
        sent
    }

    /// Draws each new picture until one has this as a row.
    fn draws(&mut self, row: &str) -> Arc<Picture> {
        loop {
            let picture = self.terminal.picture();
            if rows(&picture).iter().any(|shown| shown == row) {
                return picture;
            }
            self.signals.recv_timeout(PATIENCE).unwrap_or_else(|_| panic!("the last picture is {picture:?}"));
        }
    }
}

#[test]
fn a_focus_change_alone_wakes_the_terminal() {
    let window = Window::open(SIZE);
    let request = b"\x1b[?1004h";
    window.terminal.print(request.to_vec());
    assert_eq!(window.next_sent(), TerminalAction::Parsed { through: request.len() as u64 });

    // Printing or taking a picture here could wake the worker and hide a missed notification.
    for (focused, report) in [(true, b"\x1b[I"), (false, b"\x1b[O")] {
        window.terminal.set_focus(focused);
        assert_eq!(window.next_sent(), TerminalAction::Answer(report.to_vec()));
    }
    window.outbox.close();
}

/// The program waits for each confirmation, so it has to come, also if the user looks at something else.
#[test]
fn a_hidden_terminal_goes_on_without_making_pictures() {
    let mut window = Window::open(SIZE);
    window.terminal.print(b"first".to_vec());
    window.draws("first");
    let mut through = 5;
    assert_eq!(window.next_sent(), TerminalAction::Parsed { through });
    for number in 0..300 {
        let line = format!("\r\n{number}");
        through += line.len() as u64;
        window.terminal.print(line.into());
        assert_eq!(window.next_sent(), TerminalAction::Parsed { through });
    }
    // Only one more was made, right after the last look.
    let next = window.terminal.picture();
    assert_eq!(rows(&next), ["first", "0", "", "", ""]);
    assert_eq!(rows(&window.draws("299")), ["295", "296", "297", "298", "299"]);
}

/// Neither a key nor the window waits for the thread, however busy that is. And of many sizes, only the last matters.
#[test]
fn the_window_never_waits() {
    let mut window = Window::open(SIZE);
    window.terminal.print("a\x1b[65535b".repeat(100).into());
    let key = TerminalAction::Input(b"k".to_vec());
    for columns in 30..=60 {
        window.terminal.resize(sized(columns, 5));
    }
    window.terminal.picture();
    window.terminal.set_colours([0xffffff; 259]);
    window.outbox.push(ToBackend::Terminal { id: 7, action: key.clone() });
    let mut sent = window.sent_until_parsed();
    window.terminal.print(b"\r\n\x1b]10;?\x07\x1b[6nlast".to_vec());
    sent.extend(window.sent_until_parsed());
    assert!(sent.contains(&key), "{sent:?}");
    let sizes: Vec<_> = sent.iter().filter(|action| matches!(action, TerminalAction::Resize(_))).collect();
    // On a busy computer, the thread can get its turn between two of them.
    assert!(sizes.len() < 31 && sizes.last() == Some(&&TerminalAction::Resize(sized(60, 5))), "{sizes:?}");
    // The program gets its answers before it may print more.
    let answers = b"\x1b]10;rgb:ffff/ffff/ffff\x07\x1b[5;1R".to_vec();
    assert!(sent.contains(&TerminalAction::Answer(answers)), "{sent:?}");
    assert_eq!(window.draws("last").columns, 60);
}

#[test]
fn the_backend_hears_of_a_size_that_was_not_possible() {
    let window = Window::open(sized(1, 5));
    window.terminal.set_colours(colours());
    assert_eq!(window.next_sent(), TerminalAction::Resize(sized(2, 5)));
}

/// It says that more comes, and then nothing does. Or it says so again and again.
#[test]
fn an_update_without_an_end_is_shown_after_a_while() {
    let mut window = Window::open(SIZE);
    window.terminal.print(b"\x1b[?2026hhalf".to_vec());
    window.draws("half");
    let mut through = 12;
    window.next_sent();
    while !rows(&window.terminal.picture()).contains(&"more".into()) {
        let output = b"\x1b[?2026h\rmore".to_vec();
        through += output.len() as u64;
        assert!(through < 2 << 20, "only the full buffer of vte has shown it");
        window.terminal.print(output);
        assert_eq!(window.next_sent(), TerminalAction::Parsed { through });
        thread::sleep(Duration::from_millis(1));
    }
}

/// Not before the time is over, whatever else happens meanwhile.
#[test]
fn an_update_may_come_in_pieces() {
    let look_quickly = || {
        let window = Window::open(SIZE);
        let start = Instant::now();
        for piece in ["old\x1b[?2026hhalf", " more", " and more"] {
            window.terminal.print(piece.into());
            window.next_sent();
            window.terminal.picture();
        }
        // On a slow machine, the time can be over by now.
        let shown = rows(&window.terminal.picture()).swap_remove(0);
        (start.elapsed() < Duration::from_millis(100)).then_some(shown)
    };
    assert_eq!((0..100).find_map(|_| look_quickly()).expect("this machine is too slow"), "old");
}

#[test]
fn the_last_picture_stays_after_the_end() {
    let exited = End::Exited { code: Some(3), reason: String::new() };
    for (first, second) in [(exited.clone(), End::BackendLost), (End::BackendLost, exited)] {
        let mut window = Window::open(SIZE);
        window.terminal.print(b"last\xe2".to_vec());
        assert_eq!(window.terminal.end(), None);
        window.terminal.finish(first.clone());
        window.terminal.finish(second);
        assert_eq!(window.terminal.end(), Some(&first));
        window.draws("last�");
        // It still follows the size of the window.
        window.terminal.resize(sized(3, 5));
        window.draws("t�");
        let Window { terminal, signals, .. } = window;
        drop(terminal);
        let start = Instant::now();
        loop {
            match signals.recv_timeout(PATIENCE.saturating_sub(start.elapsed())) {
                Ok(()) if start.elapsed() < PATIENCE => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                _ => panic!("the terminal worker did not stop"),
            }
        }
    }
}

/// A paste waits for the answer, on the thread of the window.
#[test]
fn the_newest_mode_is_known_soon_or_not_at_all() {
    let window = Window::open(SIZE);
    window.terminal.print(b"\x1b[?2026h\x1b[?2004h".to_vec());
    assert!(window.terminal.newest_mode().unwrap().contains(TermMode::BRACKETED_PASTE));
    assert!(window.terminal.mode().contains(TermMode::BRACKETED_PASTE), "a key right after it finds the same");
    // The backend would never send so much at once.
    window.terminal.print(vec![b'x'; 50_000_000]);
    let start = Instant::now();
    assert_eq!(window.terminal.newest_mode(), None);
    assert!(start.elapsed() < Duration::from_secs(5));
}

/// Rows beyond the screen, from the beginning of the first to the end of the last.
fn select_all(screen: &mut Screen) {
    screen.scroll(Scroll::Top);
    screen.select(1, at(0, 0));
    screen.scroll(Scroll::Bottom);
    screen.extend_selection(Place { row: 999, column: 999, is_right: true });
}

/// In the left half of a cell.
fn at(row: usize, column: usize) -> Place {
    Place { row, column, is_right: false }
}

fn trimmed(text: &str) -> String {
    text.lines()
        .map(|line| line.trim_end_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end_matches('\n')
        .into()
}

/// The line without the tabs that begin in the last cell of a row or behind it. They find no room, as in other terminals.
fn with_kept_tabs(line: &[&str], columns: usize) -> String {
    let (mut kept, mut column) = (String::new(), 0);
    for character in line.concat().chars() {
        if character == '\t' && column >= columns - 1 {
            column %= columns;
            continue;
        }
        kept.push(character);
        column = match character {
            '\t' => (column / 8 * 8 + 8).min(columns - 1),
            '\u{301}' => column,
            _ => {
                let width = if "界🙂".contains(character) { 2 } else { 1 };
                if column + width > columns { width } else { column + width }
            }
        };
    }
    kept
}

proptest! {
    /// However narrow the window is, and also if it changes its width.
    #[test]
    fn what_is_copied_is_what_was_printed(
        lines in vec(vec(select(vec!["a", "word ", " ", "界", "e\u{301}", "🙂", "\t"]), 0..30), 1..12),
        first in 2..70_u16,
        second in 2..70_u16,
        rows in 1..9_u16,
    ) {
        let mut screen = Screen::new(sized(first, rows), colours());
        screen.print(lines.iter().map(|line| line.concat()).collect::<Vec<_>>().join("\r\n").as_bytes());
        screen.resize(sized(second, rows));
        select_all(&mut screen);
        let text = lines.iter().map(|line| with_kept_tabs(line, first.into())).collect::<Vec<_>>().join("\n");
        prop_assert_eq!(trimmed(&screen.selected_text().unwrap_or_default()), trimmed(&text));
    }

    /// Whatever a program does, the older rows that somebody reads stay in view until the program has them forgotten.
    #[test]
    fn older_rows_stay_in_view(outputs in vec((output(), 0..9_usize), 1..60)) {
        let mut screen = screen_with("1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8");
        for (output, back) in outputs {
            screen.scroll_to(back);
            let before = screen.picture();
            screen.print(output.as_bytes());
            let after = screen.picture();
            prop_assert!(after.back <= after.history);
            let older = before.back.min(after.back).min(5);
            prop_assert_eq!(&after.rows[..older], &before.rows[..older], "{:?}", output);
        }
    }

    /// Whatever a program does, nobody copies something else than what they have selected.
    #[test]
    fn a_selection_stays_with_its_text_or_goes(
        before in vec(output(), 1..60),
        [one, other] in [(0..5_usize, 0..20_usize), (0..5, 0..20)],
        (clicks, back) in (1..4_usize, 0..4_usize),
        after in vec((output(), 0..12_u16, prop_oneof![Just(20), 2..30_u16]), 1..20),
    ) {
        let mut screen = screen_with(before.concat());
        screen.scroll_to(back);
        screen.select(clicks, at(one.0, one.1));
        screen.extend_selection(at(other.0, other.1));
        let text = screen.selected_text();
        for (output, rows, columns) in after {
            screen.print(output.as_bytes());
            if rows > 0 {
                screen.resize(sized(columns, rows));
            }
            let now = screen.selected_text();
            prop_assert!(now.is_none() || now == text, "{text:?} became {now:?} after {output:?}");
            screen.picture();
        }
    }
}

#[test]
fn older_rows_stay_in_view_until_they_are_forgotten() {
    let mut screen = screen_with("0\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7");
    let state = |screen: &Screen| {
        let picture = screen.picture();
        (rows(&picture).swap_remove(0), picture.back, picture.history, picture.cursor.row)
    };
    assert_eq!(state(&screen), ("3".into(), 0, 3, 4));
    screen.take_change();
    screen.scroll(Scroll::Delta(1));
    assert!(screen.take_change());
    assert_eq!(state(&screen), ("2".into(), 1, 3, 5));
    screen.print(b"\r\n8\r\n9");
    assert_eq!(state(&screen), ("2".into(), 3, 5, 7));
    screen.take_change();
    screen.scroll_to(4);
    assert_eq!(state(&screen).0, "1");
    assert!(screen.take_change());
    screen.scroll(Scroll::Delta(0));
    assert!(!screen.take_change(), "it is the same picture");
    screen.scroll_to(usize::MAX);
    assert_eq!(state(&screen).1, 5);
    // The rows of a narrower window are others, and there are more of them. All still belong to the text.
    screen.print(format!("\r\n{}", "word ".repeat(12)).as_bytes());
    screen.resize(sized(7, 5));
    let picture = screen.picture();
    assert!(picture.back > 0 && picture.back <= picture.history, "{picture:?}");
    let limit = 1_000_000 / 7;
    screen.scroll(Scroll::Bottom);
    screen.scroll(Scroll::Delta(2));
    screen.print("\r\n".repeat(limit + 10).as_bytes());
    let picture = screen.picture();
    assert_eq!((picture.back, picture.history), (screen.total_rows() - 5, screen.total_rows() - 5));
    screen.print(b"\x1b[3J");
    assert_eq!((screen.picture().back, screen.picture().history), (0, 0), "the program has them forgotten");
}

#[test]
fn older_rows_stay_in_view_also_if_only_lower_ones_scroll() {
    let mut screen = screen_with("0\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7");
    // How far back the user looks after the program has printed this.
    let back = |screen: &mut Screen, output: &str| {
        screen.scroll_to(1);
        let before = rows(&screen.picture()).swap_remove(0);
        screen.print(output.as_bytes());
        assert_eq!(rows(&screen.picture())[0], before, "{output:?}");
        screen.picture().back
    };
    for output in [
        "\x1b[2;5r\x1b[5;1H\n",
        "\x1b[5;20Hab",
        "\x1b[5;20Ha\t",
        "\x1bE",
        "\x1b[2S",
        "\x1b[4;2r\x1b[5;1H\n",
        "\x1b[?25l\x1b[5;1H\n",
    ] {
        assert_eq!(back(&mut screen, output), 1, "no row becomes an older one after {output:?}");
    }
    screen.resize(TerminalSize { cell_width: 9, ..SIZE });
    assert_eq!(back(&mut screen, "\x1b[5;1H\n"), 1, "other letters change no rows");
    screen.resize(sized(20, 6));
    assert_eq!(back(&mut screen, "\x1b[6;1H\n"), 2, "another size lets all rows scroll");
    assert_eq!(back(&mut screen, "\x1b[3;1H\x1b[M"), 1);
    assert_eq!(back(&mut screen, "\x1b[H\x1b[M"), 2);
    for output in ["\x1b[?3h\x1b[6;1H\n", "\x1b[?3l\x1b[6;1H\n"] {
        screen.print(b"\x1b[2;5r");
        assert_eq!(back(&mut screen, output), 2, "a program that asks for another width gets all rows");
    }
    screen.print(b"\x1b[2;5r\x1bc0\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6");
    assert_eq!(back(&mut screen, "\n"), 2, "and so does a reset");
}

/// What is selected, as the picture marks it.
fn marked(screen: &Screen) -> Vec<(usize, String)> {
    let runs = screen.picture().rows.into_iter().enumerate();
    let runs = runs.flat_map(|(row, runs)| runs.into_iter().map(move |run| (row, run)));
    runs.filter(|(_, run)| run.style.selected).map(|(row, run)| (row, run.text)).collect()
}

#[test]
fn a_delayed_press_selects_the_row_in_the_picture_even_when_history_is_full() {
    for (earlier, newline) in [(0, "\r\n"), (12, "\r\n"), (10_000, "\r\n"), (10_000, "\x1bE")] {
        let mut screen = screen_with("old\r\n".repeat(earlier));
        screen.print(b"first\r\nsecond\r\nthird\r\nfourth\r\nlast");
        let seen = screen.picture();
        screen.print(format!("{newline}new{newline}newer").as_bytes());
        screen.press(&seen, 2, at(0, 1), false);
        assert_eq!(screen.selected_text().as_deref(), Some("first"), "{earlier}");
        screen.press(&seen, 1, at(1, 6), true);
        assert_eq!(screen.selected_text().as_deref(), Some("first\nsecond"));
        screen.press(&seen, 2, at(3, 1), false);
        assert_eq!(screen.selected_text().as_deref(), Some("fourth"));
    }
}

#[test]
fn a_delayed_press_respects_scrollback_and_cannot_select_a_replacement_row() {
    let mut screen = screen_with("one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix");
    screen.scroll(Scroll::Top);
    let seen = screen.picture();
    screen.print(b"\r\nseven");
    screen.press(&seen, 2, at(0, 0), false);
    assert_eq!(screen.selected_text().as_deref(), Some("one"));
    screen.scroll(Scroll::Bottom);
    screen.print("other\r\n".repeat(10_000).as_bytes());
    screen.press(&seen, 2, at(0, 0), false);
    assert_eq!(screen.selected_text(), None);
}

#[test]
fn a_delayed_press_respects_fixed_rows_and_drops_replaced_text() {
    for (change, row, wanted) in [
        ("\x1b[1;3r\x1b[S", 4, Some("five")),
        ("\x1b[1;3r\x1b[S", 1, Some("two")),
        ("\x1b[2;5r\x1b[S", 2, None),
        ("\x1b[T", 2, None),
        ("\x1b[?1049h\x1b[Hother", 0, None),
        ("\x1b[Hother", 0, None),
    ] {
        let mut screen = screen_with("one\r\ntwo\r\nthree\r\nfour\r\nfive");
        let seen = screen.picture();
        screen.print(change.as_bytes());
        screen.press(&seen, 2, at(row, 1), false);
        assert_eq!(screen.selected_text().as_deref(), wanted, "{change:?} at {row}");
    }
}

#[test]
fn a_delayed_press_does_not_guess_between_identical_rows_or_screens() {
    let mut screen = screen_with("one\r\ntwo\r\nthree\r\nsame\r\nsame");
    let seen = screen.picture();
    screen.print(b"\x1b[1;3r\x1b[S");
    screen.press(&seen, 2, at(4, 1), false);
    assert_eq!(screen.selected_text(), None, "both the fixed row and the row above match");
    let seen = screen.picture();
    screen.print(b"\x1b[?1049h\x1b[Htwo");
    screen.press(&seen, 2, at(0, 1), false);
    assert_eq!(screen.selected_text(), None, "the same word is on the second screen");
}

#[test]
fn a_delayed_drag_cannot_cross_rows_that_moved_without_adding_history() {
    for (setup, shift, row) in [("\x1b[?1049h", "\x1b[2S", 0), ("", "\x1b[2;5r\x1b[2S", 0), ("", "\x1b[2T", 2)] {
        let mut screen = screen_with(format!("{setup}same\r\nold\r\nsame\r\nnew\r\nsame"));
        let seen = screen.picture();
        screen.print(shift.as_bytes());
        screen.press(&seen, 1, at(row, 0), false);
        screen.drag(&seen, at(row + 2, 4));
        assert_eq!(screen.selected_text(), None, "{setup:?} {shift:?}");
    }
}

#[test]
fn a_delayed_press_survives_moving_the_cursor_without_scrolling() {
    for change in ["\x1b[H\n", "\x1b[2H\x1bM", "\x1b[1;20Hx", "\x1b[H\t", "\x1b[5H\x1b[J"] {
        let mut screen = screen_with("\x1b[?1049hone\r\ntwo\r\nthree\r\nfour\r\nfive");
        let seen = screen.picture();
        screen.print(change.as_bytes());
        screen.press(&seen, 2, at(2, 0), false);
        assert_eq!(screen.selected_text().as_deref(), Some("three"), "{change:?}");
    }
}

#[test]
fn a_delayed_drag_cannot_pick_up_new_output_above_a_fixed_footer() {
    let mut screen = screen_with("one\r\ntwo\r\nthree\r\nfour\r\nfive");
    let seen = screen.picture();
    screen.print(b"\x1b[1;3r\x1b[S\x1b[3;1Hnew");
    screen.press(&seen, 1, at(1, 0), false);
    screen.drag(&seen, at(3, 4));
    assert_eq!(screen.selected_text(), None);
}

#[test]
fn a_delayed_press_cannot_include_the_unseen_continuation_of_a_line() {
    for clicks in [2, 3] {
        let mut screen = screen_with("\r\n\r\n\r\n\r\nabcdefghijklmnopqrst");
        let seen = screen.picture();
        screen.print(b"XYZ");
        screen.press(&seen, clicks, at(4, 1), false);
        assert_eq!(screen.selected_text(), None, "{clicks} clicks");
        let now = screen.picture();
        screen.press(&now, clicks, at(3, 1), false);
        assert_eq!(screen.selected_text().as_deref(), Some("abcdefghijklmnopqrstXYZ"));
        screen.scroll(Scroll::Top);
        let back = screen.picture();
        screen.press(&back, clicks, at(4, 1), false);
        assert_eq!(screen.selected_text().as_deref(), Some("abcdefghijklmnopqrstXYZ"));
        screen.print(b"MORE");
        screen.press(&back, clicks, at(4, 1), false);
        assert_eq!(screen.selected_text(), None, "the continuation below the picture changed");
    }
}

#[test]
fn a_delayed_extension_keeps_the_end_that_was_scrolled_out_of_view() {
    for shift in [false, true] {
        let mut screen = screen_with("one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix\r\nseven\r\neight\r\nnine\r\nten");
        let live = screen.picture();
        screen.press(&live, 1, at(3, 4), false);
        screen.scroll_to(2);
        assert!(screen.extend_selection(at(0, 0)));
        let seen = screen.picture();
        screen.print(b"\r\nnext");
        if shift {
            screen.press(&seen, 1, at(0, 1), true);
        } else {
            screen.drag(&seen, at(0, 1));
        }
        assert_eq!(screen.selected_text().as_deref(), Some("our\nfive\nsix\nseven\neight\nnine"));
    }
}

#[test]
fn an_extension_cannot_cross_unselected_output_below_the_old_picture() {
    let mut screen = screen_with("one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix\r\nseven\r\neight\r\nnine\r\nten");
    screen.select(1, at(3, 4));
    screen.extend_selection(at(3, 0));
    screen.scroll_to(3);
    let seen = screen.picture();
    screen.print(b"\x1b[3;1HOTHER\x1b[5;1H\r\nnext");
    assert_eq!(screen.selected_text().as_deref(), Some("nine"));
    screen.press(&seen, 1, at(0, 0), true);
    assert_eq!(screen.selected_text(), None, "the hidden row before nine was never selected");
}

#[test]
fn a_delayed_press_and_drag_follow_the_same_row() {
    let mut screen = screen_with("first word\r\nsecond\r\nthird\r\nfourth\r\nlast");
    let seen = screen.picture();
    screen.print(b"\r\nnew");
    screen.press(&seen, 1, at(0, 0), false);
    screen.print(b"\r\nnewer");
    screen.drag(&seen, at(0, 5));
    assert_eq!(screen.selected_text().as_deref(), Some("first"));
    screen.print(b"\x1b[?1049h\x1b[Hother\r\nreplacement\r\ntext\r\nfour\r\nfive");
    let other = screen.picture();
    screen.print(b"\r\nsix");
    screen.press(&other, 2, at(0, 1), false);
    assert_eq!(screen.selected_text(), None);
    assert_eq!(screen.picture().history, 0);
}

#[test]
fn a_delayed_press_follows_a_row_that_a_wide_character_pushed_up() {
    let mut screen = screen_with("first\r\nsecond\r\nthird\r\nfourth\r\n1234567890123456789");
    let seen = screen.picture();
    screen.print("界".as_bytes());
    screen.press(&seen, 2, at(0, 1), false);
    assert_eq!(screen.selected_text().as_deref(), Some("first"));
}

#[test]
fn a_press_from_before_a_resize_cannot_land_in_another_cell() {
    for size in [sized(20, 6), sized(21, 5)] {
        let mut screen = screen_with("first\r\nsecond");
        let seen = screen.picture();
        screen.resize(size);
        screen.select(2, at(1, 1));
        screen.press(&seen, 2, at(0, 1), false);
        assert_eq!(screen.selected_text(), None);
    }
}

#[test]
fn a_selection_has_the_cells_of_which_it_reaches_the_middle() {
    let mut screen = screen_with("one two-three\r\n名前 (a b)\r\n\r\n\r\nlast");
    let right = |row, column| Place { row, column, is_right: true };
    let mut select = |clicks, from, to: Option<Place>| {
        screen.select(clicks, from);
        assert!(screen.take_change());
        if let Some(to) = to {
            assert!(screen.extend_selection(to) && screen.take_change());
        }
        assert_eq!(marked(&screen).is_empty(), screen.selected_text().is_none());
        (screen.selected_text(), marked(&screen))
    };
    let some = |text: &str, marks: &[(usize, &str)]| {
        (Some(text.to_string()), marks.iter().map(|(row, text)| (*row, text.to_string())).collect())
    };
    assert_eq!(select(1, at(0, 1), None), (None, vec![]));
    assert_eq!(select(1, at(0, 1), Some(right(0, 1))), some("n", &[(0, "n")]));
    assert_eq!(select(1, right(0, 1), Some(at(0, 3))), some("e", &[(0, "e")]));
    assert_eq!(select(1, right(0, 5), Some(at(0, 1))), some("ne tw", &[(0, "ne tw")]), "to the left");
    assert_eq!(select(1, right(1, 0), Some(right(1, 1))), some("名", &[(1, "名")]), "half of a wide character");
    assert_eq!(select(1, at(0, 11), Some(right(1, 1))), some("ee\n名", &[(0, "ee       "), (1, "名")]));
    assert_eq!(select(2, at(0, 5), None), some("two-three", &[(0, "two-three")]));
    assert_eq!(select(3, at(0, 5), None).0, Some("one two-three".into()));
    assert_eq!(select(4, at(0, 5), Some(at(1, 0))).0, Some("one two-three\n名前 (a b)".into()));
    assert_eq!(select(1, at(9, 90), None), (None, vec![]), "outside is the last cell");
    assert_eq!(select(1, at(4, 0), Some(at(9, 2))), some("la", &[(4, "la")]), "below the last row");
    let mut screen = screen_with("a row of 20 letters!");
    screen.select(1, at(0, 15));
    screen.extend_selection(at(0, 20));
    assert_eq!(screen.selected_text(), Some("ters!".into()), "beyond the right edge");
    let mut screen = screen_with("ab");
    screen.select(1, at(3, 0));
    screen.extend_selection(at(3, 9));
    assert_eq!(screen.selected_text(), None, "empty cells are no text");
    let mut screen = screen_with("ab");
    assert!(!screen.extend_selection(at(0, 1)), "nothing has begun");
    assert_eq!(screen.selected_text(), None);
}

#[test]
fn a_selection_stays_while_others_are_printed_and_goes_with_its_text() {
    let selected = |after: &str| {
        let mut screen = screen_with("one\r\ntwo\r\n\x1b[31mthree\r\n");
        screen.select(1, at(1, 0));
        screen.extend_selection(at(2, 5));
        screen.print(after.as_bytes());
        screen.selected_text().is_some_and(|text| {
            assert_eq!(text, "two\nthree");
            true
        })
    };
    for after in [
        "more",
        &"more\r\n".repeat(1000),
        "\x1b[H0",
        "\x1b[2;4Hx\x1b[2;4H ",
        "\x1b[2;1Htwo",
        "\x1b[L",
        "\x1b[2;1H\x1b[2L",
        "\x1b[3;6H!\x1b[K",
    ] {
        assert!(selected(after), "{after:?}");
    }
    for after in ["\x1b[2;1Ht0o", "\x1b[3;1H\x1b[K", "\x1b[2J", "\x1b[2;1H\x1b[M", "\x1b[?1049h", "\x1bc"] {
        assert!(!selected(after), "{after:?}");
    }
    let mut screen = screen_with("old\r\n\n\n\n\n\n");
    screen.scroll(Scroll::Top);
    screen.select(2, at(0, 0));
    for output in ["\x1b[H\x1b[L", "\x1b[H\x1bM", "\x1b[H\x1b[T"] {
        screen.print(output.as_bytes());
        assert_eq!(screen.selected_text(), Some("old".into()), "only the rows below it move after {output:?}");
    }
    screen.print("\r\n".repeat(1_000_000 / 20).as_bytes());
    assert_eq!(screen.selected_text(), None, "it is forgotten");

    let mut screen = screen_with("one\r\ntwo\r\n3\r\n4\r\n5\r\n6");
    screen.scroll(Scroll::Top);
    screen.select(1, at(0, 0));
    screen.extend_selection(at(1, 3));
    screen.print(b"\x1b[1;4H!\x1b[K");
    assert_eq!(screen.selected_text(), Some("one\ntwo".into()), "older and newer rows together");
    screen.resize(sized(19, 5));
    assert_eq!(screen.selected_text(), Some("one\ntwo".into()), "with another width, too");
    screen.resize(sized(2, 5));
    assert_eq!(screen.selected_text(), None, "the rows are others now");

    // Whether it begins just above the screen, or too far for a look.
    for rows in [6, 200] {
        let mut screen = screen_with("0123456789abcdefghij\r\n".to_string() + &"x\r\n".repeat(rows));
        select_all(&mut screen);
        screen.resize(sized(10, 5));
        assert_eq!(screen.selected_text(), None, "the first row is two now, {rows}");
    }

    let mut screen = screen_with("hello");
    screen.select(2, at(0, 0));
    screen.print(b"\x1b[?1049h\x1b[Hhello");
    assert_eq!(screen.selected_text(), None, "the second screen has another text, even with the same letters");

    let mut screen = screen_with("one");
    screen.select(2, at(0, 0));
    screen.resize(sized(19, 5));
    assert_eq!(screen.selected_text(), Some("one".into()), "another width changes nothing in this row");
    screen.print(b"\x1b[H\x1b[L");
    assert_eq!(screen.selected_text(), Some("one".into()), "it moves with its row");
    screen.print(b"\x1b[?2026h\x1b[2;1Htwo");
    assert_eq!(screen.selected_text(), Some("one".into()), "the change waits for the rest of the picture");
    screen.end_update();
    assert_eq!(screen.selected_text(), None);
}

#[test]
fn a_tab_is_copied_as_one() {
    let copied = |output: &str| {
        let mut screen = screen_with(output);
        screen.resize(sized(5, 5));
        select_all(&mut screen);
        screen.selected_text().map(|text| text.trim_end().to_string())
    };
    assert_eq!(copied("a\tb\t\tc").as_deref(), Some("a\tb\t\tc"));
    assert_eq!(copied("a\t  b").as_deref(), Some("a\t  b"));
    assert_eq!(copied("a\t\u{301}b").as_deref(), Some("a\t\u{301}b"), "an accent on a tab, too");
    assert_eq!(copied("a \u{301}").as_deref(), Some("a \u{301}"), "an accent on a space can be seen");
    assert_eq!(copied("a\tb\x1b[1;4Hxy").as_deref(), Some("a\txy   b"), "something was printed over it");
    assert_eq!(copied("a\tb\x1b[1;2Hx").as_deref(), Some("ax      b"), "and over its beginning");
    assert_eq!(copied("a\tb\x1b[1;4H\tc").as_deref(), Some("a\t\tc"), "another begins in it");
    assert_eq!(copied("a\tb\x1b[1;5H\x1b[2X\x1b[1;2H\tc").as_deref(), Some("a\tc"), "another in its place");
    assert_eq!(copied("a\t\x1b[1;2Hx\r\nb").as_deref(), Some("ax\nb"), "blanks at the end");
    assert_eq!(copied("a\t\r\n\tb\r\x1b[P").as_deref(), Some("a\t\n       b"), "its beginning is deleted");
    assert_eq!(copied("a\tb\r\t\tc").as_deref(), Some("a\tb       c"), "it changes no letters");
    assert_eq!(copied("\x1b[1;4Hx\r\ty").as_deref(), Some("\tx    y"), "it goes over a letter");
    assert_eq!(copied("\x1b[8msecret\x1b[0m!").as_deref(), Some("      !"), "as it can be seen");
}
