//! One open document: its text, and everything that keeps this text from being lost.
//!
//! The text itself is a [`Buffer`], which can be read through the [`Document`] but only changed by [`Document::edit`]. So no change can
//! miss the journal, the copy on disk that brings unsaved text back after a crash.
//!
//! A document also knows which state of its file it is based on. If another program changes the file, that shows here, and
//! nothing is overwritten before the user has chosen. This file never talks to the backend. `workspace` does, and reports here.

use crate::wrap::Wrap;
use journal::{Journal, Journals, Recovery};
use protocol::{Failure, Request, Snapshot, Stamp, TextEdit};
use std::{io, ops::Deref, path::Path, rc::Rc, time::Instant};
use text::{Buffer, Change, Edit, EditError, Group, Motion, Point, Selection};

/// The version of no text at all. Marking it as saved says that the text is not on disk, whatever is undone.
const NEVER: u64 = u64::MAX;

/// Why a text cannot be changed if its file is larger than [`text::MAX_BYTES`].
const ONLY_THE_START: &str = "it is larger than 8 MiB, and only the first 8 MiB are shown";

/// Where the journals of the documents of one window are kept.
pub struct Store {
    /// The open folder.
    pub(crate) folder: String,
    pub(crate) journals: Journals,
}

impl Store {
    /// Keeps journals in `state_dir`, marked as belonging to the open `folder`.
    pub fn new(state_dir: &Path, folder: String) -> Self {
        Self { folder, journals: Journals::new(state_dir) }
    }

    /// Takes over what an earlier window left behind.
    pub(crate) fn recover(&self) -> io::Result<Recovery<Stamp>> {
        self.journals.recover(&self.folder)
    }
}

/// An open document. It has a journal exactly while it has unsaved text.
pub struct Document {
    buffer: Buffer,
    /// `None` for a field, such as the box for a new name. It is never saved, and nobody misses its text after a crash.
    store: Option<Rc<Store>>,
    /// `None` until the user has chosen a place for a new document.
    path: Option<String>,
    /// Whether the text was never in the file at `path`, so that this may turn out to be the wrong place.
    pub(crate) is_new: bool,
    /// The stamp of the file that the text is based on, or `None` if there was no file.
    base: Option<Stamp>,
    conflict: Option<Conflict>,
    /// The version of the text that the user wants to be replaced by what is in the file.
    given_up: Option<u64>,
    /// Why the text cannot be changed or saved, for the user.
    read_only: Option<String>,
    /// Whether the dialog is open in which the user chooses a place for it.
    pub(crate) choosing_place: bool,
    /// The save that the backend has not answered yet.
    pub(crate) saving: Option<Saving>,
    /// How many saves were sent so far. A file that was read meanwhile may be the one from before a save or from after it.
    pub(crate) saves: u64,
    /// Why the last save failed, until there is another one.
    pub(crate) save_error: Option<String>,
    /// Whether the backend is reading the file for this document.
    pub(crate) reading: bool,
    /// Whether the file may have changed since the backend was last asked to read it.
    pub(crate) outdated: bool,
    /// The version of the text that the backend has.
    pub(crate) synced: Option<u64>,
    journal: Option<Journal>,
    /// What the user is told about the journal, see [`Document::look_at_journal`].
    journal_error: Option<String>,
}

/// Why the text must not simply be saved.
#[derive(Clone, PartialEq)]
pub(crate) enum Conflict {
    /// Another program wrote the file, which now has this stamp.
    Changed(Stamp),
    /// The file cannot be read any more, most often because it was deleted.
    Unreadable(Failure),
}

/// A save on its way. It is kept so that a new backend can be sent exactly the same one.
pub(crate) struct Saving {
    snapshot: Snapshot,
    expected: Option<Stamp>,
    /// When it was sent.
    pub since: Instant,
    /// The text that the user asked to save in the meantime.
    next: Option<Snapshot>,
}

impl Saving {
    pub fn request(&self) -> Request {
        Request::Save { snapshot: self.snapshot.clone(), expected: self.expected }
    }
}

impl Deref for Document {
    type Target = Buffer;

    fn deref(&self) -> &Buffer {
        &self.buffer
    }
}

