//! Which files "go to file" finds in a repository: those that Git would list. The others are faint in the tree. Git itself says which these
//! are.

use crate::end;
use crate::git::Home;
use crate::support::{Interface, names_in, text_of};
use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use protocol::{Request, Response};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub const TESTS: [(&str, fn()); 3] = [
    ("the_files_that_git_would_list_are_found", same_as_git),
    ("other_copies_of_the_repository_are_left_out_and_submodules_are_not", copies_and_submodules),
    ("rules_count_for_the_tree_without_a_repository_too", without_repository),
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
        // In an ignored folder, Git ignores everything. The tree knows that by itself.
        let ignored_by_git = ignored_by_git(&home, &folder);
        for part in FOLDERS.iter().filter(|part| folder.join(part).is_dir()) {
            if !ignored_by_git.contains(part.trim_end_matches('/')) {
                let mut names = names_in(&folder.join(part));
                names.retain(|name| name == ".git" || ignored_by_git.contains(&format!("{part}{name}")));
                let found = ignored(&mut interface.borrow_mut(), &folder.join(part));
                prop_assert_eq!(found.into_iter().collect::<Vec<_>>(), names, "in {}", part);
            }
        }
        Ok(())
    };
    TestRunner::new(config).run(&(files, all_rules), check).unwrap();
    end(child, interface.into_inner());
}

fn ignored(interface: &mut Interface, folder: &Path) -> BTreeSet<String> {
    match interface.ask(Request::Ignored { path: text_of(folder) }) {
        Ok(Response::Ignored(names)) => names,
        other => panic!("{other:?}"),
    }
}

/// All files and folders that Git ignores, by their paths from the repository on.
fn ignored_by_git(home: &Home, repository: &Path) -> BTreeSet<String> {
    let folders = FOLDERS.iter().filter(|folder| repository.join(folder).is_dir());
    let paths = folders.flat_map(|folder| {
        let names = names_in(&repository.join(folder)).into_iter().filter(|name| name != ".git");
        names.map(move |name| format!("{folder}{name}"))
    });
    let paths: Vec<_> = paths.collect();
    let mut arguments = vec!["-c", "core.quotePath=false", "check-ignore", "--"];
    arguments.extend(paths.iter().map(String::as_str));
    home.output(repository, &arguments).lines().map(String::from).collect()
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

fn without_repository() {
    let home = Home::new("rules", "");
    let (folder, other) = (home.0.join("project"), home.0.join("other"));
    for folder in [&folder, &other] {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join(".gitignore"), "*.log\n/parts\n").unwrap();
        ["a.log", "kept"].iter().for_each(|name| fs::write(folder.join(name), "").unwrap());
    }
    ["parts", "src/parts"].iter().for_each(|name| fs::create_dir_all(folder.join(name)).unwrap());
    let (child, mut interface) = home.backend();
    assert_eq!(ignored(&mut interface, &folder), BTreeSet::from(["a.log", "parts"].map(String::from)));
    // Other systems do not allow such a name.
    #[cfg(target_os = "linux")]
    {
        let name: &std::ffi::OsStr = std::os::unix::ffi::OsStrExt::from_bytes(b"caf\xe9.log");
        fs::write(folder.join(name), "").unwrap();
        assert!(ignored(&mut interface, &folder).contains("caf\u{fffd}.log"));
    }
    assert!(interface.ask(Request::Ignored { path: text_of(&folder.join("missing")) }).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&other, folder.join("link")).unwrap();
        assert_eq!(ignored(&mut interface, &folder.join("link")), BTreeSet::from(["a.log".to_string()]));
    }
    // So many rules would use up the memory. Then nothing is ignored.
    fs::write(folder.join(".gitignore"), "*.log\n".repeat(100_000)).unwrap();
    assert!(ignored(&mut interface, &folder).is_empty());
    end(child, interface);
}
