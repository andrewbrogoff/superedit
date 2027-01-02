//! Feeds random answers to the reader of debug adapter messages.
//! Every line it accepts must be the adapter's line minus one, and nothing may be lost, added or swapped.

#![no_main]

use dap::replies::{self, Message};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

fuzz_target!(|bytes: &[u8]| {
    let Ok(message) = serde_json::from_slice(bytes) else { return };
    let body = match message {
        Message::Response { message, body, .. } => {
            replies::refusal(message, &body);
            body
        }
        Message::Event { body, .. } => body,
        Message::Request { arguments, .. } => arguments,
    };
    replies::breakpoint_of_lldb(&body);
    if let Ok((variable, _)) = replies::evaluated(body.clone(), "a") {
        assert!(!body.is_object() || body["result"] == variable.value);
        replies::has_part_of_tuple(&variable.value);
    }
    if let Ok(frames) = replies::frames(body.clone()) {
        check(&body, "stackFrames", frames.iter().map(|frame| frame.place.as_ref().map(|place| place.1)));
    }
    if let Ok(breakpoints) = replies::breakpoints(body.clone()) {
        check(&body, "breakpoints", breakpoints.iter().map(|breakpoint| breakpoint.line));
    }
    if let Ok(scopes) = replies::scopes(body.clone()) {
        check(&body, "scopes", scopes.iter().map(|_| None));
    }
    if let Ok(variables) = replies::variables(body.clone()) {
        check(&body, "variables", variables.iter().map(|_| None));
    }
});

/// Looks only at objects. The reader also accepts a list of an object's values, which no adapter sends and which does no harm.
fn check(body: &Value, name: &str, lines: impl ExactSizeIterator<Item = Option<u32>>) {
    if !body.is_object() {
        return;
    }
    let sent = body[name].as_array().unwrap();
    assert_eq!(sent.len(), lines.len());
    for (sent, line) in sent.iter().zip(lines).filter(|(sent, _)| sent.is_object()) {
        assert!(line.is_none_or(|line| sent["line"] == replies::to_adapter(line)));
    }
}
