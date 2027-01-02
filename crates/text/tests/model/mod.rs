//! A second, much simpler editor to compare [`Buffer`] with. It keeps the text in a plain `String`, and copies all of it for undo.
//!
//! [`run`] turns bytes into an editing session, does it with both, and compares them after every action.
//! The property tests and the fuzz target `edits` both use it, so a crash found by the fuzzer can be replayed as a test.

use std::ops::Range;
use text::{
    Buffer, Change, CommentSigns, Companion, Edit, EditError, Group, LineBreak, Motion, Point, Selection, Typed,
};
use unicode_segmentation::UnicodeSegmentation;

/// Text that has caused trouble in editors: every line ending, characters made of several bytes, units or `char`s, and signs of comments.
const PIECES: &[&str] = &[
    "a",
    "word ",
    "x_1",
    "\n",
    "\r",
    "\r\n",
    "é",
    "e\u{301}",
    "😀",
    "👨‍👩‍👧",
    "🇩🇪",
    "\t",
    "\u{feff}",
    "+= ",
    "中文",
    "\u{200d}",
    ")",
    "/",
    "*",
    "/* ",
    " */",
    "// ",
    "  ",
];

type Command = fn(&mut Buffer) -> Result<Change, EditError>;

/// The commands on lines, and the keys that change more than their own place. The model does not know what each should do, only that
/// it is one step and does what it says.
const COMMANDS: &[Command] = &[
    Buffer::delete_lines,
    Buffer::duplicate,
    |buffer| buffer.start_line_below("  ", line_break),
    |buffer| buffer.insert_line_break("\t", line_break, Group::New),
    |buffer| type_sign(buffer, '(', &[(Companion::Closing(")"), None)], Group::New),
    |buffer| {
        let each = [(Companion::Itself, Some(0)), (Companion::Nothing, None), (Companion::Itself, None)];
        type_sign(buffer, ')', &each, Group::New)
    },
    |buffer| {
        let closing_behind = |buffer: &Buffer, caret| usize::from(buffer.characters_after(caret).next() == Some(')'));
        Ok(buffer.backspace("  ", closing_behind, Group::New))
    },
    |buffer| buffer.move_lines(true),
    |buffer| buffer.move_lines(false),
    |buffer| buffer.indent_lines("\t"),
    |buffer| buffer.unindent_lines("  "),
    |buffer| buffer.toggle_comments(CommentSigns { start: "//", end: "", code: &["///"] }),
    |buffer| buffer.toggle_comments(CommentSigns { start: "/*", end: "*/", code: &[] }),
];

/// Goes through all kinds of line breaks, because the model knows no language.
fn line_break(_: &Buffer, place: Range<usize>) -> LineBreak {
    [LineBreak::Level, LineBreak::Deeper, LineBreak::Between][place.start % 3]
}

/// Types a sign that does these things at the selections in turn: what comes with it, and the line whose indentation it gets.
fn type_sign(
    buffer: &mut Buffer,
    sign: char,
    all: &[(Companion, Option<usize>)],
    group: Group,
) -> Result<Change, EditError> {
    let typed = all.iter().map(|(companion, line)| Typed { companion: *companion, indentation_of: *line });
    let typed: Vec<_> = typed.cycle().take(buffer.selections().len()).collect();
    buffer.type_sign(sign, &typed, group)
}

/// The bytes that decide what happens. When they run out, the rest are zeros.
struct Choices<'a>(&'a [u8]);

