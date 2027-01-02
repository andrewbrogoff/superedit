//! Compares the file of a document on disk with the text in the window, in the view of differences.
//!
//! This is for a file that another program has changed while the text here was not saved. The user can take single changes from the
//! file, all of them, or save the own text.
//!
//! What the view shows always comes from reading the file, as in `workspace`. Whatever may have changed one of the two texts only calls
//! [`Workspace::look_at_compared`]. The answer to that also ends the conflict once both texts are the same. Every press counts only for
//! the text that was compared, and "Save mine" also only for the file that was.

use crate::compared::{rows, too_much};
use crate::differences::{Content, Wish};
use crate::document::Conflict;
use crate::editor::Editor;
use crate::keys::{Redo, Undo};
use crate::staging::{Difference, Source};
use crate::workspace::{Goal, Workspace};
use gpui::{Context, Entity, Task, Window, prelude::*};
use protocol::{Failure, Hunk, HunkLine, LineKind, MOST_SHOWN_LINES, Response};
use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};
use std::time::{Duration, Instant};
use text::{Edit, Group, Point};

/// How long to look for the lines that are the same in two large texts. After that, the rest counts as changed.
const PATIENCE: Duration = Duration::from_millis(500);

/// How many unchanged lines to show above and below a change, as Git does.
const AROUND: usize = 3;

const USE_THEIRS: &str = "Use all of theirs";
const SAVE_MINE: &str = "Save mine";

pub(crate) struct OnDisk {
    /// `None` until the file was read and compared.
    shown: Option<Shown>,
    /// Compares the newest texts.
    comparing: Task<()>,
}

/// What the view shows.
struct Shown {
    /// The [`text::Buffer::version`] of the document.
    version: u64,
    /// The state of the file, as a conflict names it.
    file: Conflict,
    /// For each change, what makes the text the same as the file there.
    edits: Vec<Edit>,
}

impl Workspace {
    /// Shows how the file of a document differs from its text, and gives the view the keyboard.
    pub(crate) fn compare(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = editor.read(cx).document.path().map(String::from) else { return };
        let shows_it = |open: &Difference| open.path == path && matches!(open.source, Source::Disk(_));
        if !self.difference.as_ref().is_some_and(shows_it) {
            let source = Source::Disk(OnDisk { shown: None, comparing: Task::ready(()) });
            self.replace_difference(path, source, "Reading the file…", window, cx);
        }
        self.activate(self.editors.len(), window, cx);
    }

    /// Whether the view is there and compares the text of this file's document with something: the file, an earlier version, or the last commit.
    pub(crate) fn is_compared(&self, path: &str) -> bool {
        self.difference.as_ref().is_some_and(|open| open.path == path && !matches!(open.source, Source::Git(_)))
    }

    /// The document whose text is compared with something, if that is what the window shows.
    pub(crate) fn compared_in_front(&self, cx: &Context<Self>) -> Option<Entity<Editor>> {
        let path = &self.difference_in_front()?.path;
        let index = self.position(path, cx).filter(|_| self.is_compared(path))?;
        Some(self.editors[index].clone())
    }

    /// The document to save when the user presses the key for that in the view. That must show the file that would be replaced.
    pub(crate) fn compared_to_save(&self, cx: &Context<Self>) -> Option<Entity<Editor>> {
        let editor = self.compared_in_front(cx)?;
        let Source::Disk(OnDisk { shown, .. }) = &self.difference.as_ref()?.source else {
            return Some(editor); // An earlier version says nothing about the file.
        };
        let is_shown = shown.as_ref().is_some_and(|shown| editor.read(cx).document.has_file(&shown.file));
        is_shown.then_some(editor)
    }

    /// Must be called whenever the view comes to the front, and when a text was edited or saved. If the file changes, it is read anyway.
    pub(crate) fn look_at_compared(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.compared_in_front(cx) else { return };
        match self.difference.as_ref().map(|open| &open.source) {
            Some(Source::Disk(_)) => self.look(&editor, cx),
            _ => self.compare_with_earlier(cx),
        }
    }

