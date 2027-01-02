//! One short script for the five real language servers that are asked questions. Ruff is not: `lsp` and the window test it.
//! The tests of `lsp` know the traps of each server. This one shows that the backend starts them the right way and tells them
//! what they must hear.
//!
//! `ci/install-language-servers.sh` installs them. A missing one fails the tests.

use crate::fake::{address, start_backend};
use crate::project::{self, Project};
use crate::support::{Interface, PATIENCE, text_of};
use protocol::{Event, LanguageAsk, Place, Request, Response, Snapshot, Stamp, ToBackend, ToolState};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use text::Point;

#[test]
fn python() {
    script(&project::PYTHON);
}

#[test]
fn javascript() {
    script(&project::JAVASCRIPT);
}

#[test]
fn typescript() {
    script(&project::TYPESCRIPT);
}

#[test]
fn rust() {
    script(&project::RUST);
}

#[test]
fn cpp() {
    script(&project::CPP);
}

#[test]
fn zig() {
    script(&project::ZIG);
}

/// The library is only in the environment, which the user makes while the folder is open. ty would find a new `.venv` by itself, but not
/// with a wrong `VIRTUAL_ENV`, so this also shows that it gets ours.
#[test]
fn ty_finds_the_libraries_of_an_environment_that_appears_later() {
    let mut editor = Editor::open_as("backend environment", &project::PYTHON, |backend| {
        backend.env("VIRTUAL_ENV", "not-absolute");
    });
    editor.sync("a.py", "import only_there\n\nonly_there.foo()\n");
    editor.wait_for_problems("a.py", true);
    let [python, library] = match cfg!(windows) {
        true => ["Scripts/python.exe", "Lib/site-packages/only_there.py"],
        false => ["bin/python", "lib/python3.14/site-packages/only_there.py"],
    };
    let home = format!("home = {}\nversion = 3.14.0\n", text_of(&editor.folder));
    for (name, text) in [(library, "def foo(): return 1\n"), (python, ""), ("pyvenv.cfg", &home)] {
        let file = editor.folder.join(".venv").join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    editor.wait_for_problems("a.py", false);
    editor.end();
}

/// By itself, clangd stops at 1,000 and does not say so.
#[test]
fn clangd_names_more_than_a_thousand_uses() {
    let mut editor = Editor::open_as("backend many uses", &project::CPP, |_| {});
    let calls: String = (0..1_500).map(|number| format!("int g{number}() {{ return foo(); }}\n")).collect();
    fs::write(editor.path(project::CPP.user), format!("int foo();\n{calls}")).unwrap();
    editor.sync("a.cpp", project::CPP.text("a.cpp"));
    editor.until("all uses are found", PATIENCE, |editor| {
        let Some(Response::Uses { files, .. }) = editor.ask("a.cpp", 4, LanguageAsk::Uses) else { return false };
        files.iter().map(|file| file.lines.len()).sum::<usize>() == 1_502
    });
    editor.end();
}

/// What a user might do with one project.
fn script(project: &Project) {
    let mut editor = Editor::open(project);
    let (definition, user) = (project.definition, project.user);
    let use_text = project.text(user);
    editor.sync(definition, project.text(definition));

    // Problems come while typing, and go when they are solved.
    editor.sync(user, project.wrong);
    editor.wait_for_problems(user, true);
    editor.sync(user, use_text);
    editor.wait_for_problems(user, false);

    let last_use = use_text.rfind("foo").unwrap();
    editor.until("the definition is found", PATIENCE, |editor| {
        let answer = editor.ask(user, last_use, LanguageAsk::Definition);
        let path = editor.path(definition);
        matches!(answer, Some(Response::Locations(found)) if found.iter().any(|found| found.path == path))
    });

    let half = format!("{}{}", &use_text[..last_use + 2], &use_text[last_use + 3..]);
    editor.sync(user, &half);
    editor.until("the word is completed", PATIENCE, |editor| {
        let answer = editor.ask(user, last_use + 2, LanguageAsk::Complete);
        matches!(answer, Some(Response::Completions(items)) if items.iter().any(|item| item.label.contains("foo")))
    });

    // The tab is saved and closed. Its file has another text than when the server started.
    let moved = format!("\n\n{use_text}");
    editor.sync(user, &moved);
    let path = editor.path(user);
    let snapshot = Snapshot { path: path.clone(), version: 1, text: moved.clone() };
    let save = Request::Save { snapshot, expected: Some(Stamp::of(use_text.as_bytes())) };
    editor.interface.ask(save).unwrap();
    editor.interface.send(&ToBackend::Close { path });
    let first_line = |text: &str| text[..text.find("foo").unwrap()].matches('\n').count() as u32;
    let mut both = [(definition, 0), (user, first_line(&moved))];
    // With an empty cache Zig can spend more than a minute building the runner that ZLS needs for the first rename.
    let first_rename = if project.server == "zls" { PATIENCE * 2 } else { PATIENCE };
    editor.until_rename_changes(definition, &both, first_rename);

    // Another program changes the file and many others, and the user renames at once. The server must not answer from the old text.
    // The next time, the folder is only just being opened.
    let mut answers = 0;
    for (round, is_opening) in [false, false, false, true, true, true].into_iter().enumerate() {
        if is_opening {
            editor.open_again();
        }
        let empty_lines = "\n".repeat(round + 3);
        let text = format!("{empty_lines}{use_text}");
        both[1].1 = first_line(&text);
        let ending = user.rsplit('.').next().unwrap();
        for number in 0..500 {
            fs::write(editor.folder.join(format!("sub{number}.{ending}")), &empty_lines).unwrap();
        }
        fs::write(editor.folder.join(user), &text).unwrap();
        if let Some(changed) = editor.rename(definition) {
            answers += 1;
            assert_eq!(changed, editor.places(&both), "{}", editor.server);
        }
    }
    // Refusing to answer is safe, but not each time.
    assert!(answers > 0, "{} never answered", editor.server);
    editor.until_rename_changes(definition, &both, PATIENCE);

    // Another program moves the whole folder away. The system does not say what was in it.
    let folder = editor.folder.join(user).parent().unwrap().to_owned();
    fs::rename(folder, editor.folder.join("../away")).unwrap();
    editor.until_rename_changes(definition, &both[..1], PATIENCE);

    editor.end();
}

struct Editor {
    server: &'static str,
    interface: Interface,
    backend: Child,
    folder: PathBuf,
    /// The newest text of each document, with its version.
    texts: BTreeMap<String, (u64, String)>,
}

impl Editor {
    fn open(project: &Project) -> Self {
        Self::open_as("backend", project, |_| {})
    }

    /// The same for a project that another test uses too, with a backend that is started in another way.
    fn open_as(who: &str, project: &Project, change: impl FnOnce(&mut Command)) -> Self {
        let folder = project.make(who);
        let (backend, mut interface) = start_backend(None, change);
        interface.open(&folder, true);
        Self { server: project.server, interface, backend, folder, texts: BTreeMap::new() }
    }

    fn path(&self, name: &str) -> String {
        text_of(&self.folder.join(name))
    }

    fn sync(&mut self, name: &str, text: &str) {
        let version = self.texts.get(name).map_or(1, |(version, _)| version + 1);
        self.texts.insert(name.into(), (version, text.into()));
        self.interface.send(&ToBackend::Sync(Snapshot { path: self.path(name), version, text: text.into() }));
    }

    /// Asks about a place in a document. There is no answer if a change on disk came in between, or while a server is loading.
    fn ask(&mut self, name: &str, offset: usize, ask: LanguageAsk) -> Option<Response> {
        let (version, text) = &self.texts[name];
        let line_start = text[..offset].rfind('\n').map_or(0, |end| end + 1);
        let point = Point { line: text[..offset].matches('\n').count() as u32, utf16: (offset - line_start) as u32 };
        let at = Place { path: self.path(name), version: *version, point };
        self.interface.ask(Request::Language { at, ask }).ok()
    }

    /// Asks again and again, as a user would, because news from the disk takes a moment.
    #[track_caller]
    fn until(&mut self, what: &str, patience: Duration, mut is_so: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        while !is_so(self) {
            assert!(start.elapsed() < patience, "{}: {what}, but that never happens", self.server);
        }
    }

    /// Renames `foo` where it is defined, until this changes exactly these files, each for the first time in this line.
    #[track_caller]
    fn until_rename_changes(&mut self, definition: &str, expected: &[(&str, u32)], patience: Duration) {
        let expected = self.places(expected);
        let what = format!("a rename changes {expected:?}");
        self.until(&what, patience, |editor| editor.rename(definition).as_ref() == Some(&expected));
    }

    fn places(&self, places: &[(&str, u32)]) -> BTreeMap<String, u32> {
        places.iter().map(|(name, line)| (self.path(name), *line)).collect()
    }

    /// Renames `foo` where it is defined, once. Returns the first line that changes in each file, if there is an answer.
    fn rename(&mut self, definition: &str) -> Option<BTreeMap<String, u32>> {
        let offset = self.texts[definition].1.find("foo").unwrap();
        let answer = self.ask(definition, offset, LanguageAsk::Rename { name: "bar".into() });
        let Some(Response::Rename { files, warning: None }) = answer else { return None };
        let first_line = |edits: &[protocol::TextEdit]| edits.iter().map(|edit| edit.start.line).min().unwrap();
        Some(files.into_iter().map(|file| (file.path, first_line(&file.edits))).collect())
    }

    /// Opens the same folder again, and goes on as soon as the new server is ready. The watcher may still be on its way.
    fn open_again(&mut self) {
        self.interface.has_news();
        self.interface.news.clear();
        self.interface.request(Request::OpenFolder {
            path: text_of(&self.folder),
            trusted: true,
            chosen: Vec::new(),
            history: None,
        });
        self.interface
            .wait_for(|event| matches!(event, Event::Tool { name, state: ToolState::Ready } if name == self.server));
    }

    /// Waits until the server has looked at the newest text, and has found some problems or none.
    fn wait_for_problems(&mut self, name: &str, some: bool) {
        let (wanted, server, newest) = (self.path(name), self.server, self.texts[name].0);
        self.interface.wait_for(|event| {
            matches!(event, Event::Diagnostics { tool, path, version, items, .. }
                if tool == server && *version == Some(newest) && address(path) == address(&wanted) && !items.is_empty() == some)
        });
    }

    fn end(mut self) {
        self.interface.close();
        assert!(self.backend.wait().unwrap().success());
        #[cfg(target_os = "linux")]
        self.check_that_nothing_is_left();
    }

    /// A server and whatever it started work in the open folder.
    #[cfg(target_os = "linux")]
    fn check_that_nothing_is_left(&self) {
        for process in fs::read_dir("/proc").unwrap().flatten() {
            if let Ok(folder) = fs::read_link(process.path().join("cwd")) {
                let command = fs::read_to_string(process.path().join("cmdline"));
                assert!(!folder.starts_with(&self.folder), "{command:?} is left");
            }
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.folder.parent().unwrap());
    }
}

#[test]
fn javascript_reports_type_errors_as_soon_as_the_user_adds_the_configuration() {
    use protocol::UncheckedTypes::*;
    let project = Project { files: &[("app/src/main.js", "Math.flor(1);")], ..project::JAVASCRIPT };
    let mut editor = Editor::open_as("javascript configuration", &project, |_| {});
    let file = editor.path("app/src/main.js");
    let config = editor.path("app/jsconfig.json");
    editor.sync("app/src/main.js", "Math.flor(1);");
    let wait = |editor: &mut Editor, expected: Option<protocol::UncheckedTypes>| {
        editor.interface.wait_for(|event| {
            matches!(event, Event::Diagnostics { path, version: Some(1), items, unchecked_types, .. }
                if address(path) == address(&file) && *unchecked_types == expected &&
                items.iter().any(|item| item.code.as_deref() == Some("2551")) == expected.is_none())
        });
    };
    let first = editor.path("jsconfig.json");
    wait(&mut editor, Some(Create(first)));
    fs::write(editor.path("app/package.json"), "{}").unwrap();
    wait(&mut editor, Some(Create(config.clone())));
    let add = Request::CheckJavaScript { file: file.clone(), path: config.clone() };
    assert_eq!(editor.interface.ask(add), Ok(Response::Done));
    assert_eq!(fs::read_to_string(&config).unwrap(), protocol::JSCONFIG);
    wait(&mut editor, None);
    fs::write(&config, r#"{"compilerOptions":{"checkJs":false}}"#).unwrap();
    wait(&mut editor, Some(Configure(config.clone())));
    fs::write(&config, "{ // Use the shared settings\n \"extends\": \"../base.json\", }").unwrap();
    fs::write(editor.path("base.json"), r#"{"compilerOptions":{"checkJs":true}}"#).unwrap();
    wait(&mut editor, None);
    fs::write(editor.path("base.json"), r#"{"compilerOptions":{"checkJs":true,"noCheck":true}}"#).unwrap();
    wait(&mut editor, Some(Configure(config.clone())));
    fs::write(&config, r#"{"extends":"../base.json"}"#).unwrap();
    fs::write(editor.path("base.json"), r#"{"compilerOptions":{"checkJs":true}}"#).unwrap();
    wait(&mut editor, None);
    fs::write(editor.path("base.json"), r#"{"compilerOptions":{"checkJs":false}}"#).unwrap();
    wait(&mut editor, Some(Configure(config.clone())));
    // Deleting the file undoes it all.
    fs::remove_file(&config).unwrap();
    wait(&mut editor, Some(Create(config.clone())));
    // A comment in the file itself counts too.
    fs::write(&config, r#"{"extends":"../base.json"}"#).unwrap();
    wait(&mut editor, Some(Configure(config)));
    editor.sync("app/src/main.js", "// @ts-check\nMath.flor(1);");
    editor.interface.wait_for(|event| {
        matches!(event, Event::Diagnostics { version: Some(2), items, unchecked_types: None, .. }
            if items.iter().any(|item| item.code.as_deref() == Some("2551")))
    });
    editor.end();
}

/// A file with one mistake and without any types, as people write it. TypeScript must find the mistake and nothing else.
/// An installed package declares `provided`.
const PAGE: &str = "export const One = ({ name }) => <p>{name}</p>;\nprovided.toFixed();\nMath.flor(1);\n";

/// The button must not promise a check that the new file then leaves out.
#[test]
fn a_new_javascript_configuration_is_only_offered_to_files_that_it_covers() {
    use protocol::UncheckedTypes::*;
    const FILES: &[(&str, &str)] = &[
        ("src/a.js", PAGE),
        ("src/building.js", PAGE),
        ("src/a.min.mjs", PAGE),
        ("src/a.min.js", PAGE),
        ("src/.hidden/a.js", PAGE),
        (".settings.js", PAGE),
        ("dist/a.js", PAGE),
        ("tools/build/deep/a.js", PAGE),
        ("bower_components/a/a.js", PAGE),
        // TypeScript passes over packages in any letters.
        ("Jspm_Packages/a/a.js", PAGE),
        ("node_modules/a/a.js", PAGE),
        ("lib.min.js/a.js", PAGE),
        ("src/of_ts.js", PAGE),
        ("src/of_tsx.js", PAGE),
        ("src/of_mts.mjs", PAGE),
        ("src/of_d_mts.mjs", PAGE),
        ("src/of_cts.cjs", PAGE),
        ("src/of_d_cts.cjs", PAGE),
        ("src/of_d_ts.js", PAGE),
    ];
    // All but the last win over the script with their name.
    const SISTERS: [&str; 7] =
        ["of_ts.ts", "of_tsx.tsx", "of_mts.mts", "of_d_mts.d.mts", "of_cts.cts", "of_d_cts.d.cts", "of_d_ts.d.ts"];
    let project = Project { files: FILES, ..project::JAVASCRIPT };
    let mut editor = Editor::open_as("javascript coverage", &project, |_| {});
    // npm can leave an empty folder behind.
    for name in ["x", "empty"] {
        fs::create_dir_all(editor.path(&format!("node_modules/@types/{name}"))).unwrap();
    }
    fs::write(editor.path("node_modules/@types/x/index.d.ts"), "declare const provided: number;\n").unwrap();
    for name in SISTERS {
        fs::write(editor.path(&format!("src/{name}")), "export {};\n").unwrap();
    }
    let names: BTreeMap<_, _> = FILES.iter().map(|(name, _)| (address(&editor.path(name)), *name)).collect();
    let wait = |editor: &mut Editor, is_done: fn(&Option<protocol::UncheckedTypes>) -> bool| {
        let mut reports = BTreeMap::new();
        editor.interface.wait_for(|event| {
            if let Event::Diagnostics { path, version: Some(1), items, unchecked_types, .. } = event {
                let errors = items.iter().filter(|item| item.severity == protocol::Severity::Error);
                let codes: Vec<_> = errors.filter_map(|item| item.code.clone()).collect();
                if is_done(unchecked_types) {
                    reports.insert(names[&address(path)], (unchecked_types.clone(), codes));
                }
            }
            reports.len() == FILES.len()
        });
        reports
    };
    FILES.iter().for_each(|(name, text)| editor.sync(name, text));
    let before = wait(&mut editor, |_| true);
    let config = editor.path("jsconfig.json");
    let add = Request::CheckJavaScript { file: editor.path("src/a.js"), path: config.clone() };
    assert_eq!(editor.interface.ask(add), Ok(Response::Done));
    let after = wait(&mut editor, |reason| !matches!(reason, Some(Create(_))));
    for (name, (offer, _)) in before {
        let (reason, codes) = &after[name];
        assert_eq!(offer == Some(Create(config.clone())), reason.is_none(), "{name}: {offer:?}, then {reason:?}");
        assert_eq!(codes, if reason.is_none() { &["2551"][..] } else { &[] }, "{name}");
    }
    editor.end();
}
