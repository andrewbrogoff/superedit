//! The same script for all real language servers that are asked questions, and then the traps of each. Ruff only finds problems and reformats.
//!
//! These servers must be installed; `ci/install-language-servers.sh` does it. A missing one fails the tests, because a
//! skipped test would look like a passed one.

mod folder;

use folder::Folder;
use lsp::Client;
use protocol::{
    Base, Completion, Event, Failure, FileEdits, FileMatches, LanguageAsk, Place, Response, Snapshot, Stamp, TextEdit,
    ToUi, ToolCommand,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};
use text::{Match, Point};

/// Only so that a broken server fails the test instead of hanging it.
const LIMIT: Duration = Duration::from_secs(60);

/// Does what the backend will do: it keeps the open documents, and starts a new server before a rename if it must.
struct Editor {
    folder: Folder,
    name: String,
    command: ToolCommand,
    client: Option<Client>,
    open: BTreeMap<String, Snapshot>,
    send: SyncSender<ToUi>,
    news: Receiver<ToUi>,
    last_request: u64,
}

impl Editor {
    fn start(command: &str, files: &[(&str, &str)]) -> Self {
        let mut words = command.split(' ').map(str::to_owned);
        let name = words.next().unwrap();
        let mut program = name.clone();
        // npm installs a script there, not a program.
        if cfg!(windows) && program == "tsc" {
            program = "tsc.cmd".into();
        }
        let command = ToolCommand { program, args: words.collect() };
        let folder = Folder::with(files);
        let (send, news) = sync_channel(1000);
        let client = Some(start(&name, &command, &folder, &send));
        Self { folder, name, command, client, open: BTreeMap::new(), send, news, last_request: 0 }
    }

    fn client(&self) -> &Client {
        self.client.as_ref().unwrap()
    }

    /// Opens a document or changes its text, without saving it.
    fn type_text(&mut self, name: &str, text: &str) {
        let path = self.folder.path(name);
        let version = self.open.get(name).map_or(1, |older| older.version + 1);
        let snapshot = Snapshot { path, version, text: text.into() };
        self.client().sync(&snapshot);
        self.open.insert(name.into(), snapshot);
    }

    /// Opens files as they are on disk.
    fn open(&mut self, names: &[&str]) {
        for name in names {
            let text = fs::read_to_string(self.folder.path(name)).unwrap();
            self.type_text(name, &text);
        }
    }

    fn close(&mut self, name: &str) {
        self.open.remove(name);
        self.client().close(&self.folder.path(name));
    }

    /// Writes a file as another program would, or deletes it, and passes the news on.
    fn change_on_disk(&self, name: &str, text: Option<&str>) {
        match text {
            Some(text) => self.folder.write(name, text),
            None => fs::remove_file(self.folder.path(name)).unwrap(),
        }
        self.client().changed_on_disk(&[self.folder.path(name)]);
    }

    fn start_again_if_it_must(&mut self) {
        if self.client().must_restart_before_rename() {
            self.client.take().unwrap().stop();
            let client = start(&self.name, &self.command, &self.folder, &self.send);
            self.open.values().for_each(|snapshot| client.sync(snapshot));
            self.client = Some(client);
        }
    }

    /// Asks about the start of `word` in an open document.
    fn ask(&mut self, name: &str, word: &str, ask: LanguageAsk) -> Result<Response, Failure> {
        if matches!(ask, LanguageAsk::Rename { .. }) {
            self.start_again_if_it_must();
        }
        self.last_request += 1;
        let Snapshot { path, version, text } = &self.open[name];
        let offset = text.find(word).unwrap_or_else(|| panic!("{word} is not in {name}"));
        let at = Place { path: path.clone(), version: *version, point: point(text, offset) };
        self.client().request(self.last_request, at, ask);
        loop {
            match self.news.recv_timeout(LIMIT).expect("there should be an answer") {
                ToUi::Response { id, result } if id == self.last_request => return result,
                ToUi::Response { id, .. } => panic!("an answer to question {id}, which was answered or never asked"),
                ToUi::Event(_) => {}
            }
        }
    }

    /// Asks where `word` is used. Returns what is marked in each line, behind the file and the number of the line, and the warning.
    fn uses(&mut self, name: &str, word: &str) -> (Vec<String>, Option<String>) {
        let end = Instant::now() + LIMIT;
        let (files, left_out, warning) = loop {
            let answer = self.ask(name, word, LanguageAsk::Uses);
            let Ok(Response::Uses { files, left_out, more: false, warning }) = answer else { panic!("{answer:?}") };
            // On a busy computer a list can come before the project is loaded.
            if Instant::now() > end || !warning.as_ref().is_some_and(|warning| warning.contains("still loading")) {
                break (files, left_out, warning);
            }
        };
        assert_eq!(left_out, []);
        let root = self.folder.root().to_str().unwrap();
        let mut found = vec![];
        for FileMatches { path, lines } in files {
            let name = path.strip_prefix(root).map_or(path.clone(), |name| name[1..].replace('\\', "/"));
            for Match { start, end, text, cut } in lines {
                let units: Vec<u16> = text.encode_utf16().collect();
                let marked =
                    String::from_utf16(&units[(start.utf16 - cut) as usize..(end.utf16 - cut) as usize]).unwrap();
                found.push(format!("{name}:{}:{marked}", start.line));
            }
        }
        (found, warning)
    }

    /// Renames, applies all edits to their files, and returns those files with the warning.
    fn rename(&mut self, name: &str, word: &str, new: &str) -> (BTreeMap<String, String>, Option<String>) {
        let question = LanguageAsk::Rename { name: new.into() };
        let mut answer = self.ask(name, word, question.clone());
        // A busy machine can be too slow for a server. superedit then says to try again, so do what a user would.
        // Six times in a row is no accident.
        for _ in 0..5 {
            if format!("{answer:?}").contains("Try again") {
                answer = self.ask(name, word, question.clone());
            }
        }
        let Ok(Response::Rename { files, warning }) = answer else { panic!("{answer:?}") };
        let changed = files.into_iter().map(|FileEdits { path, base, edits }| {
            let name = path[self.folder.root().to_str().unwrap().len() + 1..].replace('\\', "/");
            let text = match self.open.get(&name) {
                Some(open) => {
                    assert_eq!(base, Base::Version(open.version), "{name}");
                    open.text.clone()
                }
                None => {
                    let text = fs::read_to_string(&path).unwrap();
                    assert_eq!(base, Base::Disk(Stamp::of(text.as_bytes())), "{name}");
                    text
                }
            };
            (name, apply(&text, &edits))
        });
        (changed.collect(), warning)
    }

    /// Renames, and checks that exactly these files change, each from its current text by replacing `old`.
    #[track_caller]
    fn rename_everywhere(&mut self, name: &str, old: &str, new: &str, files: &[&str]) {
        let expected: BTreeMap<String, String> = files
            .iter()
            .map(|file| {
                let on_disk = || fs::read_to_string(self.folder.path(file)).unwrap();
                let text = self.open.get(*file).map_or_else(on_disk, |open| open.text.clone());
                (file.to_string(), text.replace(old, new))
            })
            .collect();
        assert_eq!(self.rename(name, old, new), (expected, None));
    }

