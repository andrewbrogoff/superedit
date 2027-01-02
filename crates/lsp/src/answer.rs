//! Turns a server's answer into the answer for the interface, and refuses it if any place in it does not exist.
//!
//! An edit at a place that does not exist would damage the user's text, so nothing from a server is passed on unchecked.
//! This module does no work of its own on files: the caller hands it the text of each file the answer names.

use crate::address::{HERE, to_path};
use crate::fixes;
use crate::message::{self, CompletionItem, Completions, Content, Contents, DocumentChange, Edit, Hover};
use crate::message::{Locations, TextDocument, WorkspaceEdit};
use protocol::{Base, Completion, Diagnostic, Failure, FileEdits, FileMatches, LanguageAsk, Location};
use protocol::{MOST_FOUND_BYTES, MOST_FOUND_LINES, Place, Response, TextEdit};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::BTreeMap;
use text::{Match, Point};
use unicode_ident::is_xid_continue;

/// More bytes of a documentation are not passed on. Nobody reads that much in a small window.
const MOST_DOCUMENTATION: usize = 64 * 1024;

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
    /// Whether the text starts with a byte order mark that the server does not count.
    pub has_mark: bool,
}

/// Why uses in a file are not shown if it is not what the server has read.
pub const CHANGED: &str = "changed in the meantime";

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
        LanguageAsk::Uses => uses(answer, find),
        LanguageAsk::RustTests => rust_tests(answer, &find(&at.path)?),
        LanguageAsk::Rename { .. } => rename(answer, find),
        LanguageAsk::Format { .. } => format(answer, &find(&at.path)?),
        LanguageAsk::Hover => documentation(answer),
        LanguageAsk::Fixes { .. } => Ok(Response::Fixes(fixes::read(answer, find)?)),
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

/// A file that cannot be shown is left out, because the others are still worth reading.
fn uses(answer: Value, find: &dyn Fn(&str) -> Result<Source, Failure>) -> Result<Response, Refusal> {
    let mut places: BTreeMap<_, Vec<(Point, Point)>> = BTreeMap::new();
    for message::Location { uri, range } in parse::<Vec<_>>(answer)?.unwrap_or_default() {
        let (start, end) = (range.start.into(), range.end.into());
        check_order(start, end)?;
        if let Some(path) = to_path(&uri, HERE) {
            places.entry(path).or_default().push((start, end));
        }
    }
    let (mut files, mut left_out, mut more) = (Vec::new(), BTreeMap::<_, u32>::new(), false);
    let (mut count, mut size) = (0, 0);
    for (path, mut places) in places {
        let lines = find(&path).and_then(|source| {
            let points = places.iter_mut().flat_map(|(start, end)| [start, end]);
            let moved = points.filter(|point| source.has_mark && point.line == 0);
            moved.for_each(|point| point.utf16 = point.utf16.saturating_add(1));
            Ok((source.path, used_lines(&source.text, places)?))
        });
        match lines {
            Ok((path, mut lines)) => {
                size += path.len();
                let fits = |line: &&Match| {
                    count += 1;
                    size += line.text.len();
                    count <= MOST_FOUND_LINES && size <= MOST_FOUND_BYTES
                };
                let fitting = lines.iter().take_while(fits).count();
                more = fitting < lines.len();
                lines.truncate(fitting);
                if !lines.is_empty() {
                    files.push(FileMatches { path, lines });
                }
            }
            Err(failure) => {
                let reason = match failure {
                    Failure::Stale => CHANGED,
                    Failure::TooLarge => "larger than 8 MiB",
                    _ => "could not be read",
                };
                *left_out.entry(reason).or_default() += 1;
            }
        }
        if more {
            break;
        }
    }
    let left_out = left_out.into_iter().map(|(reason, count)| (reason.into(), count)).collect();
    Ok(Response::Uses { files, left_out, more, warning: None })
}

/// The lines with these places, each with the first place in it.
fn used_lines(text: &str, mut places: Vec<(Point, Point)>) -> Result<Vec<Match>, Failure> {
    check_points(text, places.iter().flat_map(|(start, end)| [*start, *end]))?;
    places.sort_unstable();
    places.dedup_by_key(|(start, _)| start.line);
    let mut lines = lines(text).enumerate();
    let places = places.into_iter().map(|(start, end)| {
        let (_, line) = lines.find(|(number, _)| *number == start.line as usize).expect("it was checked");
        let end = if end.line == start.line { byte(line, end.utf16) } else { line.len() };
        Match::new(start.line, line, byte(line, start.utf16)..end)
    });
    Ok(places.collect())
}