/// Opening and closing.
impl Document {
    /// A new document, which has no file yet.
    pub fn untitled(buffer: Buffer, store: Rc<Store>) -> Self {
        Self::with(buffer, Some(store))
    }

    /// The text of a field.
    pub(crate) fn field(text: &str) -> Self {
        Self::with(Buffer::new(text).expect("no text of the program itself is too large"), None)
    }

    fn with(buffer: Buffer, store: Option<Rc<Store>>) -> Self {
        Self {
            buffer,
            store,
            path: None,
            is_new: true,
            base: None,
            conflict: None,
            given_up: None,
            read_only: None,
            choosing_place: false,
            saving: None,
            saves: 0,
            save_error: None,
            reading: false,
            outdated: false,
            synced: None,
            journal: None,
            journal_error: None,
        }
    }

    /// A document that was just read from its file. If `is_whole` is false, this is only the start of the file.
    pub(crate) fn opened(path: String, text: &str, stamp: Stamp, is_whole: bool, store: Rc<Store>) -> Self {
        let buffer = Buffer::new(text).expect("the backend sends no larger text");
        let read_only = (!is_whole).then(|| ONLY_THE_START.into());
        Self { path: Some(path), is_new: false, base: Some(stamp), read_only, ..Self::untitled(buffer, store) }
    }

    /// The unsaved text of an earlier window.
    pub(crate) fn recovered(found: journal::Document<Stamp>, journal: Journal, store: Rc<Store>) -> Self {
        let mut buffer = Buffer::new(&found.text).expect("a journal holds no larger text");
        buffer.mark_saved(NEVER);
        let is_new = found.stamp.is_none();
        Self { path: found.path, is_new, base: found.stamp, journal: Some(journal), ..Self::untitled(buffer, store) }
    }

    /// Forgets the journal, because the tab is closed and the user does not want the text back.
    pub(crate) fn discard(&mut self) {
        self.journal_error = None;
        if let Some(journal) = self.journal.take() {
            journal.delete();
        }
    }
}

/// Knowing about it.
impl Document {
    pub(crate) fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// The stamp of the file that the text is based on. Without unsaved text, both are the same.
    pub(crate) fn stamp(&self) -> Option<Stamp> {
        self.base
    }

    pub(crate) fn is_field(&self) -> bool {
        self.store.is_none()
    }

    /// Whether text would be lost if there were no journal.
    pub(crate) fn is_unsaved(&self) -> bool {
        self.buffer.is_dirty() || self.conflict.is_some()
    }

    /// Whether the last save that the user asked for is under way and has exactly this text.
    pub(crate) fn is_being_saved(&self) -> bool {
        let last = self.saving.as_ref().map(|saving| saving.next.as_ref().unwrap_or(&saving.snapshot));
        last.is_some_and(|snapshot| snapshot.version == self.buffer.state())
    }

    pub(crate) fn conflict(&self) -> Option<&Conflict> {
        self.conflict.as_ref()
    }

    /// Why the text cannot be changed, if so.
    pub(crate) fn read_only(&self) -> Option<&str> {
        self.read_only.as_deref()
    }

    pub(crate) fn set_read_only(&mut self, reason: Option<String>) {
        self.read_only = reason;
    }

    /// Says in plain words what a conflict is about.
    pub(crate) fn describe(&self, conflict: &Conflict) -> String {
        let name = name_of(self.path());
        match conflict {
            Conflict::Changed(_) if self.is_new => format!("There is already a file {name}"),
            Conflict::Changed(_) => format!("Another program changed {name}"),
            Conflict::Unreadable(_) => format!("The file of {name} cannot be read"),
        }
    }

    /// Why a crash would lose text at the moment, as far as is known.
    pub(crate) fn journal_error(&self) -> Option<&str> {
        self.journal_error.as_deref()
    }

    /// Whether the file is in this state, as far as is known. Then the next save replaces nothing else, once the conflict is over.
    pub(crate) fn has_file(&self, file: &Conflict) -> bool {
        match (&self.conflict, file) {
            (Some(conflict), _) => conflict == file,
            (None, Conflict::Changed(stamp)) => self.base == Some(*stamp),
            (None, Conflict::Unreadable(_)) => self.base.is_none(),
        }
    }

