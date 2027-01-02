//! An open document: its text, its selections, and its undo history.
//!
//! The interface keeps one [`Buffer`] per open document and changes the text only through it. Every change is returned as
//! a [`Change`], which the interface writes to its recovery journal and passes on to syntax highlighting.
//!
//! The text is kept in a rope, a tree of small pieces, so an edit in a large document does not move the rest of it.

use crate::history::{Step, apply, invert, join};
use crate::motion::{column, destination, destination_in_rows, line_end, outside_crlf};
use crate::selection::{follow, normalize};
use crate::{Change, Edit, EditError, Group, MAX_BYTES, Motion, Point, Selection};
use ropey::Rope;
use std::{collections::BTreeMap, ops::Range};

/// An open document. It always has at least one selection, and it is never larger than [`MAX_BYTES`].
pub struct Buffer {
    pub(crate) text: Rope,
    version: u64,
    /// Sorted, never touching each other, and never between CR and LF.
    selections: Vec<Selection>,
    /// The column each caret aims for while it moves up and down, by the caret's offset. Anything else empties it.
    columns: BTreeMap<usize, usize>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The [`Buffer::state`] of the text before all of these steps.
    oldest: u64,
    /// Makes the next `insert` or `delete` start a new undo step, even if it asks to join.
    burst_over: bool,
    /// The text on disk, named as in [`Buffer::state`].
    saved: u64,
}

/// Reading the text.
impl Buffer {
    /// Opens a document with this text and a caret at its start. The only possible error is [`EditError::TooLarge`].
    pub fn new(text: &str) -> Result<Self, EditError> {
        check_size(text.len())?;
        Ok(Self {
            text: Rope::from_str(text),
            version: 0,
            selections: vec![Selection { anchor: 0, head: 0 }],
            columns: BTreeMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            oldest: 0,
            burst_over: false,
            saved: 0,
        })
    }

    /// A number that rises with every edit, undo and redo.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The size of the text in bytes.
    #[expect(clippy::len_without_is_empty, reason = "nothing needs to know whether a document is empty")]
    pub fn len(&self) -> usize {
        self.text.len_bytes()
    }

    /// The number of lines. An empty document has one, and a final line ending is followed by one more, empty line.
    ///
    /// Lines end with LF, CR LF or CR, exactly as language servers count them.
    pub fn line_count(&self) -> usize {
        self.text.len_lines()
    }

    /// One line without its ending, or `None` past the last line.
    pub fn line(&self, index: usize) -> Option<String> {
        if index >= self.line_count() {
            return None;
        }
        self.slice(self.text.line_to_byte(index)..line_end(&self.text, index))
    }

    /// Where a line starts, or `None` past the last line. Of thousands of lines, [`Buffer::offset`] would take longer than a key may.
    pub fn line_start(&self, index: usize) -> Option<usize> {
        (index < self.line_count()).then(|| self.text.line_to_byte(index))
    }

    /// The whole text.
    pub fn text(&self) -> String {
        self.text.to_string()
    }

    /// Copies the whole text when the returned function is called, on whichever thread that is. Nothing is copied before.
    pub fn text_later(&self) -> impl FnOnce() -> String + Send + use<> {
        let text = self.text.clone(); // Cheap: the two share their pieces.
        move || text.to_string()
    }

    /// Part of the text, or `None` if the range is not inside the text or cuts a character in half.
    pub fn slice(&self, range: Range<usize>) -> Option<String> {
        self.text.get_byte_slice(range).map(String::from)
    }

    /// Like [`Self::slice`], but check the character count before copying a possibly very long name.
    pub fn short_slice(&self, range: Range<usize>, limit: usize) -> Option<String> {
        self.text.get_byte_slice(range).filter(|part| part.len_chars() <= limit).map(String::from)
    }