/// Where a column is in its line. One behind the end is the end.
fn byte(line: &str, utf16: u32) -> usize {
    let mut column = 0;
    let is_there = |character: char| {
        column += character.len_utf16() as u32;
        column > utf16
    };
    line.find(is_there).unwrap_or(line.len())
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
    let files = file_edits(parse(answer)?.unwrap_or_default(), "rename", find)?;
    if files.iter().all(|file| file.edits.is_empty()) {
        return Err(failed("There is nothing to rename here.".into()));
    }
    Ok(Response::Rename { files, warning: None })
}

/// The edits of a rename or a fix, file by file. `what` is its name for the user.
pub(crate) fn file_edits(
    answer: WorkspaceEdit,
    what: &str,
    find: &dyn Fn(&str) -> Result<Source, Failure>,
) -> Result<Vec<FileEdits>, Refusal> {
    let mut edits_by_document: BTreeMap<_, Vec<Edit>> =
        answer.changes.into_iter().map(|(address, edits)| ((address, None), edits)).collect();
    for change in answer.document_changes {
        match change {
            DocumentChange::Edits { text_document: TextDocument { uri, version }, edits } => {
                edits_by_document.entry((uri, version)).or_default().extend(edits);
            }
            DocumentChange::File { kind } => {
                return Err(failed(format!("This {what} would also {kind} a file, which superedit does not do.")));
            }
        }
    }

    let mut files: BTreeMap<String, FileEdits> = BTreeMap::new();
    for ((address, version), edits) in edits_by_document {
        let path = to_path(&address, HERE).ok_or_else(|| failed(format!("This {what} would change {address}.")))?;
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
    Ok(files.into_values().collect())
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

fn documentation(answer: Value) -> Result<Response, Refusal> {
    let contents = match parse(answer)? {
        None => vec![],
        Some(Hover { contents: Contents::One(content) }) => vec![content],
        Some(Hover { contents: Contents::Many(contents) }) => contents,
    };
    let text = |content| match content {
        Content::Code { value, .. } => value,
        Content::Text { kind, value } if kind.as_deref() == Some("plaintext") => value,
        Content::Text { value, .. } | Content::Plain(value) => without_markup(&value),
    };
    let texts: Vec<_> = contents.into_iter().map(text).collect();
    // The first line can be code that is indented.
    let mut text = texts.join("\n\n").trim_end().trim_start_matches('\n').to_owned();
    if text.len() > MOST_DOCUMENTATION {
        text.truncate(text.floor_char_boundary(MOST_DOCUMENTATION));
        text.push_str("\n… cut off");
    }
    Ok(Response::Documentation(text))
}

/// Takes out what only a program needs that draws Markdown. The lines around code and those of `---` become empty lines, and `&lt;` and
/// `\*` the signs that they stand for. Code stays letter for letter. Marks such as `**` stay too, because they do not disturb.
fn without_markup(markdown: &str) -> String {
    let mut lines = vec![];
    let mut fence = None; // The signs that began the code.
    // A closing run of backticks may still come on the next line of this paragraph.
    let mut paragraph = Vec::new();
    // Each item's depth and indentation within its quote. The quote marker can move from line to line.
    let mut lists: Vec<(usize, usize)> = Vec::new();
    let mut quote_depth = 0;
    let mut input = markdown.lines().peekable();
    while let Some(line) = input.next() {
        let mut text = line.trim_matches([' ', '\t']);
        let mut in_list = text;
        let mut indent = indentation(line, 0);
        let (mut quotes, mut margin) = (0, 0);
        let (mut depth, mut is_code);
        let mut check_rule = true;
        let separate = loop {
            let keep = in_list.is_empty();
            let offset = indent - margin;
            let limit = (quotes, if keep { usize::MAX } else { offset });
            depth = lists.partition_point(|&item| item <= limit);
            let start = match lists[..depth].last() {
                Some(&(level, column)) if level == quotes => column,
                _ => 0,
            };
            is_code = offset >= start + 4;
            let left_item = lists.get(depth).is_some_and(|&(level, _)| level == quotes);
            if left_item {
                fence = None;
            }
            // A quote takes its own > and at most one column after it. Inside fenced code any extra > is literal.
            if !is_code
                && let Some(rest) = in_list.strip_prefix('>')
                && (fence.is_none() || quotes < quote_depth)
            {
                // A quote outside the previous list item starts a new block even at the same depth.
                if quotes == quote_depth || left_item {
                    finish_paragraph(&mut paragraph, &mut lines);
                    fence = None;
                    lists.truncate(depth);
                }
                let after = indent + 1;
                indent = indentation(rest, after);
                margin = indent.min(after + 1);
                text = rest.trim_start_matches([' ', '\t']);
                in_list = text;
                check_rule = true;
                quotes += 1;
                continue;
            }
            // A paragraph can continue without repeating all the quote marks, but a fence cannot.
            if quotes < quote_depth {
                fence = None;
            }
            if fence.is_some() || is_code {
                break false;
            }
            let interrupts = !paragraph.is_empty() && depth == lists.len() && quotes == quote_depth;
            if check_rule && is_divider(in_list, interrupts) {
                break true;
            }
            let width = in_list.find([' ', '\t']).unwrap_or(in_list.len());
            let (marker, rest) = in_list.split_at(width);
            if !is_list_marker(marker, interrupts) || interrupts && rest.is_empty() {
                break false;
            }
            lists.truncate(depth);
            finish_paragraph(&mut paragraph, &mut lines);
            let end = indent + width;
            if rest.is_empty() {
                // A blank line ends an item that has no text yet.
                if input.peek().is_some_and(|next| {
                    let mut rest = next.trim_start_matches([' ', '\t']);
                    for _ in 0..quotes {
                        rest = rest.strip_prefix('>').unwrap_or("").trim_start_matches([' ', '\t']);
                    }
                    !rest.is_empty()
                }) {
                    lists.push((quotes, end + 1 - margin));
                    depth = lists.len();
                }
                break true;
            }
            indent = indentation(rest, end);
            // A fifth space after the marker starts indented code within the item.
            let column = if indent > end + 4 { end + 1 } else { indent };
            lists.push((quotes, column - margin));
            in_list = rest.trim_start_matches([' ', '\t']);
            // Removing another identical marker cannot turn the rest into a rule. Avoid scanning it all again.
            check_rule = !in_list.starts_with(marker);
        };
        let sign = if in_list.starts_with('~') { '~' } else { '`' };
        let signs = &in_list[..in_list.len() - in_list.trim_start_matches(sign).len()];
        let is_empty = match fence {
            Some(start) if !is_code && text.starts_with(start) && signs == text => {
                fence = None;
                true
            }
            // Indentation alone cannot interrupt an existing paragraph.
            _ if is_code && !paragraph.is_empty() => text.is_empty(),
            _ if fence.is_some() || is_code => {
                quote_depth = quotes;
                lists.truncate(depth);
                lines.push(line.to_owned());
                continue;
            }
            // Code within a line can stand between three signs too.
            _ if signs.len() >= 3 && (sign == '~' || !in_list[signs.len()..].contains(sign)) => {
                fence = Some(signs);
                true
            }
            _ => text.is_empty() || text.len() >= 3 && text.trim_start_matches('-').is_empty(),
        };
        let standalone = !is_code && (separate || is_heading(in_list));
        if paragraph.is_empty() || is_empty || standalone {
            quote_depth = quotes;
            lists.truncate(depth);
        }
        if is_empty {
            finish_paragraph(&mut paragraph, &mut lines);
            if lines.last().is_some_and(|last| !last.is_empty()) {
                lines.push(String::new());
            }
        } else if standalone {
            finish_paragraph(&mut paragraph, &mut lines);
            paragraph.push(line);
            finish_paragraph(&mut paragraph, &mut lines);
        } else {
            paragraph.push(line);
        }
    }
    finish_paragraph(&mut paragraph, &mut lines);
    lines.join("\n")
}

fn indentation(line: &str, mut column: usize) -> usize {
    for byte in line.bytes() {
        match byte {
            b' ' => column += 1,
            b'\t' => column += 4 - column % 4,
            _ => break,
        }
    }
    column
}

fn is_heading(text: &str) -> bool {
    let rest = text.trim_start_matches('#');
    (1..=6).contains(&(text.len() - rest.len())) && (rest.is_empty() || rest.starts_with([' ', '\t']))
}

/// An underline ends a heading. A rule can also stand on its own and have spaces between its signs.
fn is_divider(text: &str, paragraph: bool) -> bool {
    if paragraph && (text.trim_start_matches('=').is_empty() || text.trim_start_matches('-').is_empty()) {
        return true;
    }
    let Some(sign @ ('-' | '*' | '_')) = text.chars().next() else { return false };
    let mut marks = text.chars().filter(|c| !matches!(c, ' ' | '\t'));
    marks.clone().nth(2).is_some() && marks.all(|c| c == sign)
}

/// Only a list starting at one can interrupt a paragraph. A sibling of an existing item can have any number.
fn is_list_marker(marker: &str, interrupts: bool) -> bool {
    matches!(marker, "-" | "*" | "+")
        || marker.strip_suffix(['.', ')']).is_some_and(|number| {
            (1..=9).contains(&number.len())
                && number.bytes().all(|byte| byte.is_ascii_digit())
                && (!interrupts || number.trim_start_matches('0') == "1")
        })
}

/// Remember the last run of each width so unmatched backticks never require rescanning the paragraph.
fn finish_paragraph(paragraph: &mut Vec<&str>, lines: &mut Vec<String>) {
    use std::cmp::Reverse;
    let mut last = BTreeMap::new();
    for (number, &line) in paragraph.iter().enumerate() {
        let mut rest = line;
        while let Some(start) = rest.find('`') {
            let run = &rest[start..];
            rest = run.trim_start_matches('`');
            last.insert(run.len() - rest.len(), (number, Reverse(rest.len())));
        }
    }
    let mut code = "";
    for (number, line) in paragraph.drain(..).enumerate() {
        let closes = |width, remaining| last.get(&width) > Some(&(number, Reverse(remaining)));
        lines.push(without_escapes(line, &mut code, closes));
    }
}

/// Stop at the next label so unfinished links cannot make each other scan the same address repeatedly.
fn destination(line: &str) -> Option<usize> {
    let mut depth = 0;
    let mut chars = line.char_indices();
    while let Some((at, sign)) = chars.next() {
        match sign {
            '[' => return None,
            '\\' => {
                chars.next();
            }
            '(' => depth += 1,
            ')' if depth == 1 => return Some(at),
            ')' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Puts the signs that are meant into a line of Markdown, except in code. TypeScript also says in which file each name is, which is left out.
fn without_escapes<'a>(mut line: &'a str, code: &mut &'a str, closes: impl Fn(usize, usize) -> bool) -> String {
    const NAMES: [(&str, &str); 6] =
        [("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&"), ("&nbsp;", " "), ("<code>", ""), ("</code>", "")];
    let mut result = String::new();
    let mut brackets = Vec::new(); // A label can itself contain brackets, as in string[].
    while let Some(start) = line.find(['`', '\\', '&', '<', '[', ']']) {
        result.push_str(&line[..start]);
        line = &line[start..];
        let signs = &line[..line.len() - line.trim_start_matches('`').len()];
        let named = NAMES.iter().find(|(name, _)| line.starts_with(name));
        let (length, meant) = if !signs.is_empty() {
            if code.is_empty() && closes(signs.len(), line.len() - signs.len()) {
                *code = signs;
            } else if *code == signs {
                *code = "";
            }
            (signs.len(), signs)
        } else if let Some((name, sign)) = named.filter(|_| code.is_empty()) {
            (name.len(), *sign)
        } else if code.is_empty()
            && line.starts_with(']')
            && let Some(name) = brackets.pop()
            && line.starts_with("](file:")
        {
            // Links cannot nest. Even an unfinished address is searched only once, up to the next opening bracket.
            brackets.clear();
            if let Some(end) = destination(line) {
                result.remove(name);
                (end + 1, "")
            } else {
                (1, "]")
            }
        } else if code.is_empty()
            && line[1..].starts_with(|next: char| next.is_ascii_punctuation())
            && line.starts_with('\\')
        {
            (2, &line[1..2])
        } else {
            if code.is_empty() && line.starts_with('[') {
                brackets.push(result.len());
            }
            (1, &line[..1])
        };
        result.push_str(meant);
        line = &line[length..];
    }
    result + if code.is_empty() { line.trim_end() } else { line }
}

fn failed(reason: String) -> Refusal {
    Refusal::Failed(Failure::Failed(reason))
}

/// Reads an answer. Servers answer `null` when they found nothing.
pub(crate) fn parse<T: DeserializeOwned>(answer: Value) -> Result<Option<T>, Refusal> {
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
pub(crate) fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        let Some(end) = text.find(['\n', '\r']) else { return rest.take() };
        let ending = if text[end..].starts_with("\r\n") { 2 } else { 1 };
        rest = Some(&text[end + ending..]);
        Some(&text[..end])
    })
}

/// Only a line comment before the first token can change how TypeScript checks this file.
/// When two disagree, the last one wins.
pub fn check_javascript(text: &str) -> Option<bool> {
    let mut check = None;
    let ends = ['\r', '\n', '\u{2028}', '\u{2029}'];
    let mut rest = text.trim_start_matches('\u{feff}');
    if rest.starts_with("#!") {
        rest = rest.split_once(ends)?.1;
    }
    loop {
        // TypeScript counts these two as white space as well.
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || ['\u{feff}', '\u{200b}'].contains(&c));
        if let Some(block) = rest.strip_prefix("/*") {
            let Some((_, after)) = block.split_once("*/") else { break };
            rest = after;
            continue;
        }
        let Some(line) = rest.strip_prefix("//") else { break };
        let (comment, after) = line.split_once(ends).unwrap_or((line, ""));
        rest = after;
        let comment = comment.strip_prefix('/').unwrap_or(comment).trim_start_matches([' ', '\t']);
        let Some(name) = comment.strip_prefix('@') else { continue };
        let name = name.split(|c: char| !c.is_ascii_alphabetic() && c != '-').next().unwrap();
        if name.eq_ignore_ascii_case("ts-check") {
            check = Some(true);
        } else if name.eq_ignore_ascii_case("ts-nocheck") {
            check = Some(false);
        }
    }
    check
}
