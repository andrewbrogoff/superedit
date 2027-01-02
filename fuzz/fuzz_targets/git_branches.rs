//! Feeds random text to the readers of Git's list of branches, of the moves between them, of the settings and of what a fetch has brought.
//! Whatever comes behind a whole record, that record is still read as it is.
#![no_main]

#[allow(dead_code, reason = "the changes in a log have a target of their own")]
#[path = "../../crates/git/src/records.rs"]
mod records;

use libfuzzer_sys::fuzz_target;
use records::{LOCAL, REMOTE, Settings, for_merging, last_used, listed_branches};

fuzz_target!(|input: &str| {
    listed_branches(input);
    // A name can be anything but the sign that ends it.
    let name = input.split('\0').next().unwrap();
    let record =
        |head, kind, leads_to| format!("{head}\0{kind}{name}\0{leads_to}\0{REMOTE}{name}\0{LOCAL}{name}\0/a\nb\0");
    let listing = [&*record("*", LOCAL, ""), &record("\n ", REMOTE, ""), &record("\n ", REMOTE, "x"), input].concat();
    let branches = listed_branches(&listing);
    let first = &branches[0];
    assert_eq!((first.name, first.is_remote, first.is_current, first.folder), (name, false, true, "/a\nb"));
    // The local one follows the remote one, so that is not listed beside it.
    assert!(!branches[1..].iter().any(|branch| branch.is_remote && branch.name == name));

    let used = last_used(input);
    assert!(used.values().all(|place| *place < used.len()));
    let moves = format!("checkout: moving from old to new\ncommit: {name}\n{input}");
    let used = last_used(&moves);
    assert_eq!((used["new"], used["old"]), (0, 1));

    // Only the last value counts, and it can have any sign in it but the one that ends it.
    let settings =
        format!("{input}\0branch.{name}.remote\nold\0branch.{name}.merge\n{name}\0branch.{name}.remote\n{name}\0");
    let (settings, is_plain) = (Settings::read(&settings), !name.contains('\n'));
    assert!(!is_plain || settings.followed(name) == Some((name, name)));

    let fetched = format!("{input}\n1a2b\t\tbranch '{name}' of here\n3c4d\tnot-for-merge\tbranch '{name}' of here");
    assert!(!is_plain || for_merging(&fetched).last() == Some("1a2b"));
});
