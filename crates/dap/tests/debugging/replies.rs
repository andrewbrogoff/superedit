//! The adapters' messages, turned into our types.

use dap::replies::{self, Breakpoint};
use proptest::prelude::*;
use protocol::Failure;
use serde_json::json;

proptest! {
    /// Any line survives the way to the adapter and back. What no file can have, such as line 0 of an adapter, is no place.
    #[test]
    fn lines_are_shifted_by_one_both_ways(line in any::<u32>(), nonsense in prop_oneof![i64::MIN..1, 1 << 33..i64::MAX]) {
        let place = |line: serde_json::Value, reference: i64| {
            let source = json!({ "path": "/a", "sourceReference": reference });
            let frame = json!({ "id": 1, "name": "f", "line": line, "source": source });
            replies::frames(json!({ "stackFrames": [frame] })).unwrap().remove(0).place
        };
        prop_assert_eq!(place(json!(replies::to_adapter(line)), 0), Some(("/a".into(), line)));
        prop_assert_eq!(place(json!(nonsense), 0), None);
        prop_assert_eq!(place(json!(1), 5), None, "the debugger has this code itself, in no file");
    }
}

#[test]
fn a_breakpoint_that_is_not_verified_has_no_place() {
    let body = json!({ "breakpoints": [
        { "id": 4, "verified": true, "line": 9 }, { "verified": false, "line": 9 }, { "id": 5, "verified": true },
    ]});
    let expected = [(Some(4), Some(8)), (None, None), (Some(5), None)].map(|(id, line)| Breakpoint { id, line });
    assert_eq!(replies::breakpoints(body).unwrap(), expected);
}

#[test]
fn the_longest_reason_for_a_refusal_is_shown() {
    let long = json!({ "error": { "format": "'/no/program' does not exist" } });
    let reason = |text: &str| Failure::Failed(text.into());
    assert_eq!(replies::refusal(Some("cancelled".into()), &long), reason("'/no/program' does not exist"));
    assert_eq!(replies::refusal(Some("notStopped".into()), &json!(null)), reason("notStopped"));
    assert_eq!(replies::refusal(None, &json!({})), reason("the debugger refused, without a reason"));
}

#[test]
fn only_a_part_of_a_tuple_is_taken_for_one() {
    for expression in [
        "pair.0",
        "self.pair.1 + 1",
        "(pair).0",
        "pairs[2].0",
        "1 + pair_2.0",
        "pair .0",
        "f('\"', pair.0)",
        "f(\"\\\"\", pair.0)",
        "1'000 + pair.0",
    ] {
        assert!(replies::has_part_of_tuple(expression), "{expression}");
    }
    for expression in [
        "",
        ".",
        "1.5",
        "2 * 1.5",
        ".5",
        "pair.__0",
        "pair.first",
        "a + .5",
        "0x1.8p1",
        "pair.",
        "f(\"v.1\")",
        "f(\"\\\"v.1\")",
        "f(\"v.1",
        "'v.1'",
    ] {
        assert!(!replies::has_part_of_tuple(expression), "{expression}");
    }
}