impl Choices<'_> {
    fn byte(&mut self) -> usize {
        let Some((first, rest)) = self.0.split_first() else { return 0 };
        self.0 = rest;
        usize::from(*first)
    }

    fn text(&mut self, most_pieces: usize) -> String {
        let count = self.byte() % (most_pieces + 1);
        (0..count).map(|_| PIECES[self.byte() % PIECES.len()]).collect()
    }

    /// Chooses an offset, nearly always a valid one.
    fn offset(&mut self, text: &str) -> usize {
        let anywhere = (self.byte() * 256 + self.byte()) % (text.len() + 2);
        if self.byte() == 255 { anywhere } else { text.floor_char_boundary(anywhere) }
    }

    fn group(&mut self) -> Group {
        if self.byte().is_multiple_of(2) { Group::Join } else { Group::New }
    }

    fn motion(&mut self) -> Motion {
        use Motion::*;
        let lines = (self.byte() % 5) as u32;
        let all = [
            Left,
            Right,
            Up,
            Down,
            WordLeft,
            WordRight,
            LineStart,
            LineEnd,
            PageUp(lines),
            PageDown(lines),
            Start,
            End,
        ];
        all[self.byte() % all.len()]
    }
}

/// Splits text into lines the way language servers do: at LF, CR LF and CR.
fn lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = text;
    while let Some(end) = rest.find(['\r', '\n']) {
        lines.push(&rest[..end]);
        rest = &rest[end..];
        rest = rest.strip_prefix("\r\n").unwrap_or_else(|| &rest[1..]);
    }
    lines.push(rest);
    lines
}

fn splits_crlf(text: &str, offset: usize) -> bool {
    text[..offset].ends_with('\r') && text[offset..].starts_with('\n')
}

fn start(selection: &Selection) -> usize {
    selection.anchor.min(selection.head)
}

fn end(selection: &Selection) -> usize {
    selection.anchor.max(selection.head)
}

/// Carries out a change on a plain string, and checks what the change says it removed.
fn carry_out(text: &str, change: &Change) -> String {
    assert_eq!(change.edits.len(), change.removed.len());
    let mut result = String::new();
    let mut done = 0;
    for (edit, removed) in change.edits.iter().zip(&change.removed) {
        assert_eq!(&text[edit.range.clone()], removed);
        result += &text[done..edit.range.start];
        result += &edit.insert;
        done = edit.range.end;
    }
    result + &text[done..]
}

/// The text and the selections at one time.
type Moment = (String, Vec<Selection>);

struct Model {
    text: String,
    /// For each undo step, how things were right before and right after it.
    undo: Vec<[Moment; 2]>,
    redo: Vec<[Moment; 2]>,
    burst_over: bool,
    /// The moves since anything else happened to the selections, and the selections before them.
    moves: Vec<(Motion, bool)>,
    moved_from: Vec<Selection>,
    /// The text at every version so far, and its state.
    versions: Vec<(String, u64)>,
    saved: String,
}

/// Runs the editing session that `bytes` describe. Panics if [`Buffer`] and the model ever disagree.
pub fn run(bytes: &[u8]) {
    let mut choices = Choices(bytes);
    // The rope keeps text in pieces of about a thousand bytes, so make some texts long enough to need several.
    let original = choices.text(40).repeat(if choices.byte() % 8 == 7 { 12 } else { 1 });
    let mut buffer = Buffer::new(&original).unwrap();
    let mut model = Model {
        text: original.clone(),
        undo: Vec::new(),
        redo: Vec::new(),
        burst_over: false,
        moves: Vec::new(),
        moved_from: Vec::new(),
        versions: vec![(original.clone(), 0)],
        saved: original.clone(),
    };
    while !choices.0.is_empty() {
        act(&mut choices, &mut buffer, &mut model);
        compare(&buffer, &model);
    }
    compare_positions(&buffer, &model.text);

    while buffer.undo().is_some() {}
    assert_eq!(buffer.text(), original, "undoing everything");
    let end = model.redo.first().map_or(model.text, |[_, (text, _)]| text.clone());
    while buffer.redo().is_some() {}
    assert_eq!(buffer.text(), end, "redoing everything");
}

