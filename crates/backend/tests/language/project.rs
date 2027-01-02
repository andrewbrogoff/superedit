//! A small project for each language. The tests of the backend and of the window work in the same ones.

use std::path::PathBuf;
use std::{env, fs, process};

/// A project in which `definition` defines `foo`, and `user` uses it. The user is in a folder of its own, `sub`.
pub struct Project {
    pub server: &'static str,
    /// All its files. `FOLDER` stands for the place of the project.
    pub files: &'static [(&'static str, &'static str)],
    pub definition: &'static str,
    pub user: &'static str,
    /// A text for the user with an error in it.
    pub wrong: &'static str,
}

/// Ruff looks at it too. It wants an empty line after the imports.
pub const PYTHON: Project = Project {
    server: "ty",
    files: &[("a.py", "def foo(): return 1\n"), ("sub/b.py", "from a import foo\n\nfoo()\n")],
    definition: "a.py",
    user: "sub/b.py",
    wrong: "x: str = 1\n",
};

pub const JAVASCRIPT: Project = Project {
    server: "tsc",
    files: &[
        ("jsconfig.json", r#"{ "compilerOptions": { "checkJs": true, "module": "esnext" } }"#),
        ("a.js", "export function foo() { return 1 }\n"),
        ("sub/b.js", "import { foo } from \"../a.js\";\nfoo();\n"),
    ],
    definition: "a.js",
    user: "sub/b.js",
    wrong: "/** @type {string} */\nexport let x = 1;\n",
};

pub const TYPESCRIPT: Project = Project {
    server: "tsc",
    files: &[
        ("tsconfig.json", r#"{ "compilerOptions": { "module": "esnext", "rootDir": "." } }"#),
        ("a.ts", "export function foo(): number { return 1 }\n"),
        ("sub/b.tsx", "import { foo } from \"../a\";\nfoo();\n"),
    ],
    definition: "a.ts",
    user: "sub/b.tsx",
    wrong: "export let x: string = 1;\n",
};

pub const RUST: Project = Project {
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
};

pub const CPP: Project = Project {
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
};

pub const ZIG: Project = Project {
    server: "zls",
    files: &[
        ("build.zig", "pub fn build(_: *@import(\"std\").Build) void {}\n"),
        ("a.zig", "pub fn foo() void {}\n"),
        ("sub/b.zig", "const x = @import(\"../a.zig\");\npub fn g() void { x.foo(); }\n"),
    ],
    definition: "a.zig",
    user: "sub/b.zig",
    wrong: "pub fn g() void { x }\n",
};

impl Project {
    /// Makes the project on disk, and returns its folder. That is in another one of its own, which the test deletes.
    pub fn make(&self, who: &str) -> PathBuf {
        // Far away from superedit's own project files, which servers would find.
        let place =
            env::temp_dir().join(format!("superedit-{who}-{}-{}", self.definition.replace('/', "-"), process::id()));
        fs::create_dir_all(&place).unwrap();
        // macOS reaches its temporary folder through a link. Windows adds a prefix to paths without links.
        let real = place.canonicalize().unwrap().into_os_string().into_string().unwrap();
        let folder = PathBuf::from(real.trim_start_matches(r"\\?\")).join("project");
        for (name, text) in self.files {
            let file = folder.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text.replace("FOLDER", &folder.to_str().unwrap().replace('\\', "/"))).unwrap();
        }
        folder
    }

    pub fn text(&self, name: &str) -> &'static str {
        self.files.iter().find(|(file, _)| *file == name).unwrap().1
    }
}