    /// The text from an offset on, up to where the next piece of it begins. It is only empty at the end. The offset may be inside a
    /// character.
    ///
    /// So a large text can be read from anywhere without copying it.
    pub fn piece_at(&self, offset: usize) -> &[u8] {
        let offset = offset.min(self.len());
        let (piece, start, ..) = self.text.chunk_at_byte(offset);
        &piece.as_bytes()[offset - start..]
    }

    /// Turns an offset into a line and column, or `None` if it is past the end or inside a character.
    pub fn point(&self, offset: usize) -> Option<Point> {
        let units = self.offset_to_utf16(offset)?;
        let line = self.text.byte_to_line(offset);
        let line_start = self.text.char_to_utf16_cu(self.text.line_to_char(line));
        Some(Point { line: line as u32, utf16: (units - line_start) as u32 })
    }

    /// Turns a line and column into an offset. A column past the end of the line means the end of the line.
    ///
    /// Returns `None` if there is no such line, or if the column is inside a character that takes two units.
    pub fn offset(&self, point: Point) -> Option<usize> {
        let line = point.line as usize;
        if line >= self.line_count() {
            return None;
        }
        let end = line_end(&self.text, line);
        let line_start = self.text.char_to_utf16_cu(self.text.line_to_char(line));
        let units = line_start + point.utf16 as usize;
        if units >= self.offset_to_utf16(end)? { Some(end) } else { self.utf16_to_offset(units) }
    }

    /// Turns an offset into a count of UTF-16 units from the start of the document, which is how input methods count.
    pub fn offset_to_utf16(&self, offset: usize) -> Option<usize> {
        let index = self.text.try_byte_to_char(offset).ok()?;
        (self.text.char_to_byte(index) == offset).then(|| self.text.char_to_utf16_cu(index))
    }

    /// The reverse of [`Buffer::offset_to_utf16`]. Returns `None` past the end or inside a character.
    pub fn utf16_to_offset(&self, utf16: usize) -> Option<usize> {
        let index = self.text.try_utf16_cu_to_char(utf16).ok()?;
        (self.text.char_to_utf16_cu(index) == utf16).then(|| self.text.char_to_byte(index))
    }
}

/// Selecting and moving.
impl Buffer {
    /// The selections, sorted and never touching each other. There is always at least one.
    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    /// Replaces the selections, for example after a mouse click. An empty list changes nothing.
    ///
    /// Selections that overlap or touch become one. An end between CR and LF moves to before the CR.
    pub fn set_selections(&mut self, selections: Vec<Selection>) -> Result<(), EditError> {
        for selection in &selections {
            self.check_offset(selection.anchor)?;
            self.check_offset(selection.head)?;
        }
        if !selections.is_empty() {
            self.place_selections(selections);
        }
        Ok(())
    }

    /// Moves every caret. With `extend`, as when Shift is held, each anchor stays and the selection grows or shrinks.
    ///
    /// Without `extend`, a selection collapses: `Left` and `Right` stop at its edge, and vertical motions start from its edge.
    ///
    /// Carets that move up and down several times remember the column they started from, so they return to it after a
    /// shorter line. The column counts characters (`char`s), and a tab counts as one. Any other motion or edit forgets it.
    /// Going up from the first line leads to its start, and going down from the last line leads to its end.
    pub fn move_selections(&mut self, motion: Motion, extend: bool) {
        let to = |text: &Self, from, column| destination(&text.text, from, motion, column);
        self.move_heads(motion, extend, Self::column, to);
    }

    /// The same for a text whose lines are shown in several rows, if they are too long for the window. Up, Down, Page Up and Page Down
    /// go by rows then. The start and the end of a line are first those of the row, and from there those of the whole line.
    ///
    /// `breaks` returns where the rows of a line start, except for the first one. It is asked several times for each caret.
    pub fn move_selections_in_rows<Breaks: AsRef<[usize]>>(
        &mut self,
        motion: Motion,
        extend: bool,
        breaks: impl Fn(&Self, u32) -> Breaks,
    ) {
        // A document has at most 8 Mi lines.
        let column = |text: &Self, from| {
            let line = text.text.byte_to_line(from);
            let rows = breaks(text, line as u32);
            let start = rows.as_ref().iter().rfind(|&&start| start <= from);
            text.text.byte_to_char(from)
                - start.map_or(text.text.line_to_char(line), |&start| text.text.byte_to_char(start))
        };
        let to = |text: &Self, from, column| {
            destination_in_rows(&text.text, from, motion, column, |line| breaks(text, line as u32))
        };
        self.move_heads(motion, extend, column, to);
    }