    /// Waits until the problems of a file are as they should be.
    #[track_caller]
    fn wait_for_problems(&self, name: &str, are_right: impl Fn(&[protocol::Diagnostic]) -> bool) {
        let wanted = self.folder.path(name);
        loop {
            let news = self.news.recv_timeout(LIMIT);
            if let ToUi::Event(Event::Diagnostics { path, items, .. }) = news.expect("there should be other problems")
                && path == wanted
                && are_right(&items)
            {
                return;
            }
        }
    }
}

fn start(name: &str, command: &ToolCommand, folder: &Folder, send: &SyncSender<ToUi>) -> Client {
    Client::start(name, command, folder.root(), &vec![], None, send.clone(), false)
        .unwrap_or_else(|failure| panic!("{failure:?}. ci/install-language-servers.sh installs the servers."))
}

fn point(text: &str, offset: usize) -> Point {
    let line_start = text[..offset].rfind('\n').map_or(0, |end| end + 1);
    Point {
        line: text[..offset].matches('\n').count() as u32,
        utf16: text[line_start..offset].encode_utf16().count() as u32,
    }
}

/// Applies edits from the last to the first, so that each place is still where the server saw it.
fn apply(text: &str, edits: &[TextEdit]) -> String {
    let offset =
        |wanted: Point| (0..=text.len()).filter(|at| text.is_char_boundary(*at)).find(|at| point(text, *at) == wanted);
    let mut result = text.to_owned();
    for edit in edits.iter().rev() {
        result.replace_range(offset(edit.start).unwrap()..offset(edit.end).unwrap(), &edit.insert);
    }
    result
}

/// One small project in each language. `foo` is defined in `definition` and used in `user`, and `other` defines another `foo`.
struct Language {
    command: &'static str,
    /// Everything but the three files below.
    project: &'static [(&'static str, &'static str)],
    definition: &'static str,
    definition_text: &'static str,
    /// Every file that has to change with the definition.
    also: &'static [&'static str],
    other: &'static str,
    /// The file names of users have a number, so there can be many.
    user: fn(usize) -> String,
    /// A file that uses `foo` once, from the definition or from the other file.
    user_text: fn(usize, bool) -> String,
    /// Text with an error, and a word the error message has.
    wrong: (&'static str, &'static str),
}

const CLANGD: &str = "clangd --background-index --rename-file-limit=0 --limit-references=0";

const PYTHON: Language = Language {
    command: "ty server",
    project: &[("pyproject.toml", "[project]\nname = \"x\"\nversion = \"0\"\n")],
    definition: "a.py",
    definition_text: "def foo() -> int:\n    return 1\n",
    also: &[],
    other: "other.py",
    user: |n| format!("b{n}.py"),
    user_text: |_, right| format!("# 😀\nfrom {} import foo\nprint(foo())\n", if right { "a" } else { "other" }),
    wrong: ("x: str = 1\n", "assignable"),
};

