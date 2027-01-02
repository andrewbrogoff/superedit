//! Making a new project: what is in it works with the real tools, nothing that was there before is touched, and a Git that is missing or
//! hangs costs only the repository. In the same way, a Python or pip that fails costs only the environment or pytest.

use crate::git::Home;
use crate::support::{Interface, names_in, text_of};
use crate::{end, start};
use protocol::{Event, Failure, NewEnvironment, ProjectKind, Request, Response};
use std::fs;
use std::path::Path;
use std::process::Command;

pub const TESTS: &[(&str, fn())] = &[
    ("the_program_and_the_test_of_each_new_project_run", each_kind),
    ("a_new_project_replaces_nothing_and_stays_in_its_folder", in_the_way),
    ("nothing_around_a_new_project_changes_its_repository", inside_a_repository),
    ("a_project_without_git_has_its_files_all_the_same", no_git),
    ("every_project_name_gives_a_package_that_cargo_takes", package_names),
    ("a_new_environment_has_pytest_and_runs_nothing_from_elsewhere", environment),
    ("without_pytest_the_new_environment_is_whole_all_the_same", no_pytest),
    ("a_missing_python_is_explained", no_python),
];

#[cfg(unix)]
pub const ONLY_ON_UNIX: &[(&str, fn())] = &[
    ("a_file_that_cannot_be_written_is_named", unwritable),
    ("a_git_hook_that_hangs_on_a_new_project_can_be_stopped", hanging_hook),
    ("an_environment_that_fails_or_is_stopped_leaves_nothing_behind", broken_pythons),
    ("half_an_environment_never_counts_as_one", killed_meanwhile),
];

const WHOLE: Result<Response, Failure> =
    Ok(Response::ProjectCreated { without_repository: None, without_environment: None, without_pytest: None });

fn request(path: &Path, kind: ProjectKind, parent: bool, repository: bool) -> Request {
    Request::CreateProject { path: text_of(path), kind, parent, repository, environment: NewEnvironment::No }
}

