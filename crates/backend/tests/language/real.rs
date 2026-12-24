//! One short script for all five real language servers. The tests of `lsp` know the traps of each. This one shows that the
//! backend starts them the right way and tells them what they must hear.
//!
//! `ci/install-language-servers.sh` installs them. A missing one fails the tests.

use crate::fake::{address, start_backend};
use crate::support::{Interface, PATIENCE, text_of};
use protocol::{Event, LanguageAsk, Place, Request, Response, Snapshot, Stamp, ToBackend, ToolState};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Child;
use std::time::Instant;
use std::{env, fs, process};
use text::Point;

/// A project in which `definition` defines `foo`, and `user` uses it. The user is in a folder of its own, `sub`.
struct Project {
    server: &'static str,
    /// All its files. `FOLDER` stands for the place of the project.
    files: &'static [(&'static str, &'static str)],
    definition: &'static str,
    user: &'static str,
    /// A text for the user with an error in it.
    wrong: &'static str,
}

#[test]
fn python() {
    script(&Project {
        server: "ty",
        files: &[("a.py", "def foo(): return 1\n"), ("sub/b.py", "from a import foo\nfoo()\n")],
        definition: "a.py",
        user: "sub/b.py",
        wrong: "x: str = 1\n",
    });
}

#[test]
fn javascript() {
    script(&Project {
        server: "tsc",
        files: &[
            ("jsconfig.json", r#"{ "compilerOptions": { "checkJs": true, "module": "esnext" } }"#),
            ("a.js", "export function foo() { return 1 }\n"),
            ("sub/b.js", "import { foo } from \"../a.js\";\nfoo();\n"),
        ],
        definition: "a.js",
        user: "sub/b.js",
        wrong: "/** @type {string} */\nexport let x = 1;\n",
    });
}

#[test]
fn rust() {
    script(&Project {
        server: "rust-analyzer",
        files: &[
            ("Cargo.toml", "[package]\nname = \"x\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n"),
            ("src/lib.rs", "pub mod a;\npub mod sub;\n"),
            ("src/a.rs", "pub fn foo() {}\n"),
            ("src/sub/mod.rs", "use crate::a::foo;\npub fn g() { foo() }\n"),
        ],
        definition: "src/a.rs",
        user: "src/sub/mod.rs",
        wrong: "pub fn g() -> u8 { \"\" }\n",
    });
}

#[test]
fn cpp() {
    script(&Project {
        server: "clangd",
        files: &[
            (
                "compile_commands.json",
                r#"[{ "directory": "FOLDER", "file": "a.cpp", "command": "clang++ -c a.cpp" },
                    { "directory": "FOLDER", "file": "sub/b.cpp", "command": "clang++ -c sub/b.cpp" }]"#,
            ),
            ("a.cpp", "int foo() { return 1; }\n"),
            ("sub/b.cpp", "int foo();\nint g() { return foo(); }\n"),
        ],
        definition: "a.cpp",
        user: "sub/b.cpp",
        wrong: "int *x = 1.5;\n",
    });
}

#[test]
fn zig() {
    script(&Project {
        server: "zls",
        files: &[
            ("build.zig", "pub fn build(_: *@import(\"std\").Build) void {}\n"),
            ("a.zig", "pub fn foo() void {}\n"),
            ("sub/b.zig", "const x = @import(\"../a.zig\");\npub fn g() void { x.foo(); }\n"),
        ],
        definition: "a.zig",
        user: "sub/b.zig",
        wrong: "pub fn g() void { x }\n",
    });
}

/// What a user might do with one project.
fn script(project: &Project) {
    let mut editor = Editor::open(project);
    let (definition, user) = (project.definition, project.user);
    let text_on_disk = |name: &str| project.files.iter().find(|(file, _)| *file == name).unwrap().1;
    let use_text = text_on_disk(user);
    editor.sync(definition, text_on_disk(definition));

    // Problems come while typing, and go when they are solved.
    editor.sync(user, project.wrong);
    editor.wait_for_problems(user, true);
    editor.sync(user, use_text);
    editor.wait_for_problems(user, false);

    let last_use = use_text.rfind("foo").unwrap();
    editor.until("the definition is found", |editor| {
        let answer = editor.ask(user, last_use, LanguageAsk::Definition);
        let path = editor.path(definition);
        matches!(answer, Some(Response::Locations(found)) if found.iter().any(|found| found.path == path))
    });

    let half = format!("{}{}", &use_text[..last_use + 2], &use_text[last_use + 3..]);
    editor.sync(user, &half);
    editor.until("the word is completed", |editor| {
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
    editor.until_rename_changes(definition, &both);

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
    editor.until_rename_changes(definition, &both);

    // Another program moves the whole folder away. The system does not say what was in it.
    let folder = editor.folder.join(user).parent().unwrap().to_owned();
    fs::rename(folder, editor.folder.join("../away")).unwrap();
    editor.until_rename_changes(definition, &both[..1]);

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
        // Far away from superedit's own project files, which servers would find.
        let place = env::temp_dir().join(format!("superedit-backend-{}-{}", project.server, process::id()));
        fs::create_dir_all(&place).unwrap();
        // macOS reaches its temporary folder through a link. Windows adds a prefix to paths without links.
        let real = text_of(&place.canonicalize().unwrap()).trim_start_matches(r"\\?\").to_owned();
        let folder = PathBuf::from(real).join("project");
        for (name, text) in project.files {
            let file = folder.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text.replace("FOLDER", &text_of(&folder).replace('\\', "/"))).unwrap();
        }
        let (backend, mut interface) = start_backend(None, |_| {});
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
    fn until(&mut self, what: &str, mut is_so: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        while !is_so(self) {
            assert!(start.elapsed() < PATIENCE, "{}: {what}, but that never happens", self.server);
        }
    }

    /// Renames `foo` where it is defined, until this changes exactly these files, each for the first time in this line.
    #[track_caller]
    fn until_rename_changes(&mut self, definition: &str, expected: &[(&str, u32)]) {
        let expected = self.places(expected);
        let what = format!("a rename changes {expected:?}");
        self.until(&what, |editor| editor.rename(definition).as_ref() == Some(&expected));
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
        self.interface.request(Request::OpenFolder { path: text_of(&self.folder), trusted: true });
        self.interface
            .wait_for(|event| matches!(event, Event::Tool { name, state: ToolState::Ready } if name == self.server));
    }

    fn wait_for_problems(&mut self, name: &str, some: bool) {
        let (wanted, server) = (self.path(name), self.server);
        self.interface.wait_for(|event| {
            matches!(event, Event::Diagnostics { tool, path, items }
                if tool == server && address(path) == address(&wanted) && !items.is_empty() == some)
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