const JAVASCRIPT: Language = Language {
    command: "tsc --lsp --stdio",
    project: &[("jsconfig.json", r#"{ "compilerOptions": { "checkJs": true, "module": "esnext" } }"#)],
    definition: "a.js",
    definition_text: "export function foo() { return 1 }\n",
    also: &[],
    other: "other.js",
    user: |n| format!("b{n}.js"),
    user_text: |_, right| {
        format!("/* 😀 */ import {{ foo }} from \"./{}.js\";\nfoo();\n", if right { "a" } else { "other" })
    },
    wrong: ("/** @type {string} */\nexport let x = 1;\n", "assignable"),
};

const TYPESCRIPT: Language = Language {
    command: "tsc --lsp --stdio",
    project: &[(
        "tsconfig.json",
        r#"{ "compilerOptions": { "module": "esnext", "allowImportingTsExtensions": true, "noEmit": true } }"#,
    )],
    definition: "a.ts",
    definition_text: "export function foo(): number { return 1 }\n",
    also: &[],
    other: "other.ts",
    // Files with and without tags belong to the same project.
    user: |n| format!("b{n}.ts{}", if n % 2 == 0 { "" } else { "x" }),
    user_text: |_, right| {
        format!("/* 😀 */ import {{ foo }} from \"./{}.ts\";\nfoo();\n", if right { "a" } else { "other" })
    },
    wrong: ("export let x: string = 1;\n", "assignable"),
};

const RUST: Language = Language {
    command: "rust-analyzer",
    project: &[("Cargo.toml", "[package]\nname = \"x\"\nversion = \"0.0.0\"\nedition = \"2024\"\n")],
    definition: "src/a.rs",
    definition_text: "pub fn foo() {}\n",
    also: &[],
    other: "src/other.rs",
    user: |n| format!("src/b{n}.rs"),
    user_text: |_, right| {
        format!("/* 😀 */ use crate::{}::foo;\npub fn g() {{ foo() }}\n", if right { "a" } else { "other" })
    },
    wrong: ("pub fn g() -> u8 { \"\" }\n", "expected"),
};

const CPP: Language = Language {
    command: CLANGD,
    project: &[],
    definition: "a.cpp",
    definition_text: "#include \"a.h\"\nint foo() { return 1; }\n",
    also: &["a.h"],
    other: "other.h",
    user: |n| format!("b{n}.cpp"),
    user_text: |n, right| match right {
        true => format!("#include \"a.h\"\nint g{n}() {{ /* 😀 */ return foo(); }}\n"),
        false => format!("#include \"other.h\"\nint g{n}() {{ /* 😀 */ return other::foo(); }}\n"),
    },
    wrong: ("int *x = 1.5;\n", "initialize"),
};

const ZIG: Language = Language {
    command: "zls",
    project: &[("build.zig", "pub fn build(_: *@import(\"std\").Build) void {}\n")],
    definition: "a.zig",
    definition_text: "pub fn foo() void {}\n",
    also: &[],
    other: "other.zig",
    user: |n| format!("b{n}.zig"),
    user_text: |_, right| {
        let file = if right { "a" } else { "other" };
        format!("const x = @import(\"{file}.zig\");\npub fn g() void {{ x.foo(); }} // 😀\n")
    },
    wrong: ("pub fn g() void { x }\n", "expected"),
};

impl Language {
    /// Starts an editor on a project in which this many files use `foo`.
    fn start(&self, users: usize) -> Editor {
        let users: Vec<(String, String)> = (0..users).map(|n| ((self.user)(n), (self.user_text)(n, true))).collect();
        let mut files = self.project.to_vec();
        files.push((self.definition, self.definition_text));
        files.push((
            self.other,
            if self.command == CLANGD { "namespace other { int foo(); }\n" } else { self.definition_text },
        ));
        files.extend(users.iter().map(|(name, text)| (name.as_str(), text.as_str())));
        // The files that only some languages need.
        let modules = (0..users.len()).map(|n| format!("pub mod b{n};\n")).collect::<String>();
        let modules = format!("pub mod a;\npub mod other;\n{modules}");
        if self.command == RUST.command {
            files.push(("src/lib.rs", &modules));
        }
        if self.command == CLANGD {
            files.push(("a.h", "int foo();\n"));
        }
        let editor = Editor::start(self.command, &files);
        if self.command == CLANGD {
            let mut names: Vec<&str> =
                files.iter().map(|(name, _)| *name).filter(|name| name.ends_with(".cpp")).collect();
            // Such lists are often older than the files. clangd passes over the missing one.
            names.push("deleted.cpp");
            editor.folder.write("compile_commands.json", compile_commands(&editor.folder, &names));
        }
        editor
    }

    /// The files a rename of `foo` changes, if these users have it.
    fn changed_by(&self, users: impl Iterator<Item = usize>) -> Vec<String> {
        let mut files: Vec<String> = users.map(self.user).collect();
        files.push(self.definition.into());
        files.extend(self.also.iter().map(ToString::to_string));
        files
    }

    #[track_caller]
    fn rename_changes(&self, editor: &mut Editor, new: &str, users: impl Iterator<Item = usize>) {
        let files = self.changed_by(users);
        editor.rename_everywhere(self.definition, "foo", new, &files.iter().map(String::as_str).collect::<Vec<_>>());
    }
}

/// What a C++ build tool writes to tell clangd which files there are.
fn compile_commands(folder: &Folder, names: &[&str]) -> String {
    let command = |name: &&str| serde_json::json!({ "directory": folder.root(), "file": name, "command": format!("clang++ -c {name}") });
    serde_json::json!(names.iter().map(command).collect::<Vec<_>>()).to_string()
}

/// Everything the editor offers, in the order a user might do it.
fn script(language: &Language) {
    let mut editor = language.start(3);
    let user = (language.user)(0);
    editor.open(&[language.definition, &user]);

    // Problems appear while typing, and go away when they are fixed.
    let (text, message) = language.wrong;
    editor.type_text(&user, text);
    let is_wrong =
        |items: &[protocol::Diagnostic]| items.iter().any(|item| item.message.to_lowercase().contains(message));
    editor.wait_for_problems(&user, is_wrong);
    // The interface may have taken the problem off the screen because of the edit. So it is told again, although nothing changed.
    editor.type_text(&user, &format!("{text}\n"));
    editor.wait_for_problems(&user, is_wrong);
    editor.open(&[&user]);
    editor.wait_for_problems(&user, |items| items.iter().all(|item| !item.message.to_lowercase().contains(message)));
    editor.client().saved(&editor.folder.path(&user));

    // A definition is found in another file, once the server has read it. Until then clangd knows only the declaration.
    let uses = |text: &str| text.rfind("foo()").unwrap();
    let use_text = editor.open[&user].text.clone();
    let last_use = &use_text[uses(&use_text)..];
    let path = editor.folder.path(language.definition);
    let start = point(language.definition_text, language.definition_text.find("foo").unwrap());
    let end = Instant::now() + LIMIT;
    loop {
        let answer = editor.ask(&user, last_use, LanguageAsk::Definition);
        let Ok(Response::Locations(found)) = &answer else { panic!("{answer:?}") };
        if found.first().is_some_and(|found| found.path == path && found.start == start) {
            break;
        }
        assert!(Instant::now() < end, "{answer:?}");
    }

    // Half a word is completed, and choosing the suggestion gives the whole text back.
    let half = use_text.replacen(last_use, &last_use.replacen("foo", "fo", 1), 1);
    editor.type_text(&user, &half);
    let caret = &half[uses(&use_text) + "fo".len()..];
    let Ok(Response::Completions(items)) = editor.ask(&user, caret, LanguageAsk::Complete) else { panic!("no answer") };
    let completed = |item: &Completion| apply(&half, &item.edits) == use_text;
    assert!(items.iter().any(completed), "{:?}", items.iter().map(|item| &item.label).collect::<Vec<_>>());
    editor.open(&[&user]);

    language.rename_changes(&mut editor, "bar", 0..3);

    // A place without a name gives the reason, not an empty success or a long wait.
    let nothing = editor.ask(&user, "😀", LanguageAsk::Rename { name: "bar".into() });
    assert!(matches!(&nothing, Err(Failure::Failed(reason)) if !reason.contains("loading")), "{nothing:?}");
    editor.client.take().unwrap().stop();
}

/// Files change behind the editor's back just before each rename.
fn changes_on_disk(language: &Language) {
    let mut editor = language.start(3);
    editor.open(&[language.definition]);
    language.rename_changes(&mut editor, "bar", 0..3);

    let user = |n| (language.user)(n);
    let uses_other = (language.user_text)(1, false);
    editor.change_on_disk(&user(1), Some(&uses_other));
    language.rename_changes(&mut editor, "bar", [0, 2].into_iter());
    editor.change_on_disk(&user(1), Some(&(language.user_text)(1, true)));
    language.rename_changes(&mut editor, "bar", 0..3);

    editor.change_on_disk(&user(2), None);
    language.rename_changes(&mut editor, "bar", 0..2);
    editor.change_on_disk(&user(2), Some(&(language.user_text)(2, true)));
    language.rename_changes(&mut editor, "bar", 0..3);

    // A tab is opened, edited, saved and closed. Its file still counts, as it was saved.
    editor.open(&[&user(0)]);
    let edited = format!("\n\n{}", (language.user_text)(0, true));
    editor.type_text(&user(0), &edited);
    editor.folder.write(&user(0), &edited);
    editor.client().saved(&editor.folder.path(&user(0)));
    editor.close(&user(0));
    editor.client().changed_on_disk(&[editor.folder.path(&user(0))]);
    language.rename_changes(&mut editor, "bar", 0..3);
}

/// ty ignores a file it has never seen if it is told only that the file changed. The files above were there when it started.
#[test]
fn a_python_file_that_never_existed_before_is_renamed_too() {
    let mut editor = PYTHON.start(1);
    editor.open(&[PYTHON.definition]);
    PYTHON.rename_changes(&mut editor, "bar", 0..1);
    editor.change_on_disk(&(PYTHON.user)(1), Some(&(PYTHON.user_text)(1, true)));
    PYTHON.rename_changes(&mut editor, "bar", 0..2);
}

/// Another program writes thousands of files, such as a formatter, and only the last two really change.
/// The rename comes before the server has read them all.
fn many_changes_at_once(language: &Language) {
    let mut editor = language.start(3);
    let mut written: Vec<String> = (1000..4000).map(|n| editor.folder.path(&(language.user)(n))).collect();
    written.iter().for_each(|path| fs::write(path, "\n".repeat(2000)).unwrap());
    editor.client().changed_on_disk(&written);
    editor.open(&[language.definition]);
    language.rename_changes(&mut editor, "bar", 0..3);

    let (moved, gone) = ((language.user)(1), (language.user)(2));
    editor.folder.write(&moved, format!("\n\n{}", (language.user_text)(1, true)));
    fs::remove_file(editor.folder.path(&gone)).unwrap();
    written.extend([editor.folder.path(&moved), editor.folder.path(&gone)]);
    editor.client().changed_on_disk(&written);
    language.rename_changes(&mut editor, "bar", 0..2);
}

/// Ten open tabs use the name only in text that was never saved, and the rename comes at once.
fn unsaved_tabs(language: &Language) {
    let mut editor = language.start(10);
    for n in 0..10 {
        editor.folder.write(&(language.user)(n), "\n");
    }
    editor.open(&[language.definition]);
    for n in 0..10 {
        editor.type_text(&(language.user)(n), &(language.user_text)(n, true));
    }
    language.rename_changes(&mut editor, "bar", 0..10);
}

/// The first thing that happens in a large project is a rename. By default, clangd refuses more than 50 files.
fn large_project(language: &Language) {
    let mut editor = language.start(100);
    editor.open(&[language.definition]);
    language.rename_changes(&mut editor, "bar", 0..100);
}

/// Uses are found in files that were never opened, in unsaved text, and after changes that a server can lose track of.
fn uses(language: &Language) {
    let mut editor = language.start(3);
    let (user, definition) = (language.user, language.definition);
    editor.open(&[definition]);
    // Each place as it is in the text now. TypeScript and others also name the imports.
    let check = |editor: &mut Editor, name: &str, word: &str, users: &[usize]| {
        let mut files: Vec<_> =
            users.iter().map(|n| user(*n)).chain(language.also.iter().map(ToString::to_string)).collect();
        files.push(definition.into());
        files.sort();
        let mut expected = vec![];
        for file in files {
            let on_disk = || fs::read_to_string(editor.folder.path(&file)).unwrap();
            let text = editor.open.get(&file).map_or_else(on_disk, |open| open.text.clone());
            let lines = text.lines().enumerate().filter(|(_, line)| line.contains("foo"));
            expected.extend(lines.map(|(number, _)| format!("{file}:{number}:foo")));
        }
        assert_eq!(editor.uses(name, word), (expected, None));
    };
    check(&mut editor, definition, "foo", &[0, 1, 2]);
    for lines in ["\n", "\n\n\n"] {
        editor.type_text(&user(0), &format!("{lines}{}", (language.user_text)(0, true)));
        check(&mut editor, definition, "foo", &[0, 1, 2]);
    }
    let text = editor.open[&user(0)].text.clone();
    check(&mut editor, &user(0), &text[text.rfind("foo()").unwrap()..], &[0, 1, 2]);

    // The tab is closed without saving, and another program changes a file.
    editor.close(&user(0));
    editor.change_on_disk(&user(1), Some(&format!("\n{}", (language.user_text)(1, true))));
    editor.change_on_disk(&user(2), Some(&(language.user_text)(2, false)));
    editor.start_again_if_it_must();
    check(&mut editor, definition, "foo", &[0, 1]);
}

/// What a function of the user's own is for stands in a comment above it, or in its first line.
fn documentation(language: &Language) {
    const DOCSTRING: &str = "Counts the *sheep*.\n---------------------------------------------\nAnd their lambs.";
    let documented = match language.command {
        "ty server" => &format!("def foo() -> int:\n    \"\"\"{DOCSTRING}\"\"\"\n    return 1\n"),
        "tsc --lsp --stdio" => "/** Counts the *sheep*. */\nexport function foo() { return 1 }\n",
        CLANGD => "/// Counts the *sheep*.\nint foo() { return 1; }\n",
        "zls" => "/// Counts the *sheep*.\npub fn foo() void {}\n",
        _ => "/// Counts the *sheep*.\npub fn foo() {}\n",
    };
    let mut editor = language.start(0);
    editor.type_text(language.definition, documented);
    let end = Instant::now() + LIMIT;
    let mut say = |word: &str| loop {
        match editor.ask(language.definition, word, LanguageAsk::Hover) {
            Ok(Response::Documentation(text)) => return text,
            Err(Failure::Failed(reason)) if reason.contains("still loading") && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(100));
            }
            other => panic!("{other:?}"),
        }
    };
    let text = say("foo");
    assert!(text.contains("foo()") && text.contains("Counts the *sheep*."), "{text}");
    assert!(!text.contains("```"), "{text}");
    if language.command == "ty server" {
        assert!(text.contains(DOCSTRING), "{text}");
    } else {
        assert!(!text.contains("---"), "{text}");
    }
    assert_eq!(say("\n"), "");
}

