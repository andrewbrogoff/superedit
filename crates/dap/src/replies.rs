//! Reads what debug adapters send.
//!
//! An adapter is somebody else's program, so nothing it sends is trusted. An answer of the wrong shape is an error for the
//! user, never a crash, and a line that cannot exist means "no place".
//!
//! Adapters count lines from one, and superedit counts from zero. The protocol lets us ask for lines from zero, but debugpy,
//! js-debug and lldb-dap all ignore that. So we ask for one, and [`to_adapter`] and its opposite here do the change.

use crate::failed;
use protocol::{Failure, Frame, Variable};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

/// One message from an adapter.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Message {
    /// The answer to one of our requests.
    Response {
        /// The number of our request.
        request_seq: i64,
        /// Whether it worked.
        success: bool,
        /// Why it did not work, in short.
        message: Option<String>,
        /// What we asked for, or more about what went wrong.
        #[serde(default)]
        body: Value,
    },
    /// Something that happened in the program or the adapter.
    Event {
        /// What happened, such as `stopped`.
        event: String,
        /// More about it.
        #[serde(default)]
        body: Value,
    },
    /// Something the adapter wants from us.
    Request {
        /// The number to answer to.
        seq: i64,
        /// What it wants.
        command: String,
        /// More about it.
        #[serde(default)]
        arguments: Value,
    },
}

/// Where the adapter put a breakpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "RawBreakpoint")]
pub struct Breakpoint {
    /// The adapter's number for it. Later news about the breakpoint uses it.
    pub id: Option<i64>,
    /// The line it is on, or `None` if it has no place yet.
    pub line: Option<u32>,
}

#[derive(Deserialize)]
struct RawBreakpoint {
    id: Option<i64>,
    verified: bool,
    line: Option<i64>,
}

impl From<RawBreakpoint> for Breakpoint {
    fn from(raw: RawBreakpoint) -> Self {
        // An unverified breakpoint may repeat the line we asked for, but the program would not stop there.
        Self { id: raw.id, line: raw.line.filter(|_| raw.verified).and_then(from_adapter) }
    }
}

/// Turns our line number into an adapter's.
pub fn to_adapter(line: u32) -> u64 {
    u64::from(line) + 1
}

/// Turns an adapter's line number into ours. Adapters say 0 when they do not know the line.
fn from_adapter(line: i64) -> Option<u32> {
    u32::try_from(line.checked_sub(1)?).ok()
}

/// Reads the reason out of an answer that says no. The long form is in the body, if the adapter gave one.
pub fn refusal(message: Option<String>, body: &Value) -> Failure {
    let long = body["error"]["format"].as_str().map(String::from);
    failed(long.or(message).unwrap_or_else(|| "the debugger refused, without a reason".into()))
}

/// Reads the answer to `setBreakpoints`: one breakpoint for each line asked for, in the same order.
pub fn breakpoints(body: Value) -> Result<Vec<Breakpoint>, Failure> {
    #[derive(Deserialize)]
    struct Body {
        breakpoints: Vec<Breakpoint>,
    }
    Ok(read::<Body>(body)?.breakpoints)
}

/// Reads what lldb says when a command has set a breakpoint, such as `Breakpoint 3: where = …`. Returns its number.
/// Until version 20, there is a line with the command before that.
pub fn breakpoint_of_lldb(body: &Value) -> Option<i64> {
    let (number, _) =
        body["result"].as_str()?.lines().find_map(|line| line.strip_prefix("Breakpoint "))?.split_once(':')?;
    number.parse().ok()
}

/// Reads the answer to `stackTrace`.
pub fn frames(body: Value) -> Result<Vec<Frame>, Failure> {
    #[derive(Deserialize)]
    struct Body {
        #[serde(rename = "stackFrames")]
        frames: Vec<RawFrame>,
    }
    #[derive(Deserialize)]
    struct RawFrame {
        id: i64,
        name: String,
        line: i64,
        source: Option<Source>,
    }
    let frames = read::<Body>(body)?.frames.into_iter();
    Ok(frames.map(|raw| Frame { id: raw.id, name: raw.name, place: place(raw.source, raw.line) }).collect())
}