/// Compares [`Buffer::select_and_edit`] with the two steps that it stands for.
fn select_and_edit(
    choices: &mut Choices,
    buffer: &mut Buffer,
    model: &mut Model,
    before: Vec<Selection>,
    edits: Vec<Edit>,
) {
    let selections: Vec<_> = (0..choices.byte() % 4)
        .map(|_| Selection { anchor: choices.offset(&model.text), head: choices.offset(&model.text) })
        .collect();
    let mut other = Buffer::new(&model.text).unwrap();
    other.set_selections(before.clone()).unwrap();
    let in_two_steps = other
        .set_selections(selections.clone())
        .and_then(|()| other.edit(edits.clone(), Group::New).map(|change| change.edits));
    match buffer.select_and_edit(selections, edits) {
        Ok(change) => {
            assert_eq!(Ok(&change.edits), in_two_steps.as_ref());
            assert_eq!(buffer.selections(), other.selections());
            model.record(buffer, &change, before, false);
            // As in the window, typing does not join this step.
            buffer.set_selections(buffer.selections().to_vec()).unwrap();
            model.burst_over = true;
            model.moves.clear();
        }
        Err(_) => assert!(in_two_steps.is_err()),
    }
}

fn act(choices: &mut Choices, buffer: &mut Buffer, model: &mut Model) {
    let before = buffer.selections().to_vec();
    if model.moves.is_empty() {
        model.moved_from = before.clone();
    }
    match choices.byte() % 20 {
        0..4 => {
            let insert = choices.text(3);
            let group = choices.group();
            let change = buffer.insert(&insert, group).unwrap();
            let first_line = lines(&model.text)[0].len();
            let ending = ["\r\n", "\r", "\n"].into_iter().find(|ending| model.text[first_line..].starts_with(ending));
            let insert = lines(&insert).join(ending.unwrap_or("\n"));
            let ranges = before.iter().map(|selection| start(selection)..end(selection)).collect();
            model.type_over(ranges, &insert, buffer, &change, before, group);
            model.expect_carets(buffer, &change);
        }
        4..7 => {
            let (motion, group) = (choices.motion(), choices.group());
            // A caret deletes exactly what Shift and the same motion would select.
            let (carets, mut doomed): (Vec<_>, Vec<_>) = before.iter().partition(|caret| caret.anchor == caret.head);
            if !doomed.is_empty() && !model.moves.is_empty() {
                // `selecting` cannot remember the columns of only some selections, so make the buffer forget them too.
                buffer.set_selections(before.clone()).unwrap();
                model.moves.clear();
            }
            let mut selecting = model.repeat_moves();
            if !carets.is_empty() {
                if !doomed.is_empty() {
                    selecting.set_selections(carets).unwrap();
                }
                selecting.move_selections(motion, true);
                doomed.extend(selecting.selections());
            }
            selecting.set_selections(doomed).unwrap();
            let ranges = selecting.selections().iter().map(|selection| start(selection)..end(selection)).collect();
            let change = buffer.delete(motion, group);
            if change.edits.is_empty() && !model.moves.is_empty() {
                // Nothing was deleted, so the columns are still remembered. Forget them, or many of these would be slow.
                buffer.set_selections(before.clone()).unwrap();
                model.moves.clear();
            }
            model.type_over(ranges, "", buffer, &change, before, group);
            model.expect_carets(buffer, &change);
        }
        7..10 => {
            let count = choices.byte() % 5;
            let edits: Vec<Edit> = (0..count)
                .map(|_| {
                    let (one, other) = (choices.offset(&model.text), choices.offset(&model.text));
                    let ordered = one.min(other)..one.max(other);
                    let range = if choices.byte() == 255 { one..other } else { ordered };
                    Edit { range, insert: choices.text(2) }
                })
                .collect();
            let group = choices.group();
            let mut sorted = edits.clone();
            sorted.sort_by_key(|edit| (edit.range.start, edit.range.end));
            let valid = edits.iter().all(|edit| model.text.get(edit.range.clone()).is_some())
                && sorted.is_sorted_by(|one, next| one.range.end <= next.range.start);
            let way = choices.byte() % 3;
            let puts_carets = way == 0;
            if way == 2 {
                return select_and_edit(choices, buffer, model, before, edits);
            }
            let result = if puts_carets { buffer.replace(edits, group) } else { buffer.edit(edits, group) };
            match result {
                Ok(change) => {
                    assert!(valid, "accepted bad edits: {sorted:?}");
                    sorted.retain(|edit| !edit.range.is_empty() || !edit.insert.is_empty());
                    assert_eq!(change.edits, sorted);
                    model.record(buffer, &change, before, group == Group::Join);
                    if puts_carets && !change.edits.is_empty() {
                        model.expect_carets(buffer, &change);
                    }
                }
                Err(error) => assert!(!valid, "{error:?} for {sorted:?}"),
            }
        }
        10 => {
            let change = buffer.undo();
            assert_eq!(change.is_some(), !model.undo.is_empty());
            if let (Some(change), Some(step)) = (change, model.undo.pop()) {
                model.return_to(buffer, &change, &step[0]);
                model.redo.push(step);
            }
        }
        11 => {
            let change = buffer.redo();
            assert_eq!(change.is_some(), !model.redo.is_empty());
            if let (Some(change), Some(step)) = (change, model.redo.pop()) {
                model.return_to(buffer, &change, &step[1]);
                model.undo.push(step);
            }
        }
        12..14 => {
            let count = 1 + choices.byte() % 5;
            let wanted: Vec<Selection> = (0..count)
                .map(|_| Selection { anchor: choices.offset(&model.text), head: choices.offset(&model.text) })
                .collect();
            let valid = wanted.iter().all(|selection| model.text.get(start(selection)..end(selection)).is_some());
            assert_eq!(buffer.set_selections(wanted.clone()).is_ok(), valid);
            if valid {
                model.burst_over = true;
                model.moves.clear();
                for offset in 0..=model.text.len() {
                    let covered = |list: &[Selection]| list.iter().any(|one| (start(one)..=end(one)).contains(&offset));
                    // Next to CR LF, a selection may have grown or shrunk by one byte so that it does not split it.
                    let near_crlf = offset > 0 && model.text.as_bytes()[offset - 1..].starts_with(b"\r\n")
                        || model.text.as_bytes()[offset..].starts_with(b"\r\n");
                    assert!(near_crlf || covered(buffer.selections()) == covered(&wanted), "{offset} in {wanted:?}");
                }
            }
        }
        14 => {
            let (motion, extend) = (choices.motion(), choices.byte().is_multiple_of(2));
            buffer.move_selections(motion, extend);
            model.burst_over = true;
            model.moves.push((motion, extend));
            model.expect_motion(buffer, &before, motion, extend);
        }
        15 => {
            let change = buffer.cancel();
            assert_eq!(change.is_some(), !model.undo.is_empty());
            if let (Some(change), Some([moment, _])) = (change, model.undo.pop()) {
                model.return_to(buffer, &change, &moment);
                model.redo.clear();
            }
        }
        16..18 => {
            let command = choices.byte() % COMMANDS.len();
            // Some of them can double the text. After too many of those, it only gets shorter.
            let command = if model.text.len() < 10_000 { command } else { 0 };
            let change = COMMANDS[command](buffer).unwrap();
            model.record(buffer, &change, before, false);
            // As in the window, typing does not join the step of a command.
            buffer.set_selections(buffer.selections().to_vec()).unwrap();
            model.burst_over = true;
            model.moves.clear();
        }
        18 => {
            let group = choices.group();
            let change = type_sign(buffer, ')', &[(Companion::Itself, None)], group).unwrap();
            let joins = group == Group::Join && !model.burst_over;
            model.record(buffer, &change, before, joins);
            if change.edits.is_empty() {
                // Stepping over signs belongs to the step before, or to the one that is due and begins with the next edit.
                model.burst_over = !joins;
                model.moves.clear();
                if let Some([_, after]) = model.undo.last_mut().filter(|_| joins) {
                    after.1 = buffer.selections().to_vec();
                }
            }
        }
        _ => {
            // Usually the current version; sometimes an older one, as when the user types while a save is running.
            let version = model.versions.len() - 1 - (choices.byte() % 4).min(model.versions.len() - 1);
            let (text, state) = model.versions[version].clone();
            buffer.mark_saved(state);
            model.saved = text;
            model.burst_over = true;
            assert!(!buffer.is_dirty() || version + 1 < model.versions.len());
        }
    }
}