/// Without a repository.
fn python_request(path: &Path, environment: NewEnvironment) -> Request {
    let (path, kind) = (text_of(path), ProjectKind::Python);
    Request::CreateProject { path, kind, parent: false, repository: false, environment }
}

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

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
    let kinds: [(_, &[&str], &[&[&str]]); 4] = [
        (ProjectKind::Empty, &[], &[]),
        (
            ProjectKind::Python,
            &[".gitignore", "main.py", "pyproject.toml", "test_main.py"],
            &[&[PYTHON, "main.py"], &[PYTHON, "-m", "pytest"]],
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
            run(&folder, &[PYTHON, "-P", "-m", "pytest"]);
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
    let Ok(Response::ProjectCreated { without_repository: Some(Failure::Unsupported(why)), .. }) = &answer else {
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
    let environment = NewEnvironment::WithPytest;
    let (path, kind) = (text_of(&folder), ProjectKind::JavaScript);
    let project = Request::CreateProject { path, kind, parent: false, repository: true, environment };
    let project = interface.request(project);
    interface.wait_for(|event| matches!(event, Event::GroupStarted { .. }));
    wait_for(&home.0.join("started"));
    assert!(!interface.is_answered(project));
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    let answer = interface.answer(project);
    let Ok(Response::ProjectCreated {
        without_repository: Some(Failure::Failed(git)),
        without_environment: Some(Failure::Failed(python)),
        without_pytest: None,
    }) = &answer
    else {
        panic!("{answer:?}")
    };
    // Stop is for all that is still to come.
    assert!(git == "Git was stopped" && python.starts_with("It was stopped. "), "{answer:?}");
    assert!(!folder.join(".venv").exists());
    interface.wait_for(|event| matches!(event, Event::GroupEnded { .. }));
    assert!(folder.join("package.json").is_file());
    end(child, interface);
}

/// Where the programs of an environment are.
const PROGRAMS: &str = if cfg!(windows) { ".venv/Scripts" } else { ".venv/bin" };

fn has_pytest(folder: &Path) -> bool {
    let program = folder.join(PROGRAMS).join(PYTHON);
    Command::new(program).args(["-c", "import pytest"]).output().unwrap().status.success()
}

/// What superedit says about the Python of a folder.
fn used_python(home: &Home, folder: &Path) -> Result<String, String> {
    let (child, mut interface) = start(home.command().env_remove("VIRTUAL_ENV"));
    interface.open(folder, true);
    let answer = interface.ask(Request::Environment { language: "Python".into() });
    end(child, interface);
    let Ok(Response::Environment { used, .. }) = answer else { panic!("{answer:?}") };
    used
}

/// Writes a package with one module and nothing else, as pip installs it.
fn package(folder: &Path, name: &str, more_about: &str, extra: &str) {
    const WRITE: &str = "
import sys, zipfile
folder, name, more, extra = sys.argv[1:]
about = f'{name}-99.0.dist-info/'
with zipfile.ZipFile(f'{folder}/{name}-99.0-py3-none-any.whl', 'w') as wheel:
    wheel.writestr(f'{name}.py', 'print(\"the package of the test\")')
    wheel.writestr(about + 'METADATA', f'Metadata-Version: 2.1\\nName: {name}\\nVersion: 99.0\\n{more}')
    wheel.writestr(about + 'WHEEL', 'Wheel-Version: 1.0\\nRoot-Is-Purelib: true\\nTag: py3-none-any\\n')
    wheel.writestr(about + 'RECORD', '')
    if extra: wheel.writestr(extra, '')
";
    run(folder, &[PYTHON, "-c", WRITE, &text_of(folder), name, more_about, extra]);
}

fn environment() {
    let home = Home::new("new-environment", "");
    // Each of these would count without `-I`.
    let planted = home.0.join("planted");
    fs::create_dir(&planted).unwrap();
    for name in ["venv", "ensurepip", "pip", "sitecustomize"] {
        fs::write(planted.join(name).with_extension("py"), "raise SystemExit('this was planted')").unwrap();
    }
    package(&home.0, "pytest", "", "");
    let mut command = home.command();
    command.current_dir(&planted).env("PYTHONPATH", &planted);
    // The user's own settings for pip count, but none that leads to another environment.
    let other = home.0.join("other");
    command.env("PIP_NO_INDEX", "1").env("PIP_FIND_LINKS", &home.0).env("PIP_PREFIX", &other);
    let (child, mut interface) = start(&mut command);
    for (name, wanted) in [("Größe 1", NewEnvironment::WithPytest), ("empty", NewEnvironment::Empty)] {
        let folder = home.0.join(name);
        assert_eq!(interface.ask(python_request(&folder, wanted)), WHOLE);
        assert!(interface.news.contains(&Event::MakingEnvironment));
        let has = wanted == NewEnvironment::WithPytest;
        assert!(interface.news.contains(&Event::AddingPytest) == has && has_pytest(&folder) == has, "{name}");
        interface.news.clear();
        run(&folder, &[&text_of(&folder.join(PROGRAMS).join(PYTHON)), "-m", "pip", "--version"]);
        assert_eq!(used_python(&home, &folder), Ok(".venv".into()));
    }
    assert!(!other.exists());
    end(child, interface);
}

/// Writes a package that is not built yet, and that says so when it is.
fn source_of_pytest(folder: &Path) {
    const WRITE: &str = "
import io, sys, tarfile
files = {
    'pyproject.toml': '[build-system]\\nrequires = []\\nbuild-backend = \"own\"\\nbackend-path = [\".\"]\\n',
    'own.py': 'raise SystemExit(\"its own code ran\")',
    'PKG-INFO': 'Metadata-Version: 2.1\\nName: pytest\\nVersion: 99.0\\n',
}
with tarfile.open(f'{sys.argv[1]}/pytest-99.0.tar.gz', 'w:gz') as source:
    for name, text in files.items():
        about = tarfile.TarInfo(f'pytest-99.0/{name}')
        about.size = len(text)
        source.addfile(about, io.BytesIO(text.encode()))
";
    fs::create_dir(folder).unwrap();
    run(folder, &[PYTHON, "-c", WRITE, &text_of(folder)]);
}

fn no_pytest() {
    let home = Home::new("new-environment-alone", "");
    // The second package cannot be installed, but by then the first one is.
    package(&home.0, "first", "", "");
    package(&home.0, "pytest", "Requires-Dist: first\n", "../../../outside");
    let [source, good, elsewhere] = ["source", "good", "elsewhere"].map(|name| home.0.join(format!("{name}-packages")));
    source_of_pytest(&source);
    fs::create_dir(&good).unwrap();
    package(&good, "pytest", "", "");
    let [source, good, elsewhere] = [&source, &good, &elsewhere].map(|folder| text_of(folder));
    // This one takes every question and never answers.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let silent = format!("http://{}/simple", server.local_addr().unwrap());
    let links = text_of(&home.0);
    type Settings<'a> = &'a [(&'a str, &'a str)];
    let own_target = [("PIP_NO_INDEX", "1"), ("PIP_FIND_LINKS", &*good), ("PIP_TARGET", &*elsewhere)];
    let dry = [("PIP_NO_INDEX", "1"), ("PIP_FIND_LINKS", &*good), ("PIP_DRY_RUN", "1")];
    let cases: [(&str, Settings<'_>, &str); 7] = [
        ("half", &[("PIP_NO_INDEX", "1"), ("PIP_FIND_LINKS", &links)], "outside the target directory"),
        ("nothing", &[("PIP_NO_INDEX", "1")], "No matching distribution found for pytest. "),
        (
            "source",
            &[("PIP_NO_INDEX", "1"), ("PIP_FIND_LINKS", &source)],
            "No matching distribution found for pytest. ",
        ),
        ("elsewhere", &own_target, "because of your own settings for pip. "),
        ("dry", &dry, "because of your own settings for pip. "),
        // Nobody listens there.
        ("offline", &[("PIP_INDEX_URL", "http://127.0.0.1:9/simple"), ("PIP_RETRIES", "1")], "pip could not reach "),
        ("stopped", &[("PIP_INDEX_URL", &silent)], "It was stopped. "),
    ];
    std::thread::scope(|scope| {
        for (name, settings, wanted) in cases {
            let (home, server) = (&home, &server);
            scope.spawn(move || {
                let (child, mut interface) = start(home.command().envs(settings.iter().copied()));
                let folder = home.0.join(name);
                let project = interface.request(python_request(&folder, NewEnvironment::WithPytest));
                if name == "stopped" {
                    let _question = server.accept().unwrap();
                    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
                }
                let answer = interface.answer(project);
                let Ok(Response::ProjectCreated {
                    without_environment: None,
                    without_pytest: Some(Failure::Failed(why)),
                    ..
                }) = &answer
                else {
                    panic!("{name}: {answer:?}")
                };
                assert!(why.contains(wanted) && !why.contains("ERROR"), "{name}: {why}");
                assert!(why.ends_with(" To try again, run “python -m pip install pytest” in the terminal."), "{why}");
                let installed = run(&folder, &[&text_of(&folder.join(PROGRAMS).join(PYTHON)), "-m", "pip", "list"]);
                assert!(!installed.contains("first") && !installed.contains("pytest"), "{name}: {installed}");
                assert!(!has_pytest(&folder));
                assert_eq!(used_python(home, &folder), Ok(".venv".into()));
                end(child, interface);
            });
        }
    });
}

fn no_python() {
    let home = Home::new("new-environment-no-python", "");
    let (child, mut interface) = start(home.command().env("PATH", "/nowhere"));
    let folder = home.0.join("project");
    let answer = interface.ask(python_request(&folder, NewEnvironment::WithPytest));
    let Ok(Response::ProjectCreated {
        without_environment: Some(Failure::Unsupported(why)), without_pytest: None, ..
    }) = &answer
    else {
        panic!("{answer:?}")
    };
    assert!(why.contains(" was not found. ") && why.contains("python.org"), "{why}");
    assert!(folder.join("main.py").is_file() && !folder.join(".venv").exists());
    end(child, interface);
}

/// A backend for which a script is the first Python. It is started in the folder `bin`.
#[cfg(unix)]
fn with_stand_in(home: &Home, script: &str) -> (std::process::Child, Interface) {
    use std::os::unix::fs::PermissionsExt;
    let programs = home.0.join("bin");
    fs::create_dir(&programs).unwrap();
    let program = programs.join("python3");
    fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", text_of(&programs));
    start(home.command().env("PATH", path).current_dir(&programs))
}

/// What a script does that makes an environment whose own Python is the script `$own`. Its last argument is the place.
#[cfg(unix)]
const MAKE: &str = r#"for place; do :; done
mkdir "$place/bin"
echo "home = /usr/bin" > "$place/pyvenv.cfg"
printf '#!/bin/sh\n%s\n' "$own" > "$place/bin/python"
chmod +x "$place/bin/python"
"#;

#[cfg(unix)]
fn broken_pythons() {
    let pip_says = |text: &str| format!("own='printf \"{text}\"; exit 1'\n{MAKE}");
    let debian = "On Debian and Ubuntu it is in the package python3-venv. ";
    let cases = [
        ("old", "echo 'Unknown option: -I'; echo 'usage: python'; exit 2".into(), "python3 is too old. "),
        ("no-venv", "echo \"$0: No module named venv\"; exit 1".into(), debian),
        ("no-pip", pip_says("python: No module named ensurepip"), debian),
        (
            "full",
            pip_says("ERROR: No space left on device\\nWARNING: more\\n"),
            "No space left on device. To try again",
        ),
        (
            "other",
            "echo; echo 'Error: a reason.'; echo; exit 1".into(),
            "Error: a reason. To try again, run “python3 -m venv",
        ),
        ("silent", "exit 1".into(), "Python gave no reason. "),
        ("no-program", "rm -- \"$0\"; for place; do :; done; mkdir \"$place/bin\"".into(), " cannot be started: "),
        // A `python3` of pyenv would look there for `.python-version`, and a question gets no answer.
        ("asks", "pwd; read answer || echo \"nobody answers\"; pwd; exit 1".into(), "/. To try again"),
        ("hangs", format!("own=exit\n{MAKE}\ntouch ~/started; sleep 60"), "It was stopped. "),
    ];
    for (name, script, wanted) in cases {
        let home = Home::new(&format!("new-environment-{name}"), "");
        let (child, mut interface) = with_stand_in(&home, &script);
        let folder = home.0.join("project");
        let project = interface.request(python_request(&folder, NewEnvironment::WithPytest));
        if name == "hangs" {
            wait_for(&home.0.join("started"));
            assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
        }
        let answer = interface.answer(project);
        let Ok(Response::ProjectCreated {
            without_environment: Some(Failure::Failed(why)), without_pytest: None, ..
        }) = &answer
        else {
            panic!("{name}: {answer:?}")
        };
        assert!(why.contains(wanted), "{name}: {why}");
        assert!(folder.join("main.py").is_file() && !folder.join(".venv").exists(), "{name}");
        end(child, interface);
    }
}

#[cfg(unix)]
fn wait_for(file: &Path) {
    let begin = std::time::Instant::now();
    while !file.exists() {
        assert!(begin.elapsed() < crate::support::PATIENCE, "{} did not come", file.display());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A crash, or a computer that goes off.
#[cfg(unix)]
fn killed_meanwhile() {
    use rustix::process::{Pid, Signal, kill_process_group};
    let home = Home::new("new-environment-killed", "");
    let (mut child, mut interface) = with_stand_in(&home, &format!("own=exit\n{MAKE}\ntouch ~/started; sleep 60"));
    let folder = home.0.join("project");
    interface.request(python_request(&folder, NewEnvironment::Empty));
    let Event::GroupStarted { group } = interface.wait_for(|event| matches!(event, Event::GroupStarted { .. })) else {
        unreachable!()
    };
    wait_for(&home.0.join("started"));
    child.kill().unwrap();
    child.wait().unwrap();
    kill_process_group(Pid::from_raw(group.try_into().unwrap()).unwrap(), Signal::KILL).unwrap();
    let used = used_python(&home, &folder);
    assert!(matches!(&used, Err(why) if why.contains("is broken")), "{used:?}");
    // Only the file that says so makes the difference.
    fs::remove_file(folder.join(".venv/superedit-unfinished")).unwrap();
    assert_eq!(used_python(&home, &folder), Ok(".venv".into()));
}