    /// Compares the text of a document with its file, which was just read, and shows the result.
    ///
    /// If the file is there, but is no text that a document can have as a whole, the user can neither take it nor replace it. Then this
    /// goes back to the document, where a line says why.
    pub(crate) fn compare_with(
        &mut self,
        file: Result<Response, Failure>,
        editor: &Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(&self.difference, Some(Difference { source: Source::Disk(_), .. })) {
            return; // The view compares the text with an earlier version, which no news of the file changes.
        }
        let (theirs, file) = match file {
            Ok(Response::File { text, stamp, .. }) => (Ok(text), Conflict::Changed(stamp)),
            Err(Failure::Failed(reason)) => (Err(reason.clone()), Conflict::Unreadable(Failure::Failed(reason))),
            _ => return self.close_difference(window, cx),
        };
        let version = editor.read(cx).document.version();
        let Some(Difference { view, path, source: Source::Disk(disk) }) = &self.difference else { return };
        let is_same = disk.shown.as_ref().is_some_and(|shown| shown.version == version && shown.file == file);
        let (view, path) = (view.clone(), self.path_inside(path));
        let comparing = if is_same {
            Task::ready(()) // Something else may have been compared in between.
        } else {
            let mine = editor.read(cx).document.text();
            let compared = cx.background_spawn(async move { content(&path, theirs.as_deref(), &mine, &ON_DISK) });
            cx.spawn(async move |workspace, cx| {
                let (content, edits) = compared.await;
                let _ = workspace.update(cx, |workspace, cx| {
                    if let Some(Difference { source: Source::Disk(disk), .. }) = &mut workspace.difference {
                        disk.shown = Some(Shown { version, file, edits });
                        view.update(cx, |view, cx| view.show(content, cx));
                    }
                });
            })
        };
        if let Some(Difference { source: Source::Disk(disk), .. }) = &mut self.difference {
            disk.comparing = comparing;
        }
    }

    /// Does what the user wants in a view that compares something with the text of a document, unless it is one of the buttons.
    /// Then it returns that document.
    pub(crate) fn wished_of_document(
        &mut self,
        path: String,
        wish: &Wish,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Editor>> {
        let editor = self.compared_in_front(cx)?;
        match *wish {
            Wish::Open(line) => self.open_file(path, Some(Goal::Point(Point { line, utf16: 0 })), window, cx),
            Wish::Undo => editor.update(cx, |editor, cx| editor.undo(&Undo, window, cx)),
            Wish::Redo => editor.update(cx, |editor, cx| editor.redo(&Redo, window, cx)),
            Wish::Change(_) | Wish::Lines(..) | Wish::Whole(_) => return Some(editor),
        }
        None
    }

    /// Does what the user wants in the view. Edits can be undone, and nothing but "Save mine" writes the file.
    pub(crate) fn wished_of_disk(&mut self, path: String, wish: &Wish, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.wished_of_document(path, wish, window, cx) else { return };
        let Some(Difference { source: Source::Disk(OnDisk { shown: Some(shown), .. }), .. }) = &self.difference else {
            return;
        };
        let document = &editor.read(cx).document;
        if shown.version != document.version() || !document.has_file(&shown.file) {
            return; // The view is about to show something else.
        }
        match *wish {
            Wish::Change(index) => {
                let edit = shown.edits[index].clone();
                editor.update(cx, |editor, cx| {
                    let change = editor.document.edit(|buffer| buffer.edit(vec![edit], Group::New).ok());
                    editor.finish_single_edit(change, window, cx);
                });
            }
            Wish::Whole(USE_THEIRS) => {
                self.stop_closing();
                self.use_theirs(&editor, cx);
            }
            Wish::Whole(SAVE_MINE) => {
                let seen = shown.file.clone();
                self.save_mine(&editor, &seen, window, cx);
            }
            _ => {}
        }
    }
}

/// What a view calls the text that it compares with the one of a document, and the buttons that take from it.
pub(crate) struct Names {
    /// Such as `on disk`.
    pub theirs: &'static str,
    /// What there is to say if it cannot be read, before the reason, and if both texts are the same.
    pub unreadable: &'static str,
    pub same: &'static str,
    pub change_button: &'static str,
    /// The first takes all of the other text. The others are still there if that cannot be read.
    pub whole_buttons: &'static [&'static str],
    /// Whose lines these are, for a screen reader.
    pub side: &'static str,
}

const ON_DISK: Names = Names {
    theirs: "on disk",
    unreadable: "There is nothing to compare, because the file cannot be read",
    same: "The file on disk and your text are the same.",
    change_button: "Take theirs",
    whole_buttons: &[USE_THEIRS, SAVE_MINE],
    side: "their",
};