    fn column(&self, offset: usize) -> usize {
        column(&self.text, offset)
    }

    /// Moves each caret to where `to` leads from a place and the column it aims for.
    fn move_heads(
        &mut self,
        motion: Motion,
        extend: bool,
        column: impl Fn(&Self, usize) -> usize,
        to: impl Fn(&Self, usize, usize) -> usize,
    ) {
        let mut moved = Vec::with_capacity(self.selections.len());
        let mut columns = BTreeMap::new();
        for selection in &self.selections {
            let range = selection.range();
            let collapse = !extend && !range.is_empty();
            let from = match motion {
                Motion::Up | Motion::PageUp(_) if collapse => range.start,
                Motion::Down | Motion::PageDown(_) if collapse => range.end,
                _ => selection.head,
            };
            let column = self.aimed_column(from, &column);
            let head = match motion {
                Motion::Left if collapse => range.start,
                Motion::Right if collapse => range.end,
                _ => to(self, from, column),
            };
            if matches!(motion, Motion::Up | Motion::Down | Motion::PageUp(_) | Motion::PageDown(_)) {
                columns.insert(head, column);
            }
            moved.push(Selection { anchor: if extend { selection.anchor } else { head }, head });
        }
        self.place_selections(moved);
        self.columns = columns;
    }

    /// The column that a caret at `from` aims for when it moves up or down. `column` returns the one that it is in.
    fn aimed_column(&self, from: usize, column: impl Fn(&Self, usize) -> usize) -> usize {
        self.columns.get(&from).copied().unwrap_or_else(|| column(self, from))
    }

    fn place_selections(&mut self, mut selections: Vec<Selection>) {
        for selection in &mut selections {
            selection.anchor = outside_crlf(&self.text, selection.anchor);
            selection.head = outside_crlf(&self.text, selection.head);
        }
        self.selections = normalize(selections);
        self.columns.clear();
        self.burst_over = true;
    }
}

/// Editing.
///
/// Each of these returns the [`Change`] it made. If there was nothing to change, the `Change` has no edits, the version
/// stays the same, and the undo history is not touched.
impl Buffer {
    /// Makes edits at given places, all at once. They may be in any order, and every offset is into the text as it is now.
    ///
    /// Insertions at the same place keep their order. Selections move along with the text around them.
    pub fn edit(&mut self, edits: Vec<Edit>, group: Group) -> Result<Change, EditError> {
        let edits = self.check_edits(edits)?;
        Ok(self.commit(edits, self.selections.clone(), group, false))
    }

    /// Like [`Buffer::edit`], but puts a caret behind each edit, as typing does. Redo brings these carets back.
    /// Insertions at the same place get one caret, behind the last of them.
    pub fn replace(&mut self, edits: Vec<Edit>, group: Group) -> Result<Change, EditError> {
        let edits = self.check_edits(edits)?;
        let carets = carets_behind(&edits);
        Ok(self.commit(edits, carets, group, false))
    }

    /// Like [`Buffer::set_selections`] and then [`Buffer::edit`], as one step: undo brings back the selections from before both.
    pub fn select_and_edit(&mut self, selections: Vec<Selection>, edits: Vec<Edit>) -> Result<Change, EditError> {
        let edits = self.check_edits(edits)?;
        let before = self.selections.clone();
        self.set_selections(selections)?;
        let change = self.commit(edits, self.selections.clone(), Group::New, false);
        if !change.edits.is_empty() {
            self.undo.last_mut().expect("the edit made one").selections_before = before;
        }
        Ok(change)
    }

