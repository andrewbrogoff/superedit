//! Which files "go to file" finds in a repository: those that Git would list. Git itself says which these are.

mod source;

use crate::end;
use crate::git::Home;
use crate::support::text_of;
use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub const TESTS: [(&str, fn()); 3] = [
    ("an_agent_reads_only_saved_source_in_the_same_working_copy", source::read),
    ("the_files_that_git_would_list_are_found", same_as_git),
    ("other_copies_of_the_repository_are_left_out_and_submodules_are_not", copies_and_submodules),
];

const FOLDERS: [&str; 6] = ["", "a/", "a/b/", "b/", "build/", "a/build/"];
const NAMES: [&str; 7] = ["x", "b.log", "x.tmp", ".hidden", "ä b", "note", ".ignore"];
const RULES: [&str; 22] = [
    "x", "/x", "b/", "b", "*.log", "!b.log", "build/", "!build/", "a/b", "/a/b/x", "**/x.tmp", "a/**", "x.tm[p]", "*",
    "!*/", "!x", ".hidden", "# x", "", "\\!x", "b.log  ", "!/a/",
];

/// The lines of each file with rules.
type Rules = BTreeMap<&'static str, Vec<&'static str>>;

/// Writes random files and rules at any depth, and compares.
fn same_as_git() {
    let home = Home::new("ignored", "");
    // Git gets the settings of the tests in another way.
    fs::write(home.0.join(".gitconfig"), "[core]\n    excludesFile = ~/ignored\n").unwrap();
    let (child, interface) = home.backend();
    let files =
        prop::collection::btree_set((prop::sample::select(&FOLDERS[..]), prop::sample::select(&NAMES[..])), 1..20);
    let rules = prop::collection::vec(prop::sample::select(&RULES[..]), 1..5);
    let places = prop::sample::select(&[".gitignore", "a/.gitignore", "a/b/.gitignore", ".git/info/exclude"][..]);
    let all_rules = prop::collection::btree_map(places, rules, 0..4);
    let config = ProptestConfig { cases: 150, failure_persistence: None, ..ProptestConfig::default() };
    let interface = RefCell::new(interface);
    let check = |(files, rules): (BTreeSet<(&str, &str)>, Rules)| {
        let folder = home.0.join("project");
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        home.git(&folder, &["init", "--quiet"]);
        let files = files.into_iter().map(|(folder, name)| (format!("{folder}{name}"), String::new()));
        for (name, text) in files.chain(rules.into_iter().map(|(name, rules)| (name.into(), rules.join("\n")))) {
            let path = folder.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        // Also if only a part of the repository is opened. In a folder that is ignored itself, Git lists nothing.
        for part in ["", "a"].map(|part| folder.join(part)).iter().filter(|part| part.is_dir()) {
            if *part == folder || home.output(&folder, &["check-ignore", "a"]).is_empty() {
                prop_assert_eq!(
                    interface.borrow_mut().list(part),
                    (listed_by_git(&home, part), false),
                    "{}",
                    part.display()
                );
            }
        }
        Ok(())
    };
    TestRunner::new(config).run(&(files, all_rules), check).unwrap();
    end(child, interface.into_inner());
}

fn listed_by_git(home: &Home, folder: &Path) -> Vec<String> {
    let listed = home.output(folder, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"]);
    let mut listed: Vec<_> = listed.split_terminator('\0').map(String::from).collect();
    listed.sort();
    listed
}

fn copies_and_submodules() {
    let home = Home::new("copies", "");
    let library = home.repository("library");
    let project = home.repository("project");
    let run = |folder: &Path, arguments: &str| home.git(folder, &arguments.split(' ').collect::<Vec<_>>());
    home.git(&project, &["submodule", "--quiet", "add", &text_of(&library), "worktrees/lib"]);
    fs::write(project.join(".gitignore"), "agents\n").unwrap();
    run(&project, "add .");
    run(&project, "commit --quiet --message=second");
    for copy in ["agents/one", "two"] {
        run(&project, &format!("worktree add --quiet --detach {copy}"));
        run(&project.join(copy), "submodule --quiet update --init");
    }
    let files = [".gitignore", ".gitmodules", "file", "worktrees/lib/file"].map(String::from).to_vec();
    let (child, mut interface) = home.backend();
    for folder in ["", "agents/one", "two"] {
        assert_eq!(interface.list(&project.join(folder)), (files.clone(), false), "{folder}");
    }
    end(child, interface);
}
