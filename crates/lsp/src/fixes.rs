//! What a language server can do about a problem, such as adding an import that is missing.
//!
//! The protocol calls it a code action. That can be anything, also a command that the server runs or a new file. Only changes of text
//! get through here, and they pass the same checks as a rename. The server may send them with the list, because it is not told that
//! they could be asked for later. So the user never chooses something that turns out to be impossible.

use crate::address::{HERE, from_path, to_path};
use crate::answer::{Refusal, Source, file_edits, lines, parse};
use crate::message::{CodeAction, Diagnostic, Edit};
use protocol::{Failure, Fix, FixKind};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use text::Point;

/// Nobody reads through more of them, and each is checked against the whole text.
const MOST: usize = 100;

/// How many characters of a title are kept. No list has room for more.
const LONGEST_TITLE: usize = 200;

/// Reads the answer. One that cannot be used is left out, because the others are still good.
pub(crate) fn read(answer: Value, find: &dyn Fn(&str) -> Result<Source, Failure>) -> Result<Vec<Fix>, Refusal> {
    let answer = parse::<Vec<Value>>(answer)?.unwrap_or_default();
    // An older kind of answer is a plain command, and has no edit either.
    let actions = answer.into_iter().filter_map(|action| CodeAction::deserialize(action).ok());
    let mut actions: Vec<_> = actions.filter_map(|action| Some((kind(&action)?, action))).collect();
    actions.sort_by_key(|(kind, _)| *kind);
    let fix = |(kind, action): (FixKind, CodeAction)| {
        let files = file_edits(action.edit?, "fix", find).ok()?;
        if files.iter().all(|file| file.edits.is_empty()) {
            return None;
        }
        let title = action.title.replace(char::is_control, " ");
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LONGEST_TITLE).collect();
        Some(Fix { title, kind, files })
    };
    let mut fixes: Vec<Fix> = vec![];
    for fix in actions.into_iter().take(MOST).filter_map(fix) {
        if !fixes.contains(&fix) {
            fixes.push(fix);
        }
    }
    Ok(fixes)
}

/// Where an action belongs in the list, or `None` if it does not belong there.
fn kind(action: &CodeAction) -> Option<FixKind> {
    // What the server cannot do now, and what is not only a change of text.
    if !action.disabled.is_null() || !action.command.is_null() {
        return None;
    }
    // A kind can have parts, such as `refactor.extract`.
    match action.kind.split('.').next() {
        Some("source") => None, // This is about the whole file, such as sorting all imports, and nobody has asked for it.
        Some("quickfix") if action.is_preferred => Some(FixKind::Preferred),
        Some("quickfix") => Some(FixKind::Quick),
        _ => Some(FixKind::Other),
    }
}

/// The problems of a file that a caret is in or beside, in the server's own words. Some servers look up in there what they can do.
pub(crate) fn problems_at(caret: Point, found: &Value) -> Vec<Value> {
    let touches = |problem: &&Value| range(problem).is_some_and(|(start, end)| start <= caret && caret <= end);
    found.as_array().into_iter().flatten().filter(touches).cloned().collect()
}

fn range(problem: &Value) -> Option<(Point, Point)> {
    let Diagnostic { range, .. } = Diagnostic::deserialize(problem).ok()?;
    Some((range.start.into(), range.end.into()))
}

/// Leaves out of ZLS's answer what is about other problems than these. It names what it can do about all problems of the file, wherever the
/// caret is, and does not say which is for which. Each time a value is not used, the fix has the same title.
pub(crate) fn keep_those_about(problems: &[Value], text: &str, answer: &mut Value) {
    let Some(actions) = answer.as_array_mut() else { return };
    let places: Vec<_> = problems.iter().filter_map(range).collect();
    let is_about = |edit: &Edit| {
        let (from, to): (Point, Point) = (edit.range.start.into(), edit.range.end.into());
        places.iter().any(|&(start, end)| {
            let covers = from <= start && end <= to;
            // `var` in front of a name that never changes. To remove a parameter also takes the blanks up to the next one.
            let is_in_front = !edit.new_text.is_empty()
                && to.line == start.line
                && to < start
                && between(text, to, start).trim().is_empty();
            // A new line behind the definition, or at the start of the function.
            covers
                || is_in_front
                || end <= from && edit.new_text.contains(&format!("_ = {};", between(text, start, end)))
        })
    };
    let edits = |action: &Value| {
        let action = CodeAction::deserialize(action).ok().filter(|action| action.kind == "quickfix");
        action.and_then(|action| action.edit).map(|edit| edit.changes.into_values().flatten().collect::<Vec<_>>())
    };
    actions.retain(|action| edits(action).is_none_or(|edits| edits.iter().any(is_about)));
    // A later function can have a problem with the same name, so the nearest one counts.
    let place = |edit: &Edit| Point::from(edit.range.start);
    actions.sort_by_cached_key(|action| edits(action).and_then(|edits| edits.iter().map(place).min()));
    let mut seen = HashSet::new();
    actions.retain(|action| seen.insert(action["title"].as_str().map(str::to_owned)));
}

/// Leaves out of TypeScript's answer what is about the whole file, such as adding all imports that are missing. It is a fix by its kind, but
/// unlike the others it names no problem that it solves.
pub(crate) fn keep_those_for_a_problem(answer: &mut Value) {
    if let Some(actions) = answer.as_array_mut() {
        actions.retain(|action| action["diagnostics"].as_array().is_some_and(|solved| !solved.is_empty()));
    }
}

/// Leaves out of rust-analyzer's answer the fixes of rustc that may not fit. They have no version, and are about the text that was saved
/// when rustc looked at it. `saved` is that text, if it is known. Returns whether some may come back once rustc has seen this text.
pub(crate) fn keep_those_that_fit(address: &str, text: &str, saved: Option<&str>, answer: &mut Value) -> bool {
    let Some(actions) = answer.as_array_mut() else { return false };
    let mut is_too_early = false;
    actions.retain(|action| {
        let Some(files) = action["edit"]["changes"].as_object() else { return true };
        let is_ours =
            |file: &String| to_path(file, HERE).and_then(|path| from_path(&path, HERE)).as_deref() == Some(address);
        let fits = saved == Some(text);
        let is_ours = files.keys().all(is_ours);
        is_too_early |= is_ours && !fits;
        is_ours && fits
    });
    is_too_early
}

/// A part of a line.
fn between(text: &str, start: Point, end: Point) -> String {
    let line = lines(text).nth(start.line as usize).unwrap_or_default();
    let units = line.encode_utf16().skip(start.utf16 as usize).take(end.utf16.saturating_sub(start.utf16) as usize);
    char::decode_utf16(units).map(|character| character.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}