/// Makes one test for each server, so that they run at the same time and a failure names the server.
macro_rules! for_all_servers {
    ($($check:ident)*) => { $(
        mod $check {
            #[test] fn ty() { super::$check(&super::PYTHON) }
            #[test] fn javascript() { super::$check(&super::JAVASCRIPT) }
            #[test] fn typescript() { super::$check(&super::TYPESCRIPT) }
            #[test] fn rust_analyzer() { super::$check(&super::RUST) }
            #[test] fn clangd() { super::$check(&super::CPP) }
            #[test] fn zls() { super::$check(&super::ZIG) }
        }
    )* };
}
for_all_servers!(script uses documentation changes_on_disk many_changes_at_once unsaved_tabs large_project);

/// The user need not know that rust-analyzer is still loading the project.
#[test]
fn a_rust_definition_is_found_right_after_the_start() {
    let mut editor = RUST.start(1);
    let user = (RUST.user)(0);
    editor.open(&[&user]);
    let mut answer = editor.ask(&user, "foo()", LanguageAsk::Definition);
    // On a very busy machine that takes longer than superedit waits. It says so, and then a user asks again.
    for _ in 0..5 {
        let reason = format!("{answer:?}");
        if reason.contains("still loading the project") || reason.contains("did not answer in time") {
            answer = editor.ask(&user, "foo()", LanguageAsk::Definition);
        }
    }
    let Ok(Response::Locations(found)) = &answer else { panic!("{answer:?}") };
    assert_eq!(found.iter().map(|found| &found.path).collect::<Vec<_>>(), [&editor.folder.path(RUST.definition)]);
}

/// rustc reads the saved file. While the user types above a problem that it found, that must not go back to its old line. It must also
/// not go away when a name changes on both sides of it.
#[test]
fn problems_of_the_saved_text_follow_it() {
    let wrong = "fn one() {}\npub fn wrong() -> u8 {\n    \"\"\n}\npub fn two() {\n    one()\n}\n";
    let files = [RUST.project[0], ("src/lib.rs", "pub mod a;\npub mod b;\n"), ("src/a.rs", wrong), ("src/b.rs", "")];
    let mut editor = Editor::start(RUST.command, &files);
    editor.open(&["src/a.rs", "src/b.rs"]);
    let (a, b) = (editor.folder.path("src/a.rs"), editor.folder.path("src/b.rs"));
    let next_of_rustc = |editor: &Editor| loop {
        let news = editor.news.recv_timeout(LIMIT).expect("rustc should find something");
        if let ToUi::Event(Event::Diagnostics { path, items, .. }) = news
            && let Some(found) = items.iter().find(|item| item.source == "rustc")
        {
            return (path, found.start.line, found.message.clone());
        }
    };
    let next_line = |editor: &Editor| {
        let (path, line, _) = next_of_rustc(editor);
        (path, line)
    };
    assert_eq!(next_line(&editor), (a.clone(), 2));
    editor.type_text("src/a.rs", &format!("\n\n{wrong}"));
    while next_line(&editor) != (a.clone(), 4) {}
    let (files, _) = editor.rename("src/a.rs", "one", "first");
    editor.type_text("src/a.rs", &files["src/a.rs"]);
    assert_eq!(next_line(&editor), (a.clone(), 4));

    // rust-analyzer lets rustc check all files whenever one is saved, and can send the old lines of the others again. All of that has
    // come when the next check is done.
    for (wrong, found) in [("\"\"", "`&str`"), ("false", "`bool`")] {
        editor.folder.write("src/b.rs", format!("pub fn also_wrong() -> u8 {{ {wrong} }}\n"));
        editor.open(&["src/b.rs"]);
        editor.client().saved(&b);
        loop {
            let (path, line, message) = next_of_rustc(&editor);
            assert!(path != a || line == 4, "{line}");
            if path == b && message.contains(found) {
                break;
            }
        }
    }
}