    /// Like [`Buffer::edit`], but says where the selections are in the new text. Redo brings these back.
    pub(crate) fn edit_and_select(
        &mut self,
        edits: Vec<Edit>,
        selections: Vec<Selection>,
        group: Group,
    ) -> Result<Change, EditError> {
        let change = self.edit(edits, group)?;
        if !change.edits.is_empty() {
            self.place_selections(selections);
            let step = self.undo.last_mut().expect("the edit made one");
            step.selections_after = self.selections.clone();
        }
        Ok(change)
    }

    /// Sorts edits, and refuses them if they cannot all be made.
    pub fn check_edits(&self, mut edits: Vec<Edit>) -> Result<Vec<Edit>, EditError> {
        for Edit { range, .. } in &edits {
            if range.start > range.end {
                return Err(EditError::OutOfBounds);
            }
            self.check_offset(range.start)?;
            self.check_offset(range.end)?;
        }
        edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
        if edits.windows(2).any(|pair| pair[0].range.end > pair[1].range.start) {
            return Err(EditError::Overlap);
        }
        let removed: usize = edits.iter().map(|edit| edit.range.len()).sum();
        let inserted: usize = edits.iter().map(|edit| edit.insert.len()).sum();
        check_size(self.len() - removed + inserted)?;
        Ok(edits)
    }

    /// Replaces every selection with `text`, as typing and pasting do. The only possible error is [`EditError::TooLarge`].
    ///
    /// `text` is fitted to the document, see [`Buffer::with_line_endings`]. So Enter is always `"\n"`.
    pub fn insert(&mut self, text: &str, group: Group) -> Result<Change, EditError> {
        // A paste can be far larger than any document. At least half of a text is left once its line endings are converted, unless
        // most of it are zero characters. Nobody needs such a text.
        check_size(text.len().div_ceil(2))?;
        let text = self.with_line_endings(text);
        let removed: usize = self.selections.iter().map(|selection| selection.range().len()).sum();
        // Checked before `text` is copied for each caret: a large paste at many carets could need more memory than there is.
        check_size(self.len() - removed + text.len() * self.selections.len())?;
        let ranges = self.selections.iter().map(Selection::range);
        let edits = ranges.map(|range| Edit { range, insert: text.clone() }).collect();
        Ok(self.type_over(edits, group))
    }

    /// Returns `text` with the line endings of the document, which are those of its first line. Zero characters are left out: no text
    /// needs them, and a file that has one looks like data and would not be opened again.
    pub fn with_line_endings(&self, text: &str) -> String {
        text.replace('\0', "").replace("\r\n", "\n").replace('\r', "\n").replace('\n', &self.line_ending())
    }

    /// Deletes every selection. A plain caret deletes what `motion` would move over: `Left` is the Backspace key.
    pub fn delete(&mut self, motion: Motion, group: Group) -> Change {
        self.delete_at_carets(group, |buffer, from| {
            let to = destination(&buffer.text, from, motion, buffer.aimed_column(from, Self::column));
            from.min(to)..from.max(to)
        })
    }

    /// Deletes every selection, and for a plain caret what `doomed` says.
    pub(crate) fn delete_at_carets(&mut self, group: Group, doomed: impl Fn(&Self, usize) -> Range<usize>) -> Change {
        let of = |one: &Selection| if one.range().is_empty() { doomed(self, one.head) } else { one.range() };
        let doomed = self.selections.iter().map(|one| Selection::over(of(one))).collect();
        // Two carets in one word may both reach its start, so the ranges can overlap.
        let doomed = normalize(doomed);
        let edits = doomed.iter().map(|selection| Edit { range: selection.range(), insert: String::new() }).collect();
        self.type_over(edits, group)
    }