    /// What was last seen on disk, even if the text in the editor is based on an older file.
    pub(crate) fn disk_stamp(&self) -> Option<Stamp> {
        match &self.conflict {
            None => self.base,
            Some(Conflict::Changed(stamp)) => Some(*stamp),
            Some(Conflict::Unreadable(_)) => None,
        }
    }

    /// Whether news of the file only says what is known already, as it does after each of our own saves.
    pub(crate) fn knows(&self, news: Option<Stamp>) -> bool {
        news.is_some() && news == self.disk_stamp() && self.saving.is_none() && !self.reading
    }
}

/// Changing the text.
impl Document {
    /// Changes the text, and gives the change to the journal, which writes it within moments. `make` returns the change it made.
    /// If the text can only be read, nothing happens.
    pub(crate) fn edit(&mut self, make: impl FnOnce(&mut Buffer) -> Option<Change>) -> Option<Change> {
        if self.read_only.is_some() {
            return None;
        }
        let change = make(&mut self.buffer)?;
        if !change.edits.is_empty() {
            self.record(&change);
        }
        Some(change)
    }

    fn record(&mut self, change: &Change) {
        if !self.is_unsaved() {
            self.discard(); // The user went back to the saved text.
        } else if !self.journal.as_mut().is_some_and(|journal| journal.append(change)) {
            self.restart_journal();
        }
    }

    /// Finds out how the journal is doing, and starts it again if it has stopped. The writing happens behind the scenes, so an error
    /// shows only here, and `workspace` calls this now and then. Returns whether there is something new to tell the user.
    pub(crate) fn look_at_journal(&mut self) -> bool {
        // Before the new start, because nothing is known yet about how that goes.
        let error = self.journal.as_ref().and_then(Journal::error);
        if self.journal.as_ref().is_some_and(Journal::must_restart) {
            self.restart_journal();
        }
        let is_new = error != self.journal_error;
        self.journal_error = error;
        is_new
    }

    /// Begins a journal with the text as it is now. An older one of this document counts until that has worked.
    pub(crate) fn restart_journal(&mut self) {
        let Some(store) = &self.store else { return };
        if self.journal.as_mut().is_some_and(|journal| !journal.has_room(self.buffer.len())) {
            return;
        }
        let document = journal::Document {
            folder: store.folder.clone(),
            path: self.path.clone(),
            stamp: self.base,
            text: self.buffer.text(),
        };
        match &mut self.journal {
            Some(journal) => journal.replace(document),
            None => self.journal = Some(store.journals.create(document)),
        }
    }

    pub(crate) fn set_selections(&mut self, selections: Vec<Selection>) -> Result<(), EditError> {
        self.buffer.set_selections(selections)
    }

    /// `wrap` says which rows the lines are shown in, if there is more than one for each.
    pub(crate) fn move_selections(&mut self, motion: Motion, extend: bool, wrap: Option<&Wrap>) {
        match wrap {
            Some(wrap) => self.buffer.move_selections_in_rows(motion, extend, |text, line| wrap.breaks(text, line)),
            None => self.buffer.move_selections(motion, extend),
        }
    }
}

/// Saving, and what other programs do to the file.
impl Document {
    /// Gives a document its first place or follows a rename without changing what counts as saved.
    pub(crate) fn set_path(&mut self, path: String) {
        if self.path.is_none() {
            self.buffer.mark_saved(NEVER); // Even an empty document is not on disk yet.
        }
        if let Some(save) = &mut self.saving {
            save.snapshot.path.clone_from(&path);
            if let Some(next) = &mut save.next {
                next.path.clone_from(&path);
            }
        }
        self.path = Some(path);
        self.synced = None;
        self.reading = false;
        if self.is_unsaved() {
            self.restart_journal();
        }
    }

    /// Makes it a new document, whatever file it belonged to. So the next save asks for a place.
    pub(crate) fn forget_place(&mut self) {
        if self.path.take().is_none() {
            return;
        }
        self.is_new = true;
        self.base = None;
        self.conflict = None;
        self.given_up = None;
        self.save_error = None;
        self.reading = false;
        self.outdated = false;
        self.synced = None;
        self.restart_journal();
    }