#[test]
fn rust_names_with_special_spelling_are_renamed() {
    let a = "pub struct P { pub r#type: u8, pub len: u8 }\n";
    let b = "use crate::a::P;\npub fn g(len: u8) -> P { P { r#type: 1, len } }\n";
    let files = [RUST.project[0], ("src/lib.rs", "pub mod a;\npub mod b;\n"), ("src/a.rs", a), ("src/b.rs", b)];
    let mut editor = Editor::start(RUST.command, &files);
    editor.open(&["src/a.rs"]);
    editor.rename_everywhere("src/a.rs", "r#type", "kind", &["src/a.rs", "src/b.rs"]);
    // The short form needs its long form now, because only the field changes its name.
    let (files, _) = editor.rename("src/a.rs", "len", "size");
    assert!(files["src/b.rs"].contains("size: len"), "{files:?}");

    // Renaming a module would rename its file, which superedit does not do.
    editor.open(&["src/lib.rs"]);
    let module = editor.ask("src/lib.rs", "a;", LanguageAsk::Rename { name: "z".into() });
    assert!(matches!(module, Err(Failure::Failed(_))), "{module:?}");
}

#[test]
fn a_zig_name_in_quotes_is_renamed() {
    let a = "pub const @\"odd name\" = 1;\n";
    let b = "const a = @import(\"a.zig\");\npub const b = a.@\"odd name\";\n";
    let mut editor = Editor::start(ZIG.command, &[ZIG.project[0], ("a.zig", a), ("b.zig", b)]);
    editor.open(&["a.zig"]);
    editor.rename_everywhere("a.zig", "@\"odd name\"", "plain", &["a.zig", "b.zig"]);
}

#[test]
fn a_byte_order_mark_never_puts_an_edit_in_the_wrong_place() {
    let b = "\u{feff}import { foo } from \"./a.js\";\nfoo();\n";
    let files = [JAVASCRIPT.project[0], ("a.js", "\u{feff}export function foo() {}\n"), ("b.js", b)];
    let mut editor = Editor::start(JAVASCRIPT.command, &files);
    editor.open(&["a.js"]);
    let refused = editor.ask("a.js", "foo", LanguageAsk::Rename { name: "bar".into() });
    assert!(matches!(&refused, Err(Failure::Failed(reason)) if reason.contains("b.js")), "{refused:?}");
    let places = ["a.js:0:foo", "b.js:0:foo", "b.js:1:foo"].map(String::from).to_vec();
    assert_eq!(editor.uses("a.js", "foo"), (places, None));
    editor.open(&["b.js"]);
    editor.rename_everywhere("a.js", "foo", "bar", &["a.js", "b.js"]);

    let b = "\u{feff}from a import foo\nfoo()\n";
    let mut editor = Editor::start(PYTHON.command, &[PYTHON.project[0], ("a.py", "def foo(): pass\n"), ("b.py", b)]);
    editor.open(&["a.py"]);
    editor.rename_everywhere("a.py", "foo", "bar", &["a.py", "b.py"]);
}

/// Both languages have the same server, so a name is known in all files of the folder.
#[test]
fn a_name_is_renamed_in_javascript_and_typescript_together() {
    let configuration = r#"{ "compilerOptions": { "module": "esnext", "allowJs": true } }"#;
    let use_it = "import { foo } from \"./a.js\";\nfoo();\n";
    let files = [
        ("tsconfig.json", configuration),
        ("a.js", JAVASCRIPT.definition_text),
        ("b.ts", use_it),
        ("c.tsx", use_it),
        ("d.js", use_it),
    ];
    let mut editor = Editor::start(JAVASCRIPT.command, &files);
    editor.open(&["a.js", "b.ts"]);
    editor.rename_everywhere("a.js", "foo", "bar", &["a.js", "b.ts", "c.tsx", "d.js"]);
}

/// Renames where the server cannot see the whole project. It must answer without waiting, and say what is missing.
#[track_caller]
fn rename_with_warning(editor: &mut Editor, name: &str, warning: &str, files: &[&str]) {
    let (changed, warned) = editor.rename(name, "foo", "bar");
    assert_eq!(changed.keys().collect::<Vec<_>>(), files);
    assert!(warned.as_ref().is_some_and(|text| text.contains(warning)), "{warned:?}");
}

#[test]
fn javascript_without_a_configuration_warns() {
    let (a, b) = (JAVASCRIPT.definition_text, (JAVASCRIPT.user_text)(0, true));
    for configuration in [&[][..], &[("tsconfig.json", "{}"), ("c.ts", "export {};\n")]] {
        let mut files = vec![("a.js", a), ("b.js", &b)];
        files.extend(configuration);
        let mut editor = Editor::start(JAVASCRIPT.command, &files);
        editor.open(&["a.js"]);
        rename_with_warning(&mut editor, "a.js", "jsconfig.json", &["a.js"]);
    }
    let files = [("a.ts", TYPESCRIPT.definition_text), ("b.ts", &(TYPESCRIPT.user_text)(0, true))];
    let mut editor = Editor::start(TYPESCRIPT.command, &files);
    editor.open(&["a.ts"]);
    rename_with_warning(&mut editor, "a.ts", "Add a tsconfig.json", &["a.ts"]);
}

#[test]
fn rust_without_a_project_gives_the_reason() {
    let mut editor = Editor::start(RUST.command, &[("a.rs", "fn foo() {}\nfn main() { foo() }\n")]);
    editor.open(&["a.rs"]);
    let refused = editor.ask("a.rs", "foo", LanguageAsk::Rename { name: "bar".into() });
    assert!(matches!(&refused, Err(Failure::Failed(reason)) if reason.contains("Cargo.toml")), "{refused:?}");
}

#[test]
fn c_without_a_usable_compile_commands_file_warns_but_knows_all_open_tabs() {
    let foreign = r#"[{ "directory": "/other computer", "file": "a.c", "command": "clang -c a.c" }]"#;
    for database in [None, Some("[]"), Some("[{ \"directory\":"), Some("[{}]"), Some(foreign)] {
        let mut editor = Editor::start(
            CLANGD,
            &[("a.h", "int foo(int x);\n"), ("a.c", "#include \"a.h\"\nint foo(int x) { return x; }\n")],
        );
        if let Some(database) = database {
            editor.folder.write("compile_commands.json", database);
        }
        editor.open(&["a.c"]);
        let users: Vec<String> = (0..10).map(|n| format!("u{n}.c")).collect();
        for (n, user) in users.iter().enumerate() {
            editor.type_text(user, &format!("#include \"a.h\"\nint f{n}(void) {{ return foo(1) + foo(2); }}\n"));
        }
        let mut files = vec!["a.c"];
        files.extend(users.iter().map(String::as_str));
        rename_with_warning(&mut editor, "a.c", "compile_commands.json", &files);
    }
}

