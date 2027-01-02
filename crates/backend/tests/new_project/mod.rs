//! Making a new project: what is in it works with the real tools, nothing that was there before is touched, and a Git that is missing or
//! hangs costs only the repository.

use crate::git::Home;
use crate::support::{Interface, names_in, text_of};
use crate::{end, start};
use protocol::{Failure, ProjectKind, Request, Response};
use std::fs;
use std::path::Path;
use std::process::Command;

pub const TESTS: &[(&str, fn())] = &[
    ("the_program_and_the_test_of_each_new_project_run", each_kind),
    ("a_new_project_replaces_nothing_and_stays_in_its_folder", in_the_way),
    ("nothing_around_a_new_project_changes_its_repository", inside_a_repository),
    ("a_project_without_git_has_its_files_all_the_same", no_git),
    ("every_project_name_gives_a_package_that_cargo_takes", package_names),
];

#[cfg(unix)]
pub const ONLY_ON_UNIX: &[(&str, fn())] = &[
    ("a_file_that_cannot_be_written_is_named", unwritable),
    ("a_git_hook_that_hangs_on_a_new_project_can_be_stopped", hanging_hook),
];

const WHOLE: Result<Response, Failure> = Ok(Response::ProjectCreated { without_repository: None });

fn request(path: &Path, kind: ProjectKind, parent: bool, repository: bool) -> Request {
    Request::CreateProject { path: text_of(path), kind, parent, repository }
}

/// Runs a tool in the project and returns all that it prints.
fn run(folder: &Path, command: &[&str]) -> String {
    let output = Command::new(command[0]).args(&command[1..]).current_dir(folder).output().unwrap();
    let said = String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned();
    assert!(output.status.success(), "{command:?}: {said}");
    said
}

fn each_kind() {
    // All of it is inside superedit's own repository, whose workspace would take in the Rust project.
    let home = Home::new("new-projects", "");
    fs::write(home.0.join("pytest.ini"), "[pytest]\naddopts = --this-is-not-of-the-project\n").unwrap();
    let (child, mut interface) = home.backend();
    let python = if cfg!(windows) { "python" } else { "python3" };
    let kinds: [(_, &[&str], &[&[&str]]); 4] = [
        (ProjectKind::Empty, &[], &[]),
        (
            ProjectKind::Python,
            &[".gitignore", "main.py", "pyproject.toml", "test_main.py"],
            &[&[python, "main.py"], &[python, "-m", "pytest"]],
        ),
        (
            ProjectKind::JavaScript,
            &[".gitignore", "greeting.js", "greeting.test.js", "jsconfig.json", "main.js", "package.json"],
            &[&["node", "main.js"], &["node", "--test"]],
        ),
        (
            ProjectKind::Rust,
            &[".gitignore", "Cargo.toml", "src"],
            &[&["cargo", "run", "--offline"], &["cargo", "test", "--offline"]],
        ),
    ];
    for (kind, files, commands) in kinds {
        let folder = home.0.join(format!("Größe 1 {kind:?}"));
        // No folder is open, and nobody has said that they trust one.
        assert_eq!(interface.ask(request(&folder, kind, false, true)), WHOLE);
        let mut names = names_in(&folder);
        names.retain(|name| name != ".git");
        names.sort();
        assert_eq!(names, files);
        assert_eq!(home.output(&folder, &["branch", "--show-current"]), "main\n");
        assert!(kind.main_file().is_none_or(|file| folder.join(file).is_file()));
        for (command, wanted) in commands.iter().zip(["Hello, world!", "1 passed"]) {
            let said = run(&folder, command);
            // Node says it in its own words, and with a sign that depends on the terminal.
            assert!(said.contains(wanted) || said.contains("pass 1"), "{said}");
        }
        // Git leaves out all that the tools have made.
        let untracked = home.output(&folder, &["status", "--porcelain", "--untracked-files=all"]);
        assert_eq!(untracked.lines().count(), files.len() + usize::from(kind == ProjectKind::Rust), "{untracked}");
        if kind == ProjectKind::Python {
            // Tests in a folder of their own find the program too, also without `-m`, which `-P` is like.
            fs::create_dir(folder.join("tests")).unwrap();
            fs::rename(folder.join("test_main.py"), folder.join("tests/test_main.py")).unwrap();
            run(&folder, &[python, "-P", "-m", "pytest"]);
        }
    }
    end(child, interface);
}