/// Says in rows or in words how another text differs from the one of a document. For each change, the edit that takes it from the
/// other text comes along.
pub(crate) fn content(path: &str, theirs: Result<&str, &String>, mine: &str, names: &Names) -> (Content, Vec<Edit>) {
    let title = format!("- {}, + your text: {path}", names.theirs);
    let theirs = match theirs {
        Ok(theirs) => theirs,
        Err(reason) => {
            let instead = format!("{}: {reason}", names.unreadable);
            return (Content::words(title, instead, names.whole_buttons.iter().skip(1).copied().collect()), vec![]);
        }
    };
    let (hunks, edits) = compare(theirs, mine);
    if edits.is_empty() {
        return (Content::words(title, names.same.into(), vec![]), vec![]);
    }
    // For `rows`, only LF ends a line, as for Git.
    let end = |line: &str| if line.ends_with('\r') { "\n" } else { "" };
    let by_lines: String = lines(mine).flat_map(|line| [line, end(line)]).collect();
    let content = Content {
        title,
        rows: rows(&hunks, path, Some(&by_lines)),
        instead: too_much(),
        change_button: Some(names.change_button),
        by_lines: false,
        whole_buttons: names.whole_buttons.to_vec(),
        sides: [names.side, "your"],
        has_file: true,
    };
    (content, edits)
}

/// Finds the changes that lead from one text to another, and for each the edit of the new text that takes it back.
///
/// As with those from Git, one unchanged line is enough to make two changes. There are no hunks if more than [`MOST_SHOWN_LINES`] differ.
fn compare(old: &str, new: &str) -> (Vec<Hunk>, Vec<Edit>) {
    let [old_lines, new_lines] = [old, new].map(|text| lines(text).collect::<Vec<_>>());
    let deadline = Some(Instant::now() + PATIENCE);
    let steps = capture_diff_slices_deadline(Algorithm::Myers, &old_lines, &new_lines, deadline);
    let same = steps.iter().filter(|step| step.tag() == DiffTag::Equal);
    let end = (old_lines.len()..old_lines.len(), new_lines.len()..new_lines.len());
    // The lines between those that are the same.
    let mut changes = vec![];
    let (mut old_end, mut new_end) = (0, 0);
    for (old, new) in same.map(|step| (step.old_range(), step.new_range())).chain([end]) {
        if old_end < old.start || new_end < new.start {
            changes.push((old_end..old.start, new_end..new.start));
        }
        (old_end, new_end) = (old.end, new.end);
    }

    let size = |lines: &[&str]| lines.iter().map(|line| line.len()).sum::<usize>();
    let (mut hunks, mut edits) = (vec![], vec![]);
    let is_too_much = changes.iter().map(|(old, new)| old.len() + new.len()).sum::<usize>() > MOST_SHOWN_LINES;
    // Of the new text: how many lines were gone through, how many bytes these are, and which line is the first that was not shown.
    let (mut line, mut place, mut unseen) = (0, 0, 0);
    for (index, (old, new)) in changes.iter().enumerate() {
        let (removed, added) = (&old_lines[old.clone()], &new_lines[new.clone()]);
        let start = place + size(&new_lines[line..new.start]);
        (line, place) = (new.end, start + size(added));
        edits.push(Edit { range: start..place, insert: removed.concat() });
        if is_too_much {
            continue; // Millions of lines would take far more memory than the texts.
        }

        let next = changes.get(index + 1).map_or(new_lines.len(), |(_, new)| new.start);
        let above = unseen.max(new.start.saturating_sub(AROUND))..new.start;
        unseen = next.min(new.end + AROUND);
        let parts = [
            (LineKind::Context, &new_lines[above.clone()]),
            (LineKind::Removed, removed),
            (LineKind::Added, added),
            (LineKind::Context, &new_lines[new.end..unseen]),
        ];
        let lines = parts.into_iter().flat_map(|(kind, lines)| lines.iter().map(move |line| hunk_line(kind, line)));
        // A text has at most 8 Mi lines.
        let (old_start, new_start) = ((old.start - above.len()) as u32, above.start as u32);
        hunks.push(Hunk { old_start, new_start, lines: lines.collect() });
    }
    (hunks, edits)
}

fn hunk_line(kind: LineKind, line: &str) -> HunkLine {
    HunkLine { kind, text: line.strip_suffix('\n').unwrap_or(line).into(), ends: line.ends_with(['\n', '\r']) }
}

/// The lines with their endings, which are those of a [`text::Buffer`]: LF, CRLF, or a CR alone.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let length = |place: usize| place + if rest[place..].starts_with("\r\n") { 2 } else { 1 };
        let line;
        (line, rest) = rest.split_at(rest.find(['\n', '\r']).map_or(rest.len(), length));
        (!line.is_empty()).then_some(line)
    })
}