#[test]
fn a_compile_commands_file_in_the_build_folder_counts() {
    let mut editor = CPP.start(3);
    fs::create_dir(editor.folder.path("build")).unwrap();
    fs::rename(editor.folder.path("compile_commands.json"), editor.folder.path("build/compile_commands.json")).unwrap();
    editor.open(&["a.cpp"]);
    CPP.rename_changes(&mut editor, "bar", 0..3);
}

#[test]
fn zig_with_a_broken_build_file_warns() {
    let b = (ZIG.user_text)(0, true);
    let files = [("build.zig", "pub fn build( {"), ("a.zig", ZIG.definition_text), ("b.zig", &b)];
    let mut editor = Editor::start(ZIG.command, &files);
    editor.open(&["a.zig"]);
    rename_with_warning(&mut editor, "a.zig", "build.zig", &["a.zig"]);
}

#[test]
fn zig_that_is_not_installed_warns() {
    // ZLS looks at the program that this names and finds that it is not Zig, as if there were none.
    let settings = serde_json::json!({ "zig_exe_path": env!("CARGO_BIN_EXE_fake-language-server") }).to_string();
    let b = (ZIG.user_text)(0, true);
    let files = [ZIG.project[0], ("zls.json", &settings), ("a.zig", ZIG.definition_text), ("b.zig", &b)];
    let mut editor = Editor::start("zls --config-path zls.json", &files);
    editor.open(&["a.zig"]);
    rename_with_warning(&mut editor, "a.zig", "`zig` is on your PATH", &["a.zig"]);
}

/// ZLS follows the modules that `build.zig` names. It needs them only for public names, but must not keep the others waiting.
#[test]
fn every_kind_of_zig_name_is_renamed() {
    let build = "pub fn build(b: *@import(\"std\").Build) void {\n\
                 const module = b.createModule(.{ .root_source_file = b.path(\"main.zig\"), .target = b.graph.host });\n\
                 b.installArtifact(b.addExecutable(.{ .name = \"program\", .root_module = module }));\n}\n";
    let main = "const a = @import(\"a.zig\");\npub fn main() void { a.public(); }\n";
    let a = "pub fn public() void { const local = 1; _ = local; private(); }\nfn private() void {}\n";
    let mut editor = Editor::start(ZIG.command, &[("build.zig", build), ("main.zig", main), ("a.zig", a)]);
    editor.open(&["a.zig"]);
    editor.rename_everywhere("a.zig", "public", "bar", &["a.zig", "main.zig"]);
    editor.rename_everywhere("a.zig", "private", "bar", &["a.zig"]);
    editor.rename_everywhere("a.zig", "local", "bar", &["a.zig"]);
}

/// `zig init` makes such a project. ZLS searches only one module of the file itself, so it misses who else uses the file.
#[test]
fn zig_with_several_modules_warns() {
    let first_file = |file: &str| format!(".root_source_file = b.path({file}), .target = b.graph.host");
    let (any, main, lib) = (first_file("file"), first_file("\"main.zig\""), first_file("\"lib.zig\""));
    for (import, function, modules) in [
        // A function makes both modules, so `build.zig` names their first files in only one place.
        (
            "lib",
            format!("fn module(b: *Build, file: []const u8) *Build.Module {{ return b.createModule(.{{ {any} }}); }}"),
            "const lib = module(b, \"lib.zig\"); const main = module(b, \"main.zig\"); main.addImport(\"lib\", lib);"
                .into(),
        ),
        (
            "lib",
            format!(
                "fn module(b: *Build, file: []const u8, imports: []const Build.Module.Import) *Build.Module {{\n\
                 return b.createModule(.{{ {any}, .imports = imports }}); }}"
            ),
            "const lib = module(b, \"lib.zig\", &.{});\n\
             const main = module(b, \"main.zig\", &.{.{ .name = \"lib\", .module = lib }});"
                .into(),
        ),
        // Two programs share a file.
        (
            "lib.zig",
            String::new(),
            format!(
                "b.installArtifact(b.addLibrary(.{{ .name = \"lib\", .root_module = b.createModule(.{{ {lib} }}) }}));\n\
                 const main = b.createModule(.{{ {main} }});"
            ),
        ),
    ] {
        let build = format!(
            "const Build = @import(\"std\").Build;\n{function}\npub fn build(b: *Build) void {{\n{modules}\n\
             b.installArtifact(b.addExecutable(.{{ .name = \"program\", .root_module = main }}));\n}}\n"
        );
        let main = format!("const lib = @import(\"{import}\");\npub fn main() void {{ lib.foo(); }}\n");
        let files = [("build.zig", &*build), ("main.zig", &*main), ("lib.zig", ZIG.definition_text)];
        let mut editor = Editor::start(ZIG.command, &files);
        editor.open(&["lib.zig"]);
        rename_with_warning(&mut editor, "lib.zig", "other modules", &["lib.zig"]);
    }
}

/// Python programs are often laid out with a `src`. ty finds that only if `pyproject.toml` is in the open folder itself.
#[test]
fn python_with_a_project_below_the_open_folder_warns_if_it_has_a_src() {
    let project = PYTHON.project[0].1;
    let test = "from library.a import foo\nassert foo() == 1\n";
    let start = |definition: &str, others: &[(&str, &str)]| {
        let files = [
            ("server/pyproject.toml", project),
            (definition, PYTHON.definition_text),
            ("server/tests/test_a.py", test),
        ];
        let mut editor = Editor::start(PYTHON.command, &[&files, others].concat());
        editor.open(&[definition]);
        editor
    };
    let (flat, below_src) = ("server/library/a.py", "server/src/library/a.py");
    let warning = "pyproject.toml in `server`";
    rename_with_warning(&mut start(below_src, &[]), below_src, warning, &[below_src]);
    let inner = [("server/src/library/pyproject.toml", project)];
    rename_with_warning(&mut start(below_src, &inner), below_src, warning, &[below_src]);
    start(flat, &[]).rename_everywhere(flat, "foo", "bar", &[flat, "server/tests/test_a.py"]);

    // An editable package is often installed as a file with the path of its `src`. ty reads that, but not every other kind.
    let (installed, src) = match cfg!(windows) {
        true => (".venv/Lib/site-packages/server.pth", "../../../server/src"),
        false => (".venv/lib/python3.14/site-packages/server.pth", "../../../../server/src"),
    };
    let environment = [(".venv/pyvenv.cfg", "home = /\nversion_info = 3.14.0\n"), (installed, src)];
    let files = [below_src, "server/tests/test_a.py"];
    rename_with_warning(&mut start(below_src, &environment), below_src, "can help", &files);
}