    /// Takes back the last undo step and restores the selections from before it. `None` if there is nothing to undo.
    pub fn undo(&mut self) -> Option<Change> {
        let step = self.undo.pop()?;
        let change = self.make(invert(&step.change), step.selections_before.clone());
        self.redo.push(step);
        Some(change)
    }

    /// Does the last undone step again. `None` if nothing was undone, or if the text was edited since.
    pub fn redo(&mut self) -> Option<Change> {
        let step = self.redo.pop()?;
        let change = self.make(step.change.clone(), step.selections_after.clone());
        self.undo.push(step);
        Some(change)
    }

    /// Takes back the last undo step and forgets it, as if it had never been made. `None` if there is nothing to undo.
    ///
    /// This is for text that an input method wrote and then gave up. What was undone before that text stays forgotten, as
    /// after any other edit.
    pub fn cancel(&mut self) -> Option<Change> {
        let change = self.undo()?;
        self.redo.clear();
        Some(change)
    }

    /// Like [`Buffer::edit_and_select`], but as typing does it: a step of its own if a caret was moved since the last edit, and
    /// the next letter can join it. Without edits, only the selections change. A step that is due then begins with the next edit.
    pub(crate) fn type_and_select(
        &mut self,
        edits: Vec<Edit>,
        selections: Vec<Selection>,
        group: Group,
    ) -> Result<Change, EditError> {
        let group = if self.burst_over { Group::New } else { group };
        let change = self.edit_and_select(edits, selections.clone(), group)?;
        let is_due = change.edits.is_empty() && group == Group::New;
        if change.edits.is_empty() {
            self.place_selections(selections);
            // It belongs to the last step, so Redo does it again.
            if let Some(last) = self.undo.last_mut().filter(|_| !is_due) {
                last.selections_after = self.selections.clone();
            }
        }
        self.burst_over = is_due;
        Ok(change)
    }

    /// Forgets all undo steps, for a text that nobody can edit. The text stays the same one, so its version and state do too.
    pub fn forget_history(&mut self) {
        self.oldest = self.state();
        self.undo.clear();
        self.redo.clear();
    }

    /// Makes edits that put a caret after each of them.
    pub(crate) fn type_over(&mut self, edits: Vec<Edit>, group: Group) -> Change {
        let carets = carets_behind(&edits);
        self.commit(edits, carets, if self.burst_over { Group::New } else { group }, false)
    }

    /// Makes checked, sorted edits and records them for undo. `selections` are places in the old text, and `grow` as [`follow`] says.
    pub(crate) fn commit(
        &mut self,
        mut edits: Vec<Edit>,
        selections: Vec<Selection>,
        group: Group,
        grow: bool,
    ) -> Change {
        edits.retain(|edit| !edit.range.is_empty() || !edit.insert.is_empty());
        let removed = edits.iter().map(|edit| self.text.byte_slice(edit.range.clone()).to_string()).collect();
        let change = Change { before: self.version, after: self.version, edits, removed };
        if change.edits.is_empty() {
            return change;
        }

        let old_text = self.text.clone(); // Cheap: the two share their pieces.
        let selections_before = self.selections.clone();
        let selections = follow(&selections, &change.edits, grow);
        let change = self.make(change, selections);
        let mut step = Step { change: change.clone(), selections_before, selections_after: self.selections.clone() };
        if group == Group::Join
            && let Some(last) = self.undo.pop()
        {
            step.change = join(&last.change, &step.change, &old_text);
            step.selections_before = last.selections_before;
        }
        self.undo.push(step);
        self.redo.clear();
        self.burst_over = false;
        change
    }

    /// Changes the text, and returns the change with its new version numbers.
    fn make(&mut self, change: Change, selections: Vec<Selection>) -> Change {
        apply(&mut self.text, &change.edits);
        self.place_selections(selections);
        let before = self.version;
        self.version += 1;
        Change { before, after: self.version, ..change }
    }

    /// The ending of the first line, or LF if there is only one line.
    fn line_ending(&self) -> String {
        if self.line_count() == 1 {
            return "\n".into();
        }
        self.text.byte_slice(line_end(&self.text, 0)..self.text.line_to_byte(1)).to_string()
    }