impl Model {
    /// Expects `change` to replace each of `ranges` with `insert`.
    fn type_over(
        &mut self,
        ranges: Vec<std::ops::Range<usize>>,
        insert: &str,
        buffer: &Buffer,
        change: &Change,
        before: Vec<Selection>,
        group: Group,
    ) {
        let mut expected = self.text.clone();
        for range in ranges.into_iter().rev() {
            expected.replace_range(range, insert);
        }
        assert_eq!(carry_out(&self.text, change), expected);
        self.record(buffer, change, before, group == Group::Join && !self.burst_over);
    }

    /// Makes a new document that knows only the current text and the latest moves.
    fn repeat_moves(&self) -> Buffer {
        let mut buffer = Buffer::new(&self.text).unwrap();
        buffer.set_selections(self.moved_from.clone()).unwrap();
        for (motion, extend) in &self.moves {
            buffer.move_selections(*motion, *extend);
        }
        buffer
    }

    /// Follows a change that starts or joins an undo step.
    fn record(&mut self, buffer: &Buffer, change: &Change, selections: Vec<Selection>, joins: bool) {
        let version = self.versions.len() as u64;
        if change.edits.is_empty() {
            assert_eq!((change.before, change.after), (version - 1, version - 1));
            return;
        }
        let mut before = (self.text.clone(), selections);
        self.follow(buffer, change);
        if joins && let Some(last) = self.undo.pop() {
            [before, _] = last;
        }
        self.undo.push([before, (self.text.clone(), buffer.selections().to_vec())]);
        self.redo.clear();
        self.burst_over = false;
    }