    /// Starts to save the current text, and returns what to send. During another save, it keeps the text until that is answered.
    /// A document without a path cannot be saved. The text is named by its state, so that Undo can come back to it.
    pub(crate) fn start_save(&mut self, now: Instant) -> Option<Request> {
        let snapshot = Snapshot { path: self.path.clone()?, version: self.buffer.state(), text: self.buffer.text() };
        if let Some(saving) = &mut self.saving {
            saving.next = (snapshot.version != saving.snapshot.version).then_some(snapshot);
            self.buffer.mark_saved(NEVER); // So Undo stops at this text too, as at that of the first save.
            return None;
        }
        Some(self.send(snapshot, now))
    }

    /// Until the save is answered, nobody knows what the file holds. So no version counts as saved, not even one that Undo
    /// brings back. If the save fails, it stays like that until the file is saved or read.
    fn send(&mut self, snapshot: Snapshot, now: Instant) -> Request {
        self.buffer.mark_saved(NEVER);
        self.saves += 1;
        self.save_error = None;
        self.saving.insert(Saving { snapshot, expected: self.base, since: now, next: None }).request()
    }

    /// The backend has answered the save. `saved` is the state of the text and the stamp of the file, if it worked.
    /// If it did, the text that the user asked to save in the meantime is next, and this returns what to send.
    pub(crate) fn end_save(&mut self, saved: Option<(u64, Stamp)>, now: Instant) -> Option<Request> {
        let next = self.saving.take().and_then(|saving| saving.next);
        let request = saved.and_then(|(state, stamp)| {
            self.is_new = false;
            self.base = Some(stamp);
            self.buffer.mark_saved(state);
            next.map(|snapshot| self.send(snapshot, now))
        });
        if !self.is_unsaved() {
            self.discard();
        } else if saved.is_some() {
            self.restart_journal(); // The text was edited since. It is now based on another file than the journal says.
        }
        request
    }

    /// Lets the text be replaced by what is in the file, as soon as that was read. Text that is typed until then is kept.
    pub(crate) fn give_up(&mut self) {
        self.given_up = Some(self.buffer.version());
    }

    /// Takes in what the file holds now. If no unsaved text is lost by it, the document follows the file, and the change is returned.
    /// If `is_whole` is false, `text` is only the start of the file.
    pub(crate) fn file_was_read(&mut self, text: &str, stamp: Stamp, is_whole: bool) -> Option<Change> {
        if self.base == Some(stamp) && !self.is_unsaved() {
            return None; // Nothing is new, and the carets keep the column that they aim for.
        }
        if !is_whole && self.is_unsaved() {
            // Neither text can take the place of the other: this one is not whole, and a save would cut the file.
            self.file_is_unreadable(Failure::TooLarge);
            return None;
        }
        let was_read_only = self.read_only.is_some();
        self.read_only = (!is_whole).then(|| ONLY_THE_START.into());
        let is_given_up = self.given_up.take() == Some(self.buffer.version());
        // Once there is a conflict, the user chooses, even if Undo goes back to the saved text. Redo would lose what was undone.
        let may_follow = !self.buffer.is_dirty() && !matches!(self.conflict, Some(Conflict::Changed(_)));
        if is_given_up || may_follow || self.buffer.text() == text {
            let change = follow_file(&mut self.buffer, text);
            if was_read_only || !is_whole {
                // Undo must never bring back a text that is only the start of a file. And of a growing log, each start would stay in
                // memory.
                self.buffer.forget_history();
            }
            self.is_new = false;
            self.base = Some(stamp);
            self.conflict = None;
            self.save_error = None;
            self.buffer.mark_saved(self.buffer.state());
            self.discard();
            return Some(change);
        }
        self.conflict = (self.base != Some(stamp)).then_some(Conflict::Changed(stamp));
        None
    }

    /// Takes in that the file cannot be read.
    pub(crate) fn file_is_unreadable(&mut self, failure: Failure) {
        self.given_up = None;
        if self.read_only.is_some() {
            // There is nothing to save, and so nothing to decide.
            self.read_only = Some(format!("its file cannot be read any more: {}", explain(failure)));
            self.base = None; // The next news of the file is news, even if it is the same one again.
            return;
        }
        if self.base.is_none() && matches!(failure, Failure::Failed(_)) {
            self.conflict = None; // It is a new document, so there should be no file.
            return;
        }
        self.conflict = Some(Conflict::Unreadable(failure));
        // The text may have been safe in the file until now.
        if self.journal.is_none() {
            self.restart_journal();
        }
    }