    fn check_offset(&self, offset: usize) -> Result<(), EditError> {
        if offset > self.len() {
            return Err(EditError::OutOfBounds);
        }
        self.offset_to_utf16(offset).map(|_| ()).ok_or(EditError::NotCharBoundary)
    }
}

/// Knowing whether the text is on disk.
impl Buffer {
    /// Records that the text with this [`Buffer::state`] is now on disk. If the text was edited since, the document stays dirty.
    ///
    /// Typing after this starts a new undo step, so that undo can return to exactly what was saved.
    pub fn mark_saved(&mut self, state: u64) {
        self.saved = state;
        self.burst_over = true;
    }

    /// Whether the text differs from the one on disk. Undoing or redoing back to the saved text makes it clean again.
    pub fn is_dirty(&self) -> bool {
        self.state() != self.saved
    }

    /// Names the text on disk, as [`Buffer::state`] names the current one.
    pub fn saved_state(&self) -> u64 {
        self.saved
    }

    /// Names the current text by the version at which an edit first produced it.
    ///
    /// Unlike the version, it goes back to its earlier value on undo.
    pub fn state(&self) -> u64 {
        self.undo.last().map_or(self.oldest, |step| step.change.after)
    }

    /// Follows a line between two states in this buffer's undo history.
    /// The first and last nonblank characters must survive on the same line.
    pub fn line_between(&self, line: u32, from: u64, to: u64) -> Option<u32> {
        let steps: Vec<_> = self.undo.iter().chain(self.redo.iter().rev()).map(|step| &step.change).collect();
        let index = |state| {
            if state == self.oldest {
                Some(0)
            } else {
                steps.iter().position(|step| step.after == state).map(|i| i + 1)
            }
        };
        let (from, to) = (index(from)?, index(to)?);
        // The copy shares its pieces with the open document. No visible edit or undo step is made.
        let mut text = self.text.clone();
        let walk = |start: usize, end: usize, visit: &mut dyn FnMut(&[Edit]) -> Option<()>| {
            if let Some(forward) = steps.get(start..end) {
                for step in forward {
                    visit(&step.edits)?;
                }
            } else {
                for step in steps[end..start].iter().rev() {
                    visit(&invert(step).edits)?;
                }
            }
            Some(())
        };
        walk(self.undo.len(), from, &mut |edits| {
            apply(&mut text, edits);
            Some(())
        })?;
        let row = text.get_line(line as usize)?;
        let mut letters = row.chars().enumerate().filter(|(_, character)| !character.is_whitespace());
        let (first, _) = letters.next()?;
        let last = letters.last().map_or(first, |(at, _)| at);
        let start = text.line_to_byte(line as usize);
        let mut span = Selection { anchor: start + row.char_to_byte(first), head: start + row.char_to_byte(last) };
        walk(from, to, &mut |edits| {
            if edits.iter().any(|edit| edit.range.contains(&span.anchor) || edit.range.contains(&span.head)) {
                return None;
            }
            span = follow(&[span], edits, true)[0];
            apply(&mut text, edits);
            Some(())
        })?;
        let line = text.byte_to_line(span.anchor);
        (line == text.byte_to_line(span.head)).then_some(line as u32)
    }

    /// The state to which [`Buffer::undo`] would lead.
    pub fn state_before(&self) -> u64 {
        self.undo.iter().nth_back(1).map_or(self.oldest, |step| step.change.after)
    }
}

/// The places in the old text from which [`follow`] leads to the end of each edit.
fn carets_behind(edits: &[Edit]) -> Vec<Selection> {
    edits.iter().map(|edit| Selection::over(edit.range.end..edit.range.end)).collect()
}

pub(crate) fn check_size(bytes: usize) -> Result<(), EditError> {
    if bytes > MAX_BYTES { Err(EditError::TooLarge) } else { Ok(()) }
}