    /// Follows an undo or redo, which should lead to `moment`.
    fn return_to(&mut self, buffer: &Buffer, change: &Change, moment: &Moment) {
        self.follow(buffer, change);
        assert_eq!((&self.text, buffer.selections()), (&moment.0, moment.1.as_slice()));
        self.burst_over = true;
    }

    fn follow(&mut self, buffer: &Buffer, change: &Change) {
        let version = self.versions.len() as u64;
        assert_eq!((change.before, change.after), (version - 1, version));
        self.text = carry_out(&self.text, change);
        self.versions.push((self.text.clone(), buffer.state()));
        self.moves.clear();
    }

    /// After typing, there is a caret behind each edit and nothing is selected. An insertion takes along a caret at its place.
    fn expect_carets(&self, buffer: &Buffer, change: &Change) {
        assert!(buffer.selections().iter().all(|caret| caret.anchor == caret.head));
        let (mut added, mut removed) = (0, 0);
        for (index, edit) in change.edits.iter().enumerate() {
            added += edit.insert.len();
            removed += edit.range.len();
            if change.edits.get(index + 1).is_some_and(|next| next.range.end == edit.range.end) {
                continue;
            }
            let mut caret = edit.range.start + added + edit.range.len() - removed;
            if splits_crlf(&self.text, caret) {
                caret -= 1;
            }
            assert!(buffer.selections().iter().any(|one| one.head == caret), "no caret at {caret}");
        }
    }

