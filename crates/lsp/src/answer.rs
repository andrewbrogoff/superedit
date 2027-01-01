//! Turns a server's answer into the answer for the interface, and refuses it if any place in it does not exist.
//!
//! An edit at a place that does not exist would damage the user's text, so nothing from a server is passed on unchecked.
//! This module does no work of its own on files: the caller hands it the text of each file the answer names.

use crate::address::{HERE, to_path};
use crate::message::{self, CompletionItem, Completions, DocumentChange, Edit, Locations, TextDocument, WorkspaceEdit};
use protocol::{Base, Completion, Diagnostic, Failure, FileEdits, LanguageAsk, Location, Place, Response, TextEdit};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::BTreeMap;
use text::Point;
use unicode_ident::is_xid_continue;

/// The text of a file that an answer names.
pub struct Source {
    /// The file's path, as the interface knows it.
    pub path: String,
    /// The text itself.
    pub text: String,
    /// Which version of the file this text is.
    pub base: Base,
    /// The number that the server knows this text by, if the file is open.
    pub number: Option<i64>,
}

/// Why an answer is not passed on.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The question failed, but the server did nothing wrong.
    Failed(Failure),
    /// The server broke the protocol, so nothing else it says can be trusted. The text says how.
    Broken(String),
}

impl From<Failure> for Refusal {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

/// Reads the answer to the question `ask` about the place `at`. `find` gives the current text of a file, by its path.
pub fn read(
    ask: &LanguageAsk,
    at: &Place,
    answer: Value,
    find: &dyn Fn(&str) -> Result<Source, Failure>,
) -> Result<Response, Refusal> {
    match ask {
        LanguageAsk::Complete => completions(answer, at.point, &find(&at.path)?),
        LanguageAsk::Definition => locations(answer, find),
        LanguageAsk::RustTests => rust_tests(answer, &find(&at.path)?),
        LanguageAsk::Rename { .. } => rename(answer, find),
        LanguageAsk::Format { .. } => format(answer, &find(&at.path)?),
    }
}

/// Reads the problems that `tool` found in one file. They may be about an older text, so whoever shows them must check the places.
pub fn problems(found: Value, tool: &str) -> serde_json::Result<Vec<Diagnostic>> {
    let found: Vec<message::Diagnostic> = serde_json::from_value(found)?;
    let problem = |found: message::Diagnostic| Diagnostic {
        start: found.range.start.into(),
        end: found.range.end.into(),
        severity: found.severity(),
        code: found.code(),
        message: found.message,
        source: found.source.unwrap_or_else(|| tool.into()),
    };
    Ok(found.into_iter().map(problem).filter(|problem| problem.start <= problem.end).collect())
}

fn completions(answer: Value, caret: Point, source: &Source) -> Result<Response, Refusal> {
    let mut items = match parse(answer)? {
        None => vec![],
        Some(Completions::Plain(items) | Completions::Noted { items }) => items,
    };
    // TypeScript lists names that need an import, but leaves the import out. Choosing one would insert broken code.
    items.retain(|item| item.data.get("autoImport").is_none());
    items.sort_by(|a, b| order(a).cmp(order(b)));

    let word = Point { utf16: word_start(&source.text, caret), ..caret };
    let completions = items.into_iter().map(|item| completion(item, word, caret)).collect::<Result<Vec<_>, _>>()?;
    check_points(&source.text, completions.iter().flat_map(|completion| &completion.edits).flat_map(both_ends))?;
    Ok(Response::Completions(completions))
}

/// Servers put the best suggestion first by giving it the text that sorts first.
fn order(item: &CompletionItem) -> &str {
    item.sort_text.as_ref().unwrap_or(&item.label)
}

/// A server may leave out what to replace. Then it is the word before the caret.
fn completion(item: CompletionItem, word: Point, caret: Point) -> Result<Completion, Refusal> {
    let main = match item.text_edit {
        Some(edit) => text_edit(edit),
        None => TextEdit { start: word, end: caret, insert: item.insert_text.unwrap_or_else(|| item.label.clone()) },
    };
    // In an empty file, all of them are at the same place, and an import must come first.
    let edits = item.additional_text_edits.into_iter().map(text_edit).chain([main]).collect();
    Ok(Completion { label: item.label, detail: item.detail, edits: in_order(edits)? })
}

/// The column where the word that ends at the caret starts.
fn word_start(text: &str, caret: Point) -> u32 {
    let line = lines(text).nth(caret.line as usize).unwrap_or_default();
    let mut column = 0;
    let mut start = 0;
    for character in line.chars() {
        if column >= caret.utf16 {
            break;
        }
        column += character.len_utf16() as u32;
        // JavaScript has names such as `$form` and `#secret`, and its server does not say what to replace.
        if !(is_xid_continue(character) || "$#".contains(character)) {
            start = column;
        }
    }
    start
}

fn locations(answer: Value, find: &dyn Fn(&str) -> Result<Source, Failure>) -> Result<Response, Refusal> {
    let locations = match parse(answer)? {
        None => vec![],
        Some(Locations::One(location)) => vec![location],
        Some(Locations::Many(locations)) => locations,
    };
    let mut found = vec![];
    // Each place takes a look into its file, and nobody reads through more of them than this.
    for location in locations.into_iter().take(100) {
        // A server can point into something that is not a file, such as code it made up. There is nothing to open then.
        let Some(path) = to_path(&location.uri, HERE) else { continue };
        let source = find(&path)?;
        let (start, end) = (location.range.start.into(), location.range.end.into());
        check_order(start, end)?;
        check_points(&source.text, [start, end])?;
        found.push(Location { path: source.path, start, end });
    }
    Ok(Response::Locations(found))
}

/// Only exact tests belong here. A module, a doc test and a build have no exact libtest name.
fn rust_tests(answer: Value, source: &Source) -> Result<Response, Refusal> {
    let mut tests = Vec::new();
    for item in parse::<Vec<Value>>(answer)?.unwrap_or_default() {
        let args = &item["args"];
        let location = &item["location"];
        if item["kind"] != "cargo"
            || args["cargoArgs"][0] != "test"
            || args["cargoArgs"][1] != "--package"
            || args["executableArgs"][1] != "--exact"
            || location["targetUri"].as_str().and_then(|uri| to_path(uri, HERE)).as_deref() != Some(&source.path)
        {
            continue;
        }
        let cargo = &args["cargoArgs"];
        let string = |value: &Value| {
            value.as_str().map(str::to_owned).ok_or_else(|| failed("rust-analyzer gave no test name.".into()))
        };
        // A dependency with the same name makes rust-analyzer give the package ID.
        let package = string(&cargo[2])?;
        let package = protocol::cargo_package(&package).unwrap_or(&package);
        let (target, first_option) = match cargo[3].as_str() {
            Some("--lib") => ("lib".into(), 4),
            Some(kind @ ("--bin" | "--test" | "--example")) => (format!("{} {}", &kind[2..], string(&cargo[4])?), 5),
            _ => continue,
        };
        let Some(range) = parse::<message::Range>(location["targetSelectionRange"].clone())? else { continue };
        let at = range.start.into();
        let name = string(&args["executableArgs"][0])?;
        let mut features = Vec::new();
        let mut extra = cargo.as_array().unwrap().iter().skip(first_option);
        while let Some(arg) = extra.next() {
            if arg == "--" {
                break;
            }
            if arg == "--features" {
                let value = extra
                    .next()
                    .and_then(Value::as_str)
                    .ok_or_else(|| failed("rust-analyzer gave no Cargo feature.".into()))?;
                features.push(value.to_owned());
            } else if let Some(value) = arg.as_str().and_then(|s| s.strip_prefix("--features=")) {
                features.push(value.to_owned());
            }
        }
        tests.push(protocol::RustTest { features, group: format!("{package} · {target}"), name, at });
    }
    check_points(&source.text, tests.iter().map(|test| test.at))?;
    tests.sort_by_key(|test| test.at);
    tests.dedup();
    Ok(Response::RustTests(tests))
}

fn rename(answer: Value, find: &dyn Fn(&str) -> Result<Source, Failure>) -> Result<Response, Refusal> {
    let answer: WorkspaceEdit = parse(answer)?.unwrap_or_default();
    let mut edits_by_document: BTreeMap<_, Vec<Edit>> =
        answer.changes.into_iter().map(|(address, edits)| ((address, None), edits)).collect();
    for change in answer.document_changes {
        match change {
            DocumentChange::Edits { text_document: TextDocument { uri, version }, edits } => {
                edits_by_document.entry((uri, version)).or_default().extend(edits);
            }
            DocumentChange::File { kind } => {
                return Err(failed(format!("This rename would also {kind} a file, which superedit does not do.")));
            }
        }
    }

    let mut files: BTreeMap<String, FileEdits> = BTreeMap::new();
    for ((address, version), edits) in edits_by_document {
        let path = to_path(&address, HERE).ok_or_else(|| failed(format!("This rename would change {address}.")))?;
        let source = find(&path)?;
        if version.is_some() && version != source.number {
            return Err(Failure::Stale.into());
        }
        let edits = in_order(edits.into_iter().map(text_edit).collect())?;
        check_points(&source.text, edits.iter().flat_map(both_ends))?;
        let file = FileEdits { path: source.path, base: source.base, edits };
        if let Some(twice) = files.insert(file.path.clone(), file) {
            return Err(Refusal::Broken(format!("it listed {} twice", twice.path)));
        }
    }
    if files.values().all(|file| file.edits.is_empty()) {
        return Err(failed("There is nothing to rename here.".into()));
    }
    Ok(Response::Rename { files: files.into_values().collect(), warning: None })
}

fn format(answer: Value, source: &Source) -> Result<Response, Refusal> {
    let edits: Vec<Edit> = parse(answer)?.unwrap_or_default();
    let mut edits = in_order(edits.into_iter().map(text_edit).collect())?;
    check_points(&source.text, edits.iter().flat_map(both_ends))?;
    // clangd takes the CR of a CRLF for a part of the line. An end behind it means the end of the line, so the CR stays, and the one in
    // the new text would be a second line ending.
    let mut lines = lines(&source.text).enumerate();
    for same_line in edits.chunk_by_mut(|above, below| above.end.line == below.end.line) {
        let number = same_line[0].end.line as usize;
        let (_, line) = lines.find(|(index, _)| *index == number).expect("it was checked");
        let length = line.encode_utf16().count();
        for edit in same_line.iter_mut().filter(|edit| edit.end.utf16 as usize > length && edit.insert.ends_with('\r'))
        {
            edit.insert.pop();
        }
    }
    Ok(Response::Edits(edits))
}

fn failed(reason: String) -> Refusal {
    Refusal::Failed(Failure::Failed(reason))
}

/// Reads an answer. Servers answer `null` when they found nothing.
fn parse<T: DeserializeOwned>(answer: Value) -> Result<Option<T>, Refusal> {
    serde_json::from_value(answer).map_err(|error| Refusal::Broken(unreadable(&error)))
}

/// What to say about a server whose message has the wrong form.
pub(crate) fn unreadable(error: &serde_json::Error) -> String {
    format!("it sent a message we cannot read: {error}")
}

fn text_edit(edit: Edit) -> TextEdit {
    TextEdit { start: edit.range.start.into(), end: edit.range.end.into(), insert: edit.new_text }
}

fn both_ends(edit: &TextEdit) -> [Point; 2] {
    [edit.start, edit.end]
}

/// Sorts edits from top to bottom, and refuses them if two touch the same text.
fn in_order(mut edits: Vec<TextEdit>) -> Result<Vec<TextEdit>, Refusal> {
    edits.sort_by_key(both_ends);
    for edit in &edits {
        check_order(edit.start, edit.end)?;
    }
    match edits.is_sorted_by(|above, below| above.end <= below.start) {
        true => Ok(edits),
        false => Err(Refusal::Broken("it sent two edits of the same text".into())),
    }
}

fn check_order(start: Point, end: Point) -> Result<(), Refusal> {
    match start <= end {
        true => Ok(()),
        false => Err(Refusal::Broken("it sent a range that ends before it starts".into())),
    }
}

/// Refuses points that are not in the text.
///
/// The server need not be broken. It may have read a file before that changed on disk,
/// and clangd answers from an index that can be older than the text of an open file.
fn check_points(text: &str, points: impl IntoIterator<Item = Point>) -> Result<(), Failure> {
    if all_exist(text, points.into_iter().collect()) { Ok(()) } else { Err(Failure::Stale) }
}

/// Whether every point is a place in the text: its line exists, and it is not in the middle of a character.
///
/// A column past the end of its line is fine. The protocol says it means the end.
/// This goes through the text once however many points there are, because answers can have many thousands.
fn all_exist(text: &str, mut points: Vec<Point>) -> bool {
    points.sort_unstable();
    let mut lines = lines(text).enumerate();
    points.chunk_by(|a, b| a.line == b.line).all(|same_line| {
        let Some((_, line)) = lines.find(|(number, _)| *number == same_line[0].line as usize) else { return false };
        let middles = middles_of_characters(line);
        same_line.iter().all(|point| middles.binary_search(&point.utf16).is_err())
    })
}

/// The columns that are inside a character. Characters such as emoji take two columns.
fn middles_of_characters(line: &str) -> Vec<u32> {
    let mut middles = vec![];
    let mut column = 0;
    for character in line.chars() {
        if character.len_utf16() == 2 {
            middles.push(column + 1);
        }
        column += character.len_utf16() as u32;
    }
    middles
}

/// Splits text into lines the way the protocol does: after `\n`, `\r\n` or `\r`.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        let Some(end) = text.find(['\n', '\r']) else { return rest.take() };
        let ending = if text[end..].starts_with("\r\n") { 2 } else { 1 };
        rest = Some(&text[end + ending..]);
        Some(&text[..end])
    })
}
