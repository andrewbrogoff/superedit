//! Reformatting the document in front, with the tool of its language. That follows the settings of the project.
//!
//! The tool is a language server, and it answers with edits. Ruff puts one edit over everything between the first and the last change.
//! Made like that, all carets, breakpoints and marks in there would lose their places. So the old and the new text are compared, and
//! only what really differs is edited. Undo takes all of it back in one step.
//!
//! The answer can take a while. If the user types meanwhile, their text stays as it is. The same goes for a box or a list that has come
//! up over the text and waits for a key. New text would close it, and the key would go into the text.

use crate::document::{explain, name_of};
use crate::editor::Editor;
use crate::keys::Reformat;
use crate::popup::Spot;
use crate::rename::check;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use protocol::{Failure, LanguageAsk, Response, TextEdit, formatter};
use similar::{Algorithm, capture_diff_slices_deadline};
use std::time::{Duration, Instant};
use text::Edit;
use unicode_segmentation::UnicodeSegmentation;

/// How long to look for what is the same in the old and the new text. After that, the rest counts as changed.
const PATIENCE: Duration = Duration::from_millis(100);

impl Workspace {
    pub(crate) fn reformat(&mut self, _: &Reformat, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spot) = self.spot(cx).filter(|spot| self.is_at(*spot, window, cx)) else { return };
        let Some(editor) = self.editor().cloned() else { return };
        let path = editor.read(cx).document.path().unwrap_or_default();
        let Some(tool) = formatter(path) else {
            return self.note(spot, "Nothing here reformats this kind of file.".into(), cx);
        };
        let unit = editor.read(cx).indent_unit();
        let spaces = unit != "\t";
        // The width of a tab counts only where the lines have both.
        let ask = LanguageAsk::Format { tab: if spaces { unit.len() as u32 } else { 4 }, spaces };
        let work = Some(format!("reformatting {}", name_of(Some(path))));
        let Some(at) = self.place_to_ask(spot.selection.head, cx) else { return };
        let answer = self.ask_patiently(at, ask, work, None, cx);
        self.popup = None; // A list that is open already would be in the way of the answer.
        cx.notify();
        let task = cx.spawn_in(window, async move |workspace, cx| {
            let Some(answer) = answer.await else { return };
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.formatted_text_came(spot, tool, answer, window, cx);
            });
        });
        // If the key is pressed twice, only the second answer counts. The first one would make that stale.
        editor.update(cx, |editor, _| editor.reformatting = Some(task));
    }

    fn formatted_text_came(
        &mut self,
        spot: Spot,
        tool: &str,
        answer: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.find(spot.editor).filter(|_| !self.has_left()) else { return };
        let is_same_text = editor.read(cx).document.version() == spot.version;
        let is_in_the_way = self.is_busy_with(spot.editor);
        let result = match answer {
            Ok(Response::Edits(edits)) if is_same_text => editor.read(cx).formatting(edits),
            Ok(_) => Err(Failure::Stale),
            Err(failure) => Err(failure),
        };
        let result = match result {
            Ok(edits) if is_in_the_way && !edits.is_empty() => {
                Err(Failure::Failed("a rename or a list of choices came first".into()))
            }
            result => result,
        };
        let is_at = !is_in_the_way && self.is_at(spot, window, cx);
        match result {
            Ok(edits) if !edits.is_empty() => editor.update(cx, |editor, cx| editor.edit_in_place(edits, window, cx)),
            Ok(_) if !is_at => {}
            Ok(_) => {
                let doubt = "That can also mean a syntax error, or settings that leave this file out.";
                self.note(spot, format!("{tool} changes nothing here. {doubt}"), cx);
            }
            Err(failure) if is_at => self.note_failure(spot, failure, cx),
            Err(failure) => {
                let reason = explain(failure);
                if !self.tools.is_told(&reason) {
                    let name = name_of(editor.read(cx).document.path()).to_owned();
                    self.tell(format!("{name} was not reformatted: {reason}"), cx);
                }
            }
        }
    }
}

impl Editor {
    /// Returns the small edits that do the same as those of a formatter.
    fn formatting(&self, edits: Vec<TextEdit>) -> Result<Vec<Edit>, Failure> {
        let old = self.document.text();
        let (edits, new) = check(&old, edits)?;
        if edits.is_empty() {
            return Ok(edits); // Even the line endings stay as they are.
        }
        Ok(differences(&old, &self.document.with_line_endings(&new)))
    }
}

/// Returns small edits that turn `old` into `new`. Only the kind of a line ending is left as it is.
fn differences(old: &str, new: &str) -> Vec<Edit> {
    let deadline = Instant::now() + PATIENCE;
    let [old_lines, new_lines] = [old, new].map(|text| text.split_inclusive('\n').collect::<Vec<_>>());
    let (old_words, new_words) = (words(&old_lines, " "), words(&new_lines, "  "));
    let mut edits = vec![];
    let mut place = 0;
    for step in capture_diff_slices_deadline(Algorithm::Myers, &old_words, &new_words, Some(deadline)) {
        let (old, new) = (&old_lines[step.old_range()], &new_lines[step.new_range()]);
        if old.len() == new.len() {
            for (old, new) in old.iter().zip(new) {
                compare(without_ending(old, new), place, deadline, &mut edits);
                place += old.len();
            }
        } else {
            let old = old.concat();
            compare((&old, &new.concat()), place, deadline, &mut edits);
            place += old.len();
        }
    }
    edits
}

/// The lines without their blanks, which are most of what formatters change. So nearly every line finds its old one.
///
/// An empty line becomes `empty`, which must be another one for each text. Two empty lines are never taken for the same one, because then
/// the code between them would count as new.
fn words(lines: &[&str], empty: &str) -> Vec<String> {
    let of = |line: &&str| line.split_whitespace().collect::<String>();
    lines.iter().map(of).map(|words| if words.is_empty() { empty.into() } else { words }).collect()
}

/// Two lines without their endings, if both have one. A file can have several kinds, and that is not for us to change.
fn without_ending<'a>(old: &'a str, new: &'a str) -> (&'a str, &'a str) {
    if old.ends_with('\n') && new.ends_with('\n') {
        (old.trim_end_matches(['\r', '\n']), new.trim_end_matches(['\r', '\n']))
    } else {
        (old, new)
    }
}

/// Compares two texts letter by letter, and adds the edits that turn the first into the second. It starts at `place` in the document.
fn compare((old, new): (&str, &str), mut place: usize, deadline: Instant, edits: &mut Vec<Edit>) {
    if old == new {
        return;
    }
    let [old, new] = [old, new].map(|text| text.graphemes(true).collect::<Vec<_>>());
    for step in capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(deadline)) {
        let (removed, insert) = (old[step.old_range()].concat(), new[step.new_range()].concat());
        if removed != insert {
            edits.push(Edit { range: place..place + removed.len(), insert });
        }
        place += removed.len();
    }
}
