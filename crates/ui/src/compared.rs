//! The lines of a view of differences: what is old and new, which words of a line differ, and the colours of the code.
//!
//! All of it is worked out once, on another thread, because reading a large file for its colours takes longer than a frame.

use crate::completion::is_in_name;
use crate::document::difference;
use crate::editor::clip;
use crate::highlight::{Highlighter, Language, Syntax};
use protocol::{Hunk, LineKind, MOST_SHOWN_LINES};
use std::ops::Range;
use text::{Buffer, Edit};

/// More code than this gets no colours, because the user would have to wait for them.
const MOST_COLOURED: usize = 1 << 20;

/// Of a longer line, only so many characters are shown.
const DRAWN_CHARACTERS: usize = 10_000;

/// Shown after such a line.
const CUT_OFF: &str = " … this line is too long to show in full";

/// One line of the view.
pub(crate) struct Row {
    pub kind: RowKind,
    /// The change that it belongs to, by its position.
    pub hunk: usize,
    /// Its number in the old and in the new version, from zero. If one of them does not have it, that is the number of the next line.
    pub old: u32,
    pub new: u32,
    pub text: String,
    /// The line as it is in its file, if `text` shows something else or not all of it.
    pub whole: Option<String>,
    /// What each byte of the text is.
    pub code: Vec<Syntax>,
    /// The part of the text that its counterpart does not have. It is empty if there is nothing to compare it with.
    pub words: Range<usize>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum RowKind {
    /// The line above a change. Its numbers are those of the first line that really changed.
    Title,
    Line(LineKind),
    /// Says that the line above is the last one and does not end like the others.
    NoNewline,
}

impl Row {
    /// What a copy of a part of the shown text holds: that part of the line in its file, and the line ending if it is wanted too.
    pub fn copied(&self, shown: Range<usize>, with_ending: bool) -> String {
        let whole = self.whole.as_deref().unwrap_or(&self.text);
        // A CR in the middle is shown as a space. What is shown behind the part that both have stands for the rest of the line.
        let is_same = |(shown, real): &(u8, u8)| shown == real || (*shown, *real) == (b' ', b'\r');
        // A long line is cut at a fixed place, even if it goes on like the note that is shown behind it.
        let cut = whole.char_indices().nth(DRAWN_CHARACTERS).map_or(whole.len(), |(drawn, _)| drawn);
        let same = self.text.bytes().zip(whole.bytes()).take(cut).take_while(is_same).count();
        let place = |shown: usize| if shown > same { whole.len() } else { shown };
        let end = if with_ending { whole.len() } else { place(shown.end) };
        // Whatever the part is, this must not fail. A part of other text has no meaning, so nothing stands for it.
        whole.get(place(shown.start)..end).unwrap_or_default().to_owned() + if with_ending { "\n" } else { "" }
    }
}

/// Says why there are no rows, although there are hunks.
pub(crate) fn too_much() -> String {
    format!("This is more than {MOST_SHOWN_LINES} lines, too much to show. The buttons above still work.")
}

/// Makes the rows for all hunks, or none if they have more than [`MOST_SHOWN_LINES`] lines. If `file` is the whole new version, the
/// colours are those of the editor. Otherwise they are only as good as can be told from the hunks.
pub(crate) fn rows(hunks: &[Hunk], path: &str, file: Option<&str>) -> Vec<Row> {
    let mut rows = Vec::new();
    if hunks.iter().map(|hunk| hunk.lines.len()).sum::<usize>() > MOST_SHOWN_LINES {
        return rows;
    }
    for (index, hunk) in hunks.iter().enumerate() {
        let title = rows.len();
        let (mut old, mut new) = (hunk.old_start, hunk.new_start);
        let row = |kind, old, new, text: &str| {
            let code = vec![Syntax::Plain; text.len()];
            Row { kind, hunk: index, old, new, text: text.into(), whole: None, code, words: 0..0 }
        };
        rows.push(row(RowKind::Title, old, new, ""));
        for line in &hunk.lines {
            rows.push(row(RowKind::Line(line.kind), old, new, &line.text));
            old += u32::from(line.kind != LineKind::Added);
            new += u32::from(line.kind != LineKind::Removed);
            if !line.ends {
                rows.push(row(RowKind::NoNewline, old, new, "The file ends here, without a line ending"));
            }
        }
        if let Some((old, new)) = rows[title..].iter().find(|row| is_change(row)).map(|row| (row.old, row.new)) {
            (rows[title].old, rows[title].new) = (old, new);
        }
    }
    let size: usize = rows.iter().map(|row| row.text.len()).sum();
    if let Some(language) = Language::of(path)
        && size + file.map_or(0, str::len) <= MOST_COLOURED
        && (file.is_none() || colour(&mut rows, language, file).is_none())
    {
        for hunk in rows.chunk_by_mut(|one, other| one.hunk == other.hunk) {
            colour(hunk, language, None);
        }
    }
    rows.chunk_by_mut(|one, other| is_change(one) && is_change(other)).for_each(compare);
    rows.iter_mut().for_each(cut);
    rows
}

fn is_change(row: &Row) -> bool {
    matches!(row.kind, RowKind::NoNewline | RowKind::Line(LineKind::Added | LineKind::Removed))
}

/// Colours some rows. For that, both versions are put together, from the rows and from what is between them in the file. Returns `None`
/// if the rows do not belong to the file, as when it has changed since.
fn colour(rows: &mut [Row], language: Language, file: Option<&str>) -> Option<()> {
    let (mut old, mut new) = (String::new(), String::new());
    let mut unread = file.unwrap_or_default().split_inclusive('\n');
    let mut next = 0;
    let mut places = Vec::new();
    for row in rows.iter() {
        let RowKind::Line(kind) = row.kind else { continue };
        if file.is_some() {
            for between in unread.by_ref().take(row.new.saturating_sub(next) as usize) {
                old += between;
                new += between;
            }
            next = next.max(row.new);
            if kind != LineKind::Removed {
                let line = unread.next()?;
                if line.strip_suffix('\n').unwrap_or(line) != row.text {
                    return None;
                }
                next += 1;
            }
        }
        let is_old = kind == LineKind::Removed;
        let version = if is_old { &mut old } else { &mut new };
        places.push((is_old, version.len()..version.len() + row.text.len()));
        *version += &row.text;
        version.push('\n');
        if kind == LineKind::Context {
            old += &row.text;
            old.push('\n');
        }
    }
    for line in unread {
        old += line;
        new += line;
    }
    let read = |text: String| {
        let mut highlighter = Highlighter::new(language);
        highlighter.tree = language.parse(|offset| text.as_bytes().get(offset..).unwrap_or_default(), None);
        Some((highlighter, Buffer::new(&text).ok()?))
    };
    let (old, new) = (read(old)?, read(new)?);
    let lines = rows.iter_mut().filter(|row| matches!(row.kind, RowKind::Line(_)));
    for (row, (is_old, place)) in lines.zip(places) {
        // Only the lines that are shown. All of a file can take a second, in Markdown.
        let (highlighter, buffer) = if is_old { &old } else { &new };
        row.code = highlighter.syntax(buffer, place);
    }
    Some(())
}

/// The old and the new lines of a change, by their place in it.
fn sides(change: &[Row]) -> [Vec<usize>; 2] {
    [LineKind::Removed, LineKind::Added].map(|kind| {
        let is_it = |(index, row): (usize, &Row)| (row.kind == RowKind::Line(kind)).then_some(index);
        change.iter().enumerate().filter_map(is_it).collect()
    })
}

/// The rows of the changed lines that go together with the marked ones, and these themselves, from top to bottom.
///
/// If as many lines are new as are gone, a line goes with its counterpart, which `compare` has shown to the user. Otherwise nobody knows
/// which line took which place, so only what is marked goes. But whoever marks all new lines does not want to keep the old ones
/// beside them.
pub(crate) fn go_together(rows: &[Row], is_marked: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut start = 0;
    let mut together = Vec::new();
    for change in rows.chunk_by(|one, other| one.hunk == other.hunk) {
        let sides = sides(change);
        let [removed, added] = &sides;
        let is_marked = |line: &usize| is_marked(start + line);
        let is_pair = removed.len() == added.len();
        let is_all = !added.is_empty() && added.iter().all(is_marked);
        for (lines, others) in [(removed, added), (added, removed)] {
            let goes =
                |(place, line): &(usize, &usize)| is_all || is_marked(line) || is_pair && is_marked(&others[*place]);
            together.extend(lines.iter().enumerate().filter(goes).map(|(_, line)| start + line));
        }
        start += change.len();
    }
    together.sort_unstable(); // A very large change from the backend can have several edits in one hunk.
    together
}

/// Finds which words of some lines differ. If as many lines are new as are gone, each is compared with the one that took its place.
fn compare(change: &mut [Row]) {
    let [removed, added] = sides(change);
    if removed.len() != added.len() {
        return;
    }
    for pair in removed.into_iter().zip(added) {
        let [old, new] = [pair.0, pair.1].map(|index| change[index].text.clone());
        let [old_line, new_line] = [&old, &new].map(|text| text.strip_suffix('\r').unwrap_or(text));
        // Only the line ending differs. That would not be seen.
        if old_line == new_line && old != new {
            let row = &mut change[if old.ends_with('\r') { pair.0 } else { pair.1 }];
            row.whole = Some(row.text.clone());
            row.text.truncate(old_line.len());
            row.text += "␍";
            row.words = old_line.len()..row.text.len();
            continue;
        }
        let Edit { range, .. } = difference(old_line, new_line);
        let start = old_line[..range.start].trim_end_matches(is_in_name).len();
        let kept = old_line[range.end..].trim_start_matches(is_in_name).len();
        // If nothing is the same, the lines have nothing to do with each other.
        if !old_line[..start].trim().is_empty() || !old_line[old_line.len() - kept..].trim().is_empty() {
            change[pair.0].words = start..old_line.len() - kept;
            change[pair.1].words = start..new_line.len() - kept;
        }
    }
}

/// Takes off what cannot be shown: a line ending of Windows, and what is behind the first thousands of characters. The row keeps the
/// whole line then, for a copy.
fn cut(row: &mut Row) {
    let whole = std::mem::take(&mut row.text);
    row.text = whole.strip_suffix('\r').unwrap_or(&whole).replace('\r', " "); // For Git, one in the middle ends no line.
    if let Some((drawn, _)) = row.text.char_indices().nth(DRAWN_CHARACTERS) {
        row.text.truncate(drawn);
        row.words = clip(&row.words, 0..drawn);
        row.text += CUT_OFF;
    }
    if row.text != whole {
        row.whole.get_or_insert(whole);
    }
    row.code.truncate(row.text.len());
    row.code.resize(row.text.len(), Syntax::Plain);
}