/// The folder `app` uses `lib`, but has a project of its own. The server that is asked about `lib` does not look there.
#[test]
fn a_project_in_a_part_of_the_open_folder_warns() {
    let config = JAVASCRIPT.project[0].1;
    let build = "pub fn build(b: *@import(\"std\").Build) void {\n\
                 const module = b.createModule(.{ .root_source_file = b.path(\"a.zig\"), .target = b.graph.host });\n\
                 b.installArtifact(b.addLibrary(.{ .name = \"a\", .root_module = module }));\n}\n";
    let javascript = [
        ("lib/jsconfig.json", config),
        ("app/jsconfig.json", config),
        ("lib/a.js", JAVASCRIPT.definition_text),
        ("app/b.js", "import { foo } from \"../lib/a.js\";\nfoo();\n"),
    ];
    let c =
        [("lib/a.c", "int foo(void) { return 1; }\n"), ("app/b.c", "int foo(void);\nint g(void) { return foo(); }\n")];
    let zig = [
        ("lib/build.zig", build),
        ("app/build.zig", build),
        ("lib/a.zig", ZIG.definition_text),
        ("app/b.zig", "const a = @import(\"../lib/a.zig\");\npub fn g() void { a.foo(); }\n"),
    ];
    for (command, files, name) in
        [(JAVASCRIPT.command, &javascript[..], "lib/a.js"), (CLANGD, &c, "lib/a.c"), (ZIG.command, &zig, "lib/a.zig")]
    {
        let mut editor = Editor::start(command, files);
        if command == CLANGD {
            for (project, file) in [("lib", "lib/a.c"), ("app", "app/b.c")] {
                let database = compile_commands(&editor.folder, &[file]);
                editor.folder.write(&format!("{project}/build/compile_commands.json"), database);
            }
        }
        editor.open(&[name]);
        rename_with_warning(&mut editor, name, "Files outside `lib`", &[name]);
    }
}

#[test]
fn a_zig_project_below_the_open_folder_counts() {
    let b = (ZIG.user_text)(0, true);
    let files = [
        ("deep/project/build.zig", ZIG.project[0].1),
        ("deep/project/a.zig", ZIG.definition_text),
        ("deep/project/b.zig", &b),
    ];
    let mut editor = Editor::start(ZIG.command, &files);
    editor.open(&["deep/project/a.zig"]);
    let files = ["deep/project/a.zig", "deep/project/b.zig"];
    let warning = format!("Files outside `{}`", Path::new("deep").join("project").display());
    rename_with_warning(&mut editor, "deep/project/a.zig", &warning, &files);
}

/// Ruff finds what ty does not, by the rules that the user has chosen.
#[test]
fn ruff_reports_what_the_configuration_asks_for() {
    let mut editor = Editor::start("ruff server", &[("a.py", "import os\nx = 1;\n")]);
    editor.open(&["a.py"]);
    let codes = |items: &[protocol::Diagnostic]| {
        assert!(items.iter().all(|item| item.source == "Ruff"), "{items:?}");
        Vec::from_iter(items.iter().map(|item| item.code.clone().unwrap()))
    };
    editor.wait_for_problems("a.py", |items| codes(items).contains(&"F401".into()));
    // The file on the screen did not change, but what is wrong with it did.
    editor.folder.write("ruff.toml", "lint.select = [\"E703\"]\n");
    editor.client().changed_on_disk(&[editor.folder.path("ruff.toml")]);
    editor.wait_for_problems("a.py", |items| codes(items) == ["E703"]);
    editor.type_text("a.py", "import os\nx = 1\n");
    editor.wait_for_problems("a.py", |items| items.is_empty());
    // ty reports syntax errors too, but not in the files that it leaves out.
    editor.type_text("a.py", "y = (\n");
    editor.wait_for_problems("a.py", |items| items.iter().any(|item| item.source == "Ruff"));
}

/// clangd is silent about a text that it knows already. The problem must be shown again all the same.
#[test]
fn a_problem_in_c_is_back_after_a_quick_undo() {
    let (wrong, right) = ("int x = wrong;\n", "int x = 1;\n");
    let mut editor = Editor::start(CLANGD, &[("a.c", wrong)]);
    editor.open(&["a.c"]);
    editor.wait_for_problems("a.c", |items| items.len() == 1);
    editor.type_text("a.c", right);
    editor.type_text("a.c", wrong);
    editor.wait_for_problems("a.c", |items| items.len() == 1);
    editor.type_text("a.c", right);
    editor.wait_for_problems("a.c", |items| items.is_empty());
}

/// Nobody else says it, and the compiler never sees such a file.
#[test]
fn a_rust_file_without_its_mod_line_is_a_problem() {
    let manifest = "[package]\nname = \"x\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n";
    let files = [("Cargo.toml", manifest), ("src/lib.rs", ""), ("src/new.rs", "pub fn new() {}\n")];
    let mut editor = Editor::start("rust-analyzer", &files);
    editor.open(&["src/new.rs"]);
    editor.wait_for_problems("src/new.rs", |items| {
        items
            .iter()
            .any(|item| item.code.as_deref() == Some("unlinked-file") && item.severity == protocol::Severity::Warning)
    });
}

