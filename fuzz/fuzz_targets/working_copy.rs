//! Feeds random text to the code that reads Git's `HEAD` and `.git` files for the list of recent folders. Nothing may crash, and what
//! Git writes there must come back. No text may lead to another computer, except from a folder that is on the same one.

#![no_main]

#[path = "../../crates/ui/src/working_copy.rs"]
#[allow(dead_code, reason = "the tests of `ui` look at real folders")]
mod working_copy;

use libfuzzer_sys::fuzz_target;
use std::path::Path;
use working_copy::{branch_of, git_dir_of, named};

fuzz_target!(|text: &str| {
    let _ = (branch_of(text), git_dir_of(text));
    let name = text.lines().next().unwrap_or_default().trim();
    let branch = branch_of(&format!("ref: refs/heads/{name}\n"));
    assert!(branch == name || name == ".invalid" && branch.is_empty());
    assert_eq!(git_dir_of(&format!("gitdir: {name}\n")), Some(name));

    let is_slash = |sign: char| ['/', '\\'].contains(&sign);
    let leads_away = text.starts_with(is_slash) && text.chars().nth(1).is_some_and(is_slash);
    assert_eq!(named(Path::new("/project"), text).is_none(), leads_away);
    let share = Path::new(r"\\?\UNC\Server\share");
    assert!(named(share, &format!("//server/{text}")).is_some() && named(share, &format!("//other/{text}")).is_none());
});