#[derive(Deserialize)]
struct Source {
    path: Option<String>,
    #[serde(rename = "sourceReference")]
    reference: Option<i64>,
}

fn place(source: Option<Source>, line: i64) -> Option<(String, u32)> {
    let source = source?;
    // Code that is in no file, such as Node's own or a library without sources, has a number here, and its path is only a label.
    if source.reference.is_some_and(|reference| reference != 0) {
        return None;
    }
    Some((source.path?, from_adapter(line)?))
}

/// Reads the answer to `scopes`. A scope is a group of variables, so it has no value of its own.
pub fn scopes(body: Value) -> Result<Vec<Variable>, Failure> {
    #[derive(Deserialize)]
    struct Body {
        scopes: Vec<Scope>,
    }
    #[derive(Deserialize)]
    struct Scope {
        name: String,
        #[serde(rename = "variablesReference")]
        reference: i64,
    }
    let scopes = read::<Body>(body)?.scopes.into_iter();
    Ok(scopes.map(|scope| Variable { name: scope.name, value: String::new(), reference: scope.reference }).collect())
}

/// Reads the answer to `evaluate`: the variable that holds it, and how many elements it has, if the adapter says so.
pub fn evaluated(body: Value, expression: &str) -> Result<(Variable, Option<u64>), Failure> {
    #[derive(Deserialize)]
    struct Body {
        result: String,
        #[serde(rename = "variablesReference")]
        reference: i64,
        #[serde(rename = "indexedVariables")]
        elements: Option<u64>,
    }
    let body = read::<Body>(body)?;
    Ok((Variable { name: expression.into(), value: body.result, reference: body.reference }, body.elements))
}

/// Whether lldb would take a part of a Rust tuple, as in `pair.0 + 1`, for a number of its own. It reads that as `pair; .0 + 1`, which
/// is 1, whatever is in the pair.
pub fn has_part_of_tuple(expression: &str) -> bool {
    let is_in_name = |sign: char| sign.is_alphanumeric() || sign == '_';
    let (mut code, mut quote, mut signs) = (String::new(), None, expression.chars());
    while let Some(sign) = signs.next() {
        match quote {
            Some(_) if sign == '\\' => drop(signs.next()),
            Some(end) if sign == end => quote = None,
            Some(_) => {}
            // In `1'000`, it begins no text.
            None if sign == '"' || sign == '\'' && !code.ends_with(is_in_name) => quote = Some(sign),
            None => code.push(sign),
        }
    }
    code.match_indices('.').any(|(at, _)| {
        let (before, after) = (code[..at].trim_end(), &code[at + 1..]);
        let word = before.rsplit(|sign| !is_in_name(sign)).next().unwrap_or_default();
        let is_value =
            word.starts_with(|sign: char| is_in_name(sign) && !sign.is_numeric()) || before.ends_with([')', ']']);
        is_value && after.starts_with(|sign: char| sign.is_ascii_digit())
    })
}

/// Reads the answer to `variables`. The number beside each variable is how many elements it has, if it is an array.
pub fn variables(body: Value) -> Result<Vec<(Variable, u64)>, Failure> {
    #[derive(Deserialize)]
    struct Body {
        variables: Vec<RawVariable>,
    }
    #[derive(Deserialize)]
    struct RawVariable {
        name: String,
        value: String,
        #[serde(rename = "variablesReference")]
        reference: i64,
        #[serde(rename = "indexedVariables")]
        elements: Option<u64>,
    }
    let variables = read::<Body>(body)?.variables.into_iter();
    Ok(variables
        .map(|raw| {
            (Variable { name: raw.name, value: raw.value, reference: raw.reference }, raw.elements.unwrap_or_default())
        })
        .collect())
}

fn read<T: DeserializeOwned>(body: Value) -> Result<T, Failure> {
    serde_json::from_value(body).map_err(|error| failed(format!("the debugger gave an answer we cannot read: {error}")))
}