    fn expect_motion(&self, buffer: &Buffer, before: &[Selection], motion: Motion, extend: bool) {
        let mut stops: Vec<usize> = self.text.grapheme_indices(true).map(|(offset, _)| offset).collect();
        stops.push(self.text.len());
        let is_collapse = |one: &Selection| !extend && one.anchor != one.head;
        for old in before.iter().filter(|one| !is_collapse(one)) {
            let expected = match motion {
                Motion::Left => stops.iter().rfind(|stop| **stop < old.head).copied().unwrap_or(0),
                Motion::Right => stops.iter().find(|stop| **stop > old.head).copied().unwrap_or(self.text.len()),
                Motion::LineStart => {
                    let line = self.text[..old.head].rfind(['\r', '\n']).map_or(0, |end| end + 1);
                    let words = self.text[line..].trim_start_matches([' ', '\t']);
                    let blanks_end = self.text.len() - words.len();
                    let first = *stops.iter().rfind(|stop| **stop <= blanks_end).unwrap();
                    let has_words = !words.is_empty() && !words.starts_with(['\r', '\n']);
                    if old.head > first || old.head == line && has_words { first } else { line }
                }
                _ => continue,
            };
            assert!(buffer.selections().iter().any(|new| (start(new)..=end(new)).contains(&expected)));
        }
        if !before.iter().any(is_collapse) {
            // When growing selections meet, the caret can end up at the anchor of one of them, and an anchor can be anywhere.
            let was_anchor = |head| extend && before.iter().any(|old| old.anchor == head);
            for Selection { head, .. } in buffer.selections() {
                assert!(stops.contains(head) || was_anchor(*head), "{motion:?} stopped inside a visible character");
            }
        }
        assert!(extend || buffer.selections().iter().all(|one| one.anchor == one.head));
    }
}

fn compare(buffer: &Buffer, model: &Model) {
    let text = &model.text;
    assert_eq!(&buffer.text(), text);
    assert_eq!(buffer.len(), text.len());
    assert_eq!(buffer.version() as usize, model.versions.len() - 1);
    let expected = lines(text);
    assert_eq!(buffer.line_count(), expected.len());
    for (index, line) in expected.iter().enumerate() {
        assert_eq!(buffer.line(index).as_deref(), Some(*line));
        assert_eq!(buffer.line_start(index), buffer.offset(Point { line: index as u32, utf16: 0 }));
    }
    assert_eq!(buffer.line_start(expected.len()), None);

    let selections = buffer.selections();
    assert!(!selections.is_empty());
    assert!(selections.is_sorted_by(|one, next| end(one) < start(next)), "{selections:?} touch");
    for offset in selections.iter().flat_map(|one| [one.anchor, one.head]) {
        assert!(text.is_char_boundary(offset) && !splits_crlf(text, offset), "bad place {offset}");
    }

    // Saying "saved" about other text would lose work, so this must never happen.
    assert!(buffer.is_dirty() || model.saved == *text);
}

/// Compares every way to name a place with counting from the start of the text, at every offset and one past the end.
fn compare_positions(buffer: &Buffer, text: &str) {
    let (mut units, mut line, mut line_start) = (0, 0, 0);
    for offset in 0..=text.len() {
        if !text.is_char_boundary(offset) {
            assert_eq!((buffer.point(offset), buffer.offset_to_utf16(offset)), (None, None));
            continue;
        }
        assert_eq!(buffer.offset_to_utf16(offset), Some(units));
        assert_eq!(buffer.utf16_to_offset(units), Some(offset));
        let point = Point { line, utf16: units as u32 - line_start };
        assert_eq!(buffer.point(offset), Some(point));
        // Language servers cannot name the place between CR and LF. They mean the end of the line.
        let named = if splits_crlf(text, offset) { offset - 1 } else { offset };
        assert_eq!(buffer.offset(point), Some(named));

        let Some(character) = text[offset..].chars().next() else { continue };
        units += character.len_utf16();
        if character == '\n' || character == '\r' && !text[offset..].starts_with("\r\n") {
            line += 1;
            line_start = units as u32;
        }
    }
    let past = text.len() + 1;
    assert_eq!(
        (buffer.point(past), buffer.offset_to_utf16(past), buffer.utf16_to_offset(units + 1)),
        (None, None, None)
    );
}
