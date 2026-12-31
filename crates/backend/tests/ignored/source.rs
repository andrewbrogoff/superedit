//! What an agent may read through the backend, before and after a folder becomes a Git working copy.

use crate::end;
use crate::git::Home;
#[cfg(unix)]
use crate::history::backend_with;
use crate::support::text_of;
use protocol::{Failure, Request, Response};
use std::fs;

pub fn read() {
    let home = Home::outside();
    let folder = home.0.join("project");
    fs::create_dir_all(folder.join("src")).unwrap();
    let source = folder.join("src/main.rs");
    fs::write(&source, "saved").unwrap();
    fs::write(folder.join("src/ignored.rs"), "").unwrap();
    let rules = folder.join(".gitignore");
    fs::write(&rules, "*.rs\n").unwrap();
    fs::write(folder.join("src/.gitignore"), "!main.rs\n").unwrap();
    let open = || Request::OpenAgentFolder { path: text_of(&folder), chosen: vec![] };
    let read = |name: &str| Request::ReadSource { path: text_of(&folder.join(name)) };
    let (child, mut editor) = home.backend();
    editor.open(&folder, true);
    assert_eq!(editor.ask(read("src/main.rs")), Err(Failure::Untrusted));
    assert_eq!(editor.ask(open()), Ok(Response::Done));
    let saved = editor.ask(read("src/main.rs"));
    assert!(matches!(&saved, Ok(Response::File { text, .. }) if text == "saved"), "{saved:?}");
    let refused = editor.ask(read("src/ignored.rs"));
    assert!(matches!(refused, Err(Failure::Unsupported(_))));
    // Outside a repository the picker still uses the global rules. A nearer exception wins.
    fs::write(folder.join("src/private.py"), "local").unwrap();
    let global = home.0.join("ignored");
    fs::write(&global, "private.py\nmain.rs\n").unwrap();
    let (listed, _) = editor.list(&folder);
    assert!(!listed.contains(&"src/private.py".into()) && listed.contains(&"src/main.rs".into()), "{listed:?}");
    assert_eq!(editor.ask(read("src/private.py")), refused);
    assert_eq!(editor.ask(read("src/main.rs")), saved);
    fs::write(&global, "/src/private.py\n").unwrap();
    assert!(!editor.list(&folder).0.contains(&"src/private.py".into()));
    assert_eq!(editor.ask(read("src/private.py")), refused);
    fs::write(&global, "{a,b\n").unwrap();
    assert_eq!(editor.ask(read("src/main.rs")), refused);
    fs::remove_file(global).unwrap();
    assert!(matches!(editor.ask(read("src/private.py")), Ok(Response::File { .. })));
    for name in ["src", "missing.rs", "../settings"] {
        assert_eq!(editor.ask(read(name)), refused, "{name}");
    }
    fs::hard_link(&source, folder.join("alias")).unwrap();
    assert_eq!(editor.ask(read("alias")), refused);
    fs::remove_file(folder.join("alias")).unwrap();
    fs::create_dir(folder.join("src/.git")).unwrap();
    assert_eq!(editor.ask(read("src/main.rs")), refused);
    fs::remove_dir(folder.join("src/.git")).unwrap();

    // Ignoring the directory stops the walk before the exception in src/.gitignore.
    fs::write(&rules, "src/\n").unwrap();
    assert_eq!(editor.ask(read("src/main.rs")), refused);

    // Exactly the limit is readable. Above it the rules cannot be checked.
    let limit = 256 * 1024;
    fs::write(&rules, "#".repeat(limit)).unwrap();
    assert_eq!(editor.ask(read("src/main.rs")), saved);
    fs::write(&rules, "#".repeat(limit + 1)).unwrap();
    assert_eq!(editor.ask(read("src/main.rs")), refused);
    fs::remove_file(&rules).unwrap();
    fs::create_dir(&rules).unwrap();
    assert_eq!(editor.ask(read("src/main.rs")), refused);
    fs::remove_dir(&rules).unwrap();
    fs::write(&rules, "*.rs\n").unwrap();

    home.git(&folder, &["init", "--quiet"]);
    assert_eq!(editor.ask(read("src/main.rs")), Err(Failure::Stale));
    assert_eq!(editor.ask(open()), Ok(Response::Done));
    assert_eq!(editor.ask(read("src/main.rs")), saved);
    assert_eq!(editor.ask(read("src/ignored.rs")), refused);
    end(child, editor);

    #[cfg(unix)]
    {
        // The name passes the first check, then becomes a link while Git checks the ignore rules.
        let script = r#"case "$*" in *check-ignore*)
            if [ -L project/src/replacement ]; then mv project/src/replacement project/src/main.rs; fi ;;
        esac"#;
        let (child, mut editor) = backend_with(&home, script);
        assert_eq!(editor.ask(open()), Ok(Response::Done));
        assert_eq!(editor.ask(read("src/main.rs")), saved);
        std::os::unix::fs::symlink("ignored.rs", folder.join("src/replacement")).unwrap();
        assert_eq!(editor.ask(read("src/main.rs")), refused);
        assert!(source.is_symlink() && source.is_file());
        end(child, editor);
    }
    fs::remove_dir_all(home.0).unwrap();
}