    /// Lets the next save overwrite the file, unless it has changed since the user was asked about this conflict.
    pub(crate) fn keep_mine(&mut self, conflict: &Conflict) {
        self.given_up = None;
        if self.conflict.as_ref() != Some(conflict) {
            return;
        }
        self.base = match conflict {
            Conflict::Changed(stamp) => Some(*stamp),
            Conflict::Unreadable(_) => None,
        };
        self.conflict = None;
        self.buffer.mark_saved(NEVER);
    }
}

/// Makes the buffer hold `text`, with a single edit that leaves out what is the same at the start and at the end.
///
/// The carets stay with the text behind them. Where that changed too, they keep their line and column.
fn follow_file(buffer: &mut Buffer, text: &str) -> Change {
    let edit = difference(&buffer.text(), text);
    let (changed, inserted) = (edit.range.clone(), edit.insert.len());
    let place = |offset: usize| (offset, buffer.point(offset).expect("carets are inside the document"));
    let places: Vec<_> = buffer.selections().iter().map(|one| (place(one.anchor), place(one.head))).collect();

    let change = buffer.edit(vec![edit], Group::New).expect("no file larger than a document is ever read");
    if changed.is_empty() {
        return change; // The buffer has moved the carets already, and Redo will do the same.
    }

    let moved = |(offset, point): (usize, Point)| {
        if offset >= changed.end {
            offset - changed.len() + inserted
        } else {
            buffer.offset(point).unwrap_or(changed.start + inserted)
        }
    };
    let selections = places.into_iter().map(|(anchor, head)| Selection { anchor: moved(anchor), head: moved(head) });
    let selections = selections.collect();
    buffer.set_selections(selections).expect("both ends are inside the new text");
    change
}

/// Returns the shortest single edit that turns `old` into `new`.
pub(crate) fn difference(old: &str, new: &str) -> Edit {
    let same = |(one, other): &(char, char)| one == other;
    let length = |pair: (char, char)| pair.0.len_utf8();
    let mut start: usize = old.chars().zip(new.chars()).take_while(same).map(length).sum();
    // If two adjacent lines start alike, prefer inserting or removing a whole line. A shared ending alone
    // must not split the last line when the file has no final newline.
    let whole = old[..start].rfind(['\r', '\n']).map_or(0, |at| at + 1);
    let (before, after) = (&old[whole..], &new[whole..]);
    let extra = before.strip_suffix(after).or_else(|| after.strip_suffix(before));
    if extra.is_some_and(|lines| lines.ends_with(['\r', '\n'])) {
        start = whole;
    }
    let end: usize = old[start..].chars().rev().zip(new[start..].chars().rev()).take_while(same).map(length).sum();
    Edit { range: start..old.len() - end, insert: new[start..new.len() - end].into() }
}

/// Turns an edit of a language server into one of our own. Returns `None` if the text has no such place.
pub(crate) fn edit_of(text: &Buffer, edit: TextEdit) -> Option<Edit> {
    Some(Edit { range: text.offset(edit.start)?..text.offset(edit.end)?, insert: edit.insert })
}

/// The name to show for a path, or for a document without one.
pub(crate) fn name_of(path: Option<&str>) -> &str {
    path.map_or("Untitled", |path| Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or(path))
}

/// Says in plain words why something could not be done.
pub(crate) fn explain(failure: Failure) -> String {
    match failure {
        Failure::Failed(reason) | Failure::Unsupported(reason) => reason,
        Failure::TooLarge => "the file is larger than 8 MiB, which is the most superedit can change".into(),
        Failure::Stale => "a text was changed in the meantime".into(),
        // Nobody gets this, because a conflict becomes a question.
        Failure::Conflict => "this is not possible at the moment".into(),
        // Such as if the user took their trust back meanwhile.
        Failure::Untrusted => "the folder is not trusted".into(),
    }
}