#[test]
fn javascript_reports_whether_types_were_checked_even_when_the_list_is_empty() {
    use protocol::UncheckedTypes::*;
    let file = "Math.flor(1);\n/** @type {string} */\nlet x = 1;\n";
    let mut editor = Editor::start(JAVASCRIPT.command, &[("a.js", file)]);
    let config = editor.folder.path("jsconfig.json");
    let check = |editor: &mut Editor, expected, errors| {
        let until = Instant::now() + LIMIT;
        loop {
            let event = editor.news.recv_timeout(until.saturating_duration_since(Instant::now())).unwrap();
            if let ToUi::Event(Event::Diagnostics { path, version: Some(version), items, unchecked_types, .. }) = event
                && path == editor.folder.path("a.js")
                && version == editor.open["a.js"].version
            {
                assert_eq!(unchecked_types, expected);
                let mut codes = items.iter().filter_map(|problem| problem.code.as_deref()).collect::<Vec<_>>();
                codes.sort();
                assert_eq!(codes, errors);
                return;
            }
        }
    };
    editor.open(&["a.js"]);
    check(&mut editor, Some(NoProject(0)), vec![]);
    editor.type_text("a.js", &format!("#!/usr/bin/env node\n/* header */\n// @ts-nocheck\n/// @ts-check\n{file}"));
    check(&mut editor, None, vec!["2322", "2551"]);
    editor.change_on_disk("jsconfig.json", Some(r#"{"compilerOptions":{"checkJs":false}}"#));
    editor.type_text("a.js", file);
    check(&mut editor, Some(Configure(config)), vec![]);
    editor.change_on_disk("jsconfig.json", Some(r#"{"compilerOptions":{"checkJs":true}}"#));
    editor.type_text("a.js", &format!("// @ts-nocheck\n{file}"));
    check(&mut editor, Some(Directive), vec![]);
    editor.type_text("a.js", file);
    check(&mut editor, None, vec!["2322", "2551"]);
}

/// The file has a type error. So the list is empty exactly when it also says that types were not checked.
#[test]
fn leading_comments_count_as_typescript_reads_them() {
    let heads = [
        "//@ts-check\n",
        "/// @ts-check\n",
        "//// @ts-check\n",
        "//\t@TS-Check why\n",
        "// @ts-check.\n",
        "// @ts-checked\n",
        "// @ts-check2\n",
        "// @@ts-check\n",
        "// @ ts-check\n",
        "// why @ts-check\n",
        "/* @ts-check */\n",
        "/*\n// @ts-check\n*/\n",
        "/* why */ // @ts-check\n",
        "/* why */\u{feff}//@ts-check\n",
        "/* why */\u{200b}//@ts-check\n",
        "#!/bin/node\n// @ts-check\n",
        "#!/bin/node // @ts-check\n",
        "#!/bin/node\r// @ts-check\r",
        "\u{feff}\n\n  // why\u{2028}// @ts-check\n",
        "'use strict';\n// @ts-check\n",
        "// @ts-check\n// @ts-nocheck\n",
        "// @ts-nocheck\n// @ts-check\n",
        "// @ts-nocheck: why\n",
        "",
    ];
    for options in [r#""checkJs":false"#, r#""checkJs":true"#, r#""checkJs":true,"noCheck":true"#] {
        let config = format!(r#"{{"compilerOptions":{{{options}}}}}"#);
        let mut editor = Editor::start(JAVASCRIPT.command, &[("a.js", ""), ("jsconfig.json", &config)]);
        let path = editor.folder.path("a.js");
        editor.open(&["a.js"]);
        for head in heads {
            editor.type_text("a.js", &format!("{head}Math.flor(1);\n"));
            let newest = Some(editor.open["a.js"].version);
            let until = Instant::now() + LIMIT;
            let (found, unchecked) = loop {
                match editor.news.recv_timeout(until.saturating_duration_since(Instant::now())).unwrap() {
                    ToUi::Event(Event::Diagnostics { path: about, version, items, unchecked_types, .. })
                        if about == path && version == newest =>
                    {
                        break (items, unchecked_types);
                    }
                    _ => {}
                }
            };
            assert_eq!(found.is_empty(), unchecked.is_some(), "{head:?} with {options}");
        }
    }
}

/// Opens a file, waits for a problem with this message, and asks at `word` what the server can do. The project may still be loading.
#[track_caller]
fn fix(server: &str, files: &[(&str, &str)], problem: &str, word: &str, title: &str, fixed: &str) {
    let mut editor = Editor::start(server, files);
    let (name, text) = files[0];
    editor.open(&[name]);
    editor.wait_for_problems(name, |found| found.iter().any(|found| found.message.contains(problem)));
    let end = Instant::now() + LIMIT;
    let fixes = loop {
        match editor.ask(name, word, LanguageAsk::Fixes { server: String::new() }) {
            Ok(Response::Fixes(fixes)) if fixes.iter().any(|fix| fix.title.contains(title)) => break fixes,
            answer => assert!(Instant::now() < end, "{server}: {answer:?}"),
        }
        std::thread::sleep(Duration::from_millis(100)); // rust-analyzer needs a moment after it has loaded the project.
    };
    assert!(fixes.is_sorted_by_key(|fix| fix.kind), "{server}: {fixes:?}");
    // TypeScript would add those of other problems too.
    assert!(!fixes.iter().any(|fix| fix.title.contains("all missing")), "{server}: {fixes:?}");
    let best = fixes.iter().find(|fix| fix.title.contains(title)).unwrap();
    let [file] = &best.files[..] else { panic!("{server}: {best:?}") };
    assert_eq!((&file.path, file.base), (&editor.folder.path(name), Base::Version(1)));
    assert_eq!(apply(text, &file.edits), fixed, "{server}: {best:?}");
}

/// rustc knows only the saved text, so a fix of it waits for the next save.
#[test]
fn a_fix_of_rustc_comes_back_with_the_next_save() {
    let wrong = "pub fn f() -> u8 {\n    let mut a = 1;\n    a\n}\n";
    let mut editor = Editor::start(RUST.command, &[RUST.project[0], ("src/lib.rs", wrong)]);
    editor.open(&["src/lib.rs"]);
    let wait = |editor: &mut Editor, text: &str| {
        let end = Instant::now() + LIMIT;
        loop {
            let answer = editor.ask("src/lib.rs", "mut", LanguageAsk::Fixes { server: String::new() });
            if let Ok(Response::Fixes(fixes)) = &answer
                && let Some(fix) = fixes.iter().find(|fix| fix.title.contains("remove this `mut`"))
            {
                return assert_eq!(apply(text, &fix.files[0].edits), text.replace("mut ", ""));
            }
            assert!(Instant::now() < end, "{answer:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    wait(&mut editor, wrong);
    let moved = format!("// Why.\n{wrong}");
    editor.type_text("src/lib.rs", &moved);
    let answer = editor.ask("src/lib.rs", "mut", LanguageAsk::Fixes { server: String::new() });
    assert!(!format!("{answer:?}").contains("remove this `mut`"), "{answer:?}");
    editor.folder.write("src/lib.rs", &moved);
    editor.client().saved(&editor.folder.path("src/lib.rs"));
    wait(&mut editor, &moved);
}

/// None of them needs a second question for the edits.
#[test]
fn every_server_offers_a_fix_with_its_edits() {
    let python = "import os\n\nmath.pi\n";
    let noqa = "import os\n\nmath.pi  # noqa: F821\n";
    let script = "import { one } from './b';\none(two);\none(three);\n";
    let imported = "import { one, two } from './b';\none(two);\none(three);\n";
    let rust = "pub fn f() -> HashMap<u8, u8> {\n    loop {}\n}\n";
    let c = "int main(void) {\n  int length = 1;\n  return lengt;\n}\n";
    let zig = "pub fn main() void {\n    const a = 1;\n    var  b: u8 = 2;\n    _ = b;\n}\nfn f(a: u8) void {}\n";
    let manifest = "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n";
    let b = "export const two = 2;\nexport const three = 3;\nexport function one(a: number) { return a; }\n";
    std::thread::scope(|scope| {
        scope.spawn(|| {
            fix("ty server", &[("a.py", python)], "math", "math", "import math", &format!("import math\n{python}"));
        });
        scope.spawn(|| fix("ruff server", &[("a.py", python)], "os", "os", "Remove", "\nmath.pi\n"));
        scope.spawn(|| fix("ruff server", &[("a.py", python)], "math", "math", "F821", noqa));
        scope.spawn(|| {
            fix(
                "tsc --lsp --stdio",
                &[("a.ts", script), ("b.ts", b), ("tsconfig.json", "{}")],
                "two",
                "two",
                "import",
                imported,
            );
        });
        scope.spawn(|| {
            let files = [("src/lib.rs", rust), ("Cargo.toml", manifest)];
            let fixed = format!("use std::collections::HashMap;\n\n{rust}");
            fix("rust-analyzer", &files, "HashMap", "HashMap", "Import `std::collections::HashMap`", &fixed);
        });
        scope.spawn(|| {
            fix("clangd", &[("a.c", c)], "lengt", "lengt;", "length", &c.replace("lengt;", "length;"));
        });
        scope.spawn(|| {
            let fixed = zig.replace("a = 1;", "a = 1;\n    _ = a; // autofix");
            fix("zls", &[("a.zig", zig)], "unused local constant", "a = 1", "discard value", &fixed);
            fix("zls", &[("a.zig", zig)], "never mutated", "b: u8 =", "use 'const'", &zig.replace("var", "const"));
        });
    });
}