fn in_the_way() {
    let home = Home::new("new-project-in-the-way", "");
    let (child, mut interface) = home.backend();
    fs::write(home.0.join("file"), "mine").unwrap();
    fs::create_dir(home.0.join("folder")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("nowhere", home.0.join("link")).unwrap();
    let before = names_in(&home.0);
    let refused = |interface: &mut Interface, path: &Path, parent| {
        let answer = interface.ask(request(path, ProjectKind::Python, parent, true));
        assert!(matches!(&answer, Err(Failure::Failed(why)) if !why.is_empty()), "{}: {answer:?}", path.display());
    };
    for name in ["file", "folder", "folder/..", "missing/project", "a\0b", if cfg!(unix) { "link" } else { "con" }] {
        refused(&mut interface, &home.0.join(name), false);
    }
    // At most one folder around it is made.
    refused(&mut interface, &home.0.join("missing/too/project"), true);
    refused(&mut interface, &home.0.join("file/project"), true);
    assert_eq!(names_in(&home.0), before);
    assert_eq!(names_in(&home.0.join("folder")), [""; 0]);
    assert_eq!(fs::read(home.0.join("file")).unwrap(), b"mine");

    for name in ["Projects/one", "Projects/two"] {
        assert_eq!(interface.ask(request(&home.0.join(name), ProjectKind::Empty, true, false)), WHOLE);
        assert_eq!(names_in(&home.0.join(name)), [""; 0]);
    }
    end(child, interface);
}

fn inside_a_repository() {
    let home = Home::new("new-project-inside", "");
    let around = home.repository("around");
    let template = around.join("template");
    fs::create_dir(&template).unwrap();
    fs::write(template.join("planted"), "").unwrap();
    home.git(&around, &["config", "init.defaultBranch", "planted"]);
    home.git(&around, &["config", "init.templateDir", &text_of(&template)]);
    let (child, mut interface) = home.backend();
    let folder = around.join("project");
    assert_eq!(interface.ask(request(&folder, ProjectKind::Rust, false, true)), WHOLE);
    assert_eq!(home.output(&folder, &["branch", "--show-current"]), "main\n");
    assert!(!folder.join(".git/planted").exists());
    end(child, interface);
}

fn no_git() {
    let home = Home::new("new-project-no-git", "");
    let (child, mut interface) = start(home.command().env("PATH", "/nowhere"));
    let folder = home.0.join("project");
    let answer = interface.ask(request(&folder, ProjectKind::Python, false, true));
    let Ok(Response::ProjectCreated { without_repository: Some(Failure::Unsupported(why)) }) = &answer else {
        panic!("{answer:?}")
    };
    assert!(why.contains("git-scm.com"), "{why}");
    assert!(folder.join(".gitignore").is_file());
    end(child, interface);
}

/// Cargo itself says which names it takes, for those that are most likely to be wrong.
fn package_names() {
    let home = Home::new("new-project-packages", "");
    let (child, mut interface) = home.backend();
    // The system of Windows allows no such path.
    let long = "n".repeat(if cfg!(windows) { 40 } else { 250 });
    for (name, package) in [
        ("build", "project-build"),
        ("Deps", "project-Deps"),
        ("1st", "project-1st"),
        ("-", "project--"),
        ("日本", "project---"),
        ("a b.c", "a-b-c"),
        ("test", "test"),
        ("fn", "fn"),
        ("_", "project-_"),
        (&long, &long[..long.len().min(64)]),
    ] {
        let folder = home.0.join(name);
        assert_eq!(interface.ask(request(&folder, ProjectKind::Rust, false, false)), WHOLE);
        let manifest = fs::read_to_string(folder.join("Cargo.toml")).unwrap();
        assert!(manifest.contains(&format!("name = \"{package}\"\n")), "{name}: {manifest}");
        run(&folder, &["cargo", "check", "--offline", "--tests"]);
    }
    end(child, interface);
}

#[cfg(unix)]
fn unwritable() {
    let home = Home::new("new-project-unwritable", "");
    // Each folder that this backend makes can only be read.
    let mut command = Command::new("sh");
    command.args(["-c", "umask 333; exec \"$0\" --backend"]).arg(std::env::current_exe().unwrap());
    let (child, mut interface) = start(home.isolate(&mut command));
    let folder = home.0.join("project");
    let answer = interface.ask(request(&folder, ProjectKind::Python, false, true));
    let wanted = format!("{}: Permission denied", text_of(&folder.join("main.py")));
    assert!(matches!(&answer, Err(Failure::Failed(why)) if why.starts_with(&wanted)), "{answer:?}");
    assert!(folder.is_dir());
    end(child, interface);
}

/// The user's own template puts hooks into each new repository, and one of them runs while Git makes it.
#[cfg(unix)]
fn hanging_hook() {
    use protocol::Event;
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new("new-project-hook", "[init]\n    templateDir = ~/template\n");
    let hook = home.0.join("template/hooks/reference-transaction");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\ntouch ~/started\nsleep 60\n").unwrap();
    fs::set_permissions(&hook, PermissionsExt::from_mode(0o755)).unwrap();
    let (child, mut interface) = home.backend();
    let folder = home.0.join("project");
    // It is too early, and must not reach the project that comes later.
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    let project = interface.request(request(&folder, ProjectKind::JavaScript, false, true));
    interface.wait_for(|event| matches!(event, Event::GroupStarted { .. }));
    let begin = std::time::Instant::now();
    while !home.0.join("started").exists() {
        assert!(begin.elapsed() < crate::support::PATIENCE, "the hook did not start");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!interface.is_answered(project));
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    let answer = interface.answer(project);
    let Ok(Response::ProjectCreated { without_repository: Some(Failure::Failed(why)) }) = &answer else {
        panic!("{answer:?}")
    };
    assert_eq!(why, "Git was stopped");
    interface.wait_for(|event| matches!(event, Event::GroupEnded { .. }));
    assert!(folder.join("package.json").is_file());
    end(child, interface);
}
