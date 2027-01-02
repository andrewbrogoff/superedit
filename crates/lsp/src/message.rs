//! The parts of the Language Server Protocol that we read, as small structs.
//!
//! Servers send much more than this. Everything we do not use is ignored, so a server may add to it freely.
//! What we send is written as plain JSON where it is sent.

use protocol::Severity;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use text::Point;

/// Any message from a server. Which fields are set tells the kind:
/// a request has `id` and `method`, a notice only `method`, and an answer to us only `id`.
#[derive(Deserialize)]
pub(crate) struct Message {
    pub id: Option<Value>,
    pub method: Option<String>,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub result: Value,
    pub error: Option<ServerError>,
}

/// Why a server did not do what we asked.
#[derive(Deserialize)]
pub(crate) struct ServerError {
    pub code: i64,
    pub message: String,
}

impl ServerError {
    /// Whether the server understood the question and has a reason not to do this.
    pub fn is_refusal(&self) -> bool {
        self.code == -32803
    }

    /// Whether the project changed while the server was working on the answer.
    pub fn is_content_modified(&self) -> bool {
        self.code == -32801
    }
}

/// A place in a file. The protocol's "character" is our `utf16`.
#[derive(Clone, Copy, Deserialize)]
pub(crate) struct Position {
    line: u32,
    character: u32,
}

impl From<Position> for Point {
    fn from(position: Position) -> Self {
        Self { line: position.line, utf16: position.character }
    }
}

/// Writes a point the way servers read it.
pub(crate) fn position(point: Point) -> Value {
    json!({ "line": point.line, "character": point.utf16 })
}

#[derive(Clone, Copy, Deserialize)]
pub(crate) struct Range {
    pub start: Position,
    pub end: Position,
}

/// Text in some file.
#[derive(Deserialize)]
pub(crate) struct Location {
    pub uri: String,
    pub range: Range,
}

/// Servers send one location, or a list.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Locations {
    One(Location),
    Many(Vec<Location>),
}

/// What a server says about a name.
#[derive(Deserialize)]
pub(crate) struct Hover {
    pub contents: Contents,
}

/// Today's servers send one text. Before that, the protocol had a list too.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Contents {
    One(Content),
    Many(Vec<Content>),
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Content {
    /// Code, in the older way. Only the name of the language tells it from the next one.
    Code {
        #[serde(rename = "language")]
        _language: String,
        value: String,
    },
    Text {
        /// Missing in the older way, which is always Markdown.
        kind: Option<String>,
        value: String,
    },
    Plain(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Edit {
    pub range: Range,
    pub new_text: String,
}

/// Servers send a plain list, or a list with a note on whether it is complete.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Completions {
    Plain(Vec<CompletionItem>),
    Noted { items: Vec<CompletionItem> },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompletionItem {
    pub label: String,
    pub detail: Option<String>,
    pub sort_text: Option<String>,
    pub insert_text: Option<String>,
    pub text_edit: Option<Edit>,
    #[serde(default)]
    pub additional_text_edits: Vec<Edit>,
    /// The server's own notes.
    #[serde(default)]
    pub data: Value,
}

/// The edits of a rename. Servers use one of the two lists.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct WorkspaceEdit {
    /// The edits of each file, by its address.
    pub changes: BTreeMap<String, Vec<Edit>>,
    pub document_changes: Vec<DocumentChange>,
}

/// Something that a server can do at a place. What is not here makes no difference for us.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodeAction {
    pub title: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub is_preferred: bool,
    /// Why it cannot be done now.
    #[serde(default)]
    pub disabled: Value,
    pub edit: Option<WorkspaceEdit>,
    /// What the server wants to run after the edit.
    #[serde(default)]
    pub command: Value,
}

/// Edits to one file, or an order to create, rename or delete one.
#[derive(Deserialize)]
#[serde(untagged)]
#[serde(rename_all_fields = "camelCase")]
pub(crate) enum DocumentChange {
    Edits { text_document: TextDocument, edits: Vec<Edit> },
    File { kind: String },
}

#[derive(Deserialize)]
pub(crate) struct TextDocument {
    pub uri: String,
    /// Which text the edits are for. Servers leave it out for files that are not open.
    pub version: Option<i64>,
}

/// A notice with all the problems of one file.
#[derive(Deserialize)]
pub(crate) struct PublishedDiagnostics {
    pub uri: String,
    /// Which text they are about. ZLS does not say it.
    pub version: Option<i64>,
    /// See [`crate::answer::problems`].
    pub diagnostics: Value,
}

/// The answer when we ask for the problems of one file.
#[derive(Deserialize)]
pub(crate) struct DiagnosticReport {
    /// See [`crate::answer::problems`].
    pub items: Value,
}

#[derive(Deserialize)]
pub(crate) struct Diagnostic {
    pub range: Range,
    severity: Option<u8>,
    pub message: String,
    pub source: Option<String>,
    /// The name of the rule, which is a text or a number.
    #[serde(default)]
    code: Value,
}

impl Diagnostic {
    pub fn code(&self) -> Option<String> {
        match &self.code {
            Value::String(name) => Some(name.clone()).filter(|name| !name.is_empty()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        }
    }

    /// Reads the protocol's number for how bad the problem is.
    pub fn severity(&self) -> Severity {
        match self.severity {
            // No `mod` line names the file, so the compiler never sees it. rust-analyzer calls that a hint, and the list leaves hints out.
            _ if self.code == "unlinked-file" => Severity::Warning,
            Some(2) => Severity::Warning,
            Some(3) => Severity::Info,
            Some(4) => Severity::Hint,
            _ => Severity::Error,
        }
    }
}

/// How a long task is going. `kind` is `begin`, `report` or `end`.
#[derive(Deserialize)]
pub(crate) struct Progress {
    pub value: ProgressValue,
}

#[derive(Deserialize)]
pub(crate) struct ProgressValue {
    pub kind: String,
    pub message: Option<String>,
}

/// rust-analyzer's own notice about its state.
#[derive(Deserialize)]
pub(crate) struct ServerStatus {
    /// Nothing is being loaded.
    pub quiescent: bool,
    /// `ok`, `warning` or `error`.
    pub health: String,
    pub message: Option<String>,
}
