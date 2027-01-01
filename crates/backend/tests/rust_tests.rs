//! Use rust-analyzer's exact names with Cargo in a virtual workspace. Each package has a test of the same name.

mod support;

use protocol::{
    DebugRequest, Event, LanguageAsk, Place, Request, Response, RustTest, Snapshot, TestNews, TestOutcome, TestRunner,
    TestScope, ToBackend,
};
use std::{fs, path::Path};
use support::{Interface, text_of};
use text::Point;

fn discover(interface: &mut Interface, path: &Path) -> Vec<RustTest> {
    let text = fs::read_to_string(path).unwrap();
    let path = text_of(path);
    interface.send(&ToBackend::Sync(Snapshot { path: path.clone(), version: 1, text }));
    let at = Place { path, version: 1, point: Point { line: 0, utf16: 0 } };
    let request = Request::Language { at, ask: LanguageAsk::RustTests };
    // Loading a workspace on a busy machine can outlast the server's first deadline.
    let mut retries = 0;
    loop {
        match interface.ask(request.clone()) {
            Ok(Response::RustTests(tests)) => return tests,
            Err(protocol::Failure::Failed(reason))
                if reason == "rust-analyzer is still loading the project. Try again in a moment." && retries < 5 =>
            {
                retries += 1
            }
            other => panic!("{other:?}"),
        }
    }
}

fn run(interface: &mut Interface, group: &str, names: &[&str], exit: i32) -> Vec<TestNews> {
    run_with(interface, group, names, exit, vec![])
}

fn run_with(interface: &mut Interface, group: &str, names: &[&str], exit: i32, features: Vec<String>) -> Vec<TestNews> {
    let workspace = features.is_empty();
    let scope = if names.is_empty() {
        TestScope::CargoTarget { group: group.into(), features }
    } else {
        TestScope::Cargo { features, group: group.into(), names: names.iter().map(|s| s.to_string()).collect() }
    };
    let response = interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Cargo, scope))).unwrap();
    let Response::TestsStarted { command } = response else { panic!() };
    let suffix = if names.is_empty() { " --lib".into() } else { format!("-- --exact {}", names.join(" ")) };
    assert!(command.contains("--workspace") == workspace && command.ends_with(&suffix), "{command}");
    let mut news = vec![];
    let mut output = String::new();
    loop {
        match interface.next_news() {
            Event::Tests(items) => news.extend(items),
            Event::Output { text } => output += &text,
            Event::DebugEnded { exit: code } => {
                assert_eq!(code, Some(exit), "{output}");
                assert!(output.contains("Running"), "{output}");
                return news;
            }
            _ => {}
        }
    }
}

#[test]
fn windows_counts_utf16_units_and_a_separator_for_each_test() {
    let group = "shop · lib";
    let mut names = ["🦀".repeat(15_998), "ab".into()];
    assert!(backend::cargo_selection(group, Some(&names), &[], None, true).is_ok());
    assert!(backend::cargo_selection(group, Some(&names), &["prices".into()], None, true).is_err());
    names[1].push('c');
    let error = backend::cargo_selection(group, Some(&names), &[], None, true).unwrap_err();
    assert!(matches!(error, protocol::Failure::Failed(why) if why.contains("too long for one command")));
    assert!(backend::cargo_selection(group, Some(&names), &[], None, false).is_ok());
}

#[test]
fn features_belong_to_cargo_and_never_to_the_test_binary() {
    for group in [" · lib", "* · lib", "a/b · lib"] {
        assert!(backend::cargo_selection(group, None, &["a".into()], None, false).is_err());
    }
    assert!(backend::cargo_selection("a-b_2 · lib", None, &["a".into()], None, false).is_ok());
    let select =
        |value: &str| backend::cargo_selection("shop · lib", Some(&["total".into()]), &[value.into()], None, false);
    for value in [" ", "price\n", "a\0b"] {
        assert!(select(value).is_err());
    }
    assert_eq!(
        select("prices,tax shop/extra").unwrap(),
        [
            "--lib",
            "--package=shop",
            "--features=shop/prices",
            "--features=shop/tax",
            "--features=shop/extra",
            "--",
            "--exact",
            "total"
        ]
    );
}

#[test]
fn resolver_one_uses_the_root_for_bare_features() {
    let directory = tempfile::tempdir().unwrap();
    let folder = directory.path();
    for (prefix, package) in [("", "shop"), ("member", "member")] {
        let root = folder.join(prefix);
        fs::create_dir_all(root.join("src")).unwrap();
        let workspace = if prefix.is_empty() { "[workspace]\nmembers=['member']\n" } else { "" };
        fs::write(
            root.join("Cargo.toml"),
            format!("{workspace}[package]\nname='{package}'\nedition='2018'\n[features]\nprices=[]"),
        )
        .unwrap();
        fs::write(root.join("src/lib.rs"), "#[cfg(feature=\"prices\")] #[test] fn sale() {}").unwrap();
    }
    let (mut interface, end) = Interface::with_backend();
    interface.open(folder, true);
    for group in ["shop · lib", "member · lib"] {
        let news = run_with(&mut interface, group, &["sale"], 0, vec!["prices".into()]);
        assert!(
            news.iter().any(
                |event| matches!(event,TestNews::Result(test) if test.name=="sale" && test.outcome==TestOutcome::Passed)
            ),
            "{news:?}"
        );
    }
    interface.end(end);
}

#[test]
fn only_the_chosen_target_counts() {
    let directory = tempfile::Builder::new().prefix("rust selection ").tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let folder = directory.path();
    for (path, contents) in [
        ("Cargo.toml", "[workspace]\nmembers=['shop','other']\nresolver='3'"),
        (
            "other/Cargo.toml",
            "[package]\nname='other'\nedition='2024'\n[features]\nprices=[]\n[[test]]\nname='gated'\nrequired-features=['prices']",
        ),
        (
            "other/src/lib.rs",
            "#[cfg(feature=\"prices\")] compile_error!(\"wrong member\"); #[test] fn same() { panic!() }",
        ),
        ("other/tests/gated.rs", "#[test] fn sale(){panic!()}"),
        ("other/tests/own.rs", "#[test] fn one() {}"),
        (
            "shop/Cargo.toml",
            "[package]\nname='shop'\nedition='2024'\n[lib]\nname='prices'\n[[test]]\nname='own'\nharness=false\n[features]\nprices=[]\n[[test]]\nname='gated'\nrequired-features=['prices']",
        ),
        ("shop/tests/gated.rs", "#[test] fn sale() {}"),
        ("shop/tests/own.rs", "fn main() {println!(\"custom harness\")}"),
        ("shop/src/lib.rs", "#[test] fn same() {}\n#[path=\"tax.rs\"] mod rate;\n#[test] fn wrong(){ panic!() }"),
        ("shop/src/tax.rs", "#[test] fn r#try() {}\n#[test] fn été() {}"),
        ("shop/tests/cart/main.rs", "mod orders;"),
        ("shop/tests/v1.2.rs", "#[test] fn decimal() {}"),
        ("shop/tests/cart/orders.rs", "#[test] fn one() {}"),
        ("shop/src/bin/sell.rs", "fn main() {}\n#[test] fn run() {}"),
        ("shop/examples/demo.rs", "fn main() {}\n#[test] fn run() {}"),
        ("loose.rs", "#[test] fn no() {}"),
    ] {
        let path = folder.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    let (mut interface, end) = Interface::with_backend();
    interface.open(folder, true);
    for (path, group, names) in [
        ("shop/tests/gated.rs", "shop · test gated", &["sale"][..]),
        ("shop/src/lib.rs", "shop · lib", &["same", "wrong"][..]),
        ("shop/src/tax.rs", "shop · lib", &["rate::r#try", "rate::été"]),
        ("shop/tests/cart/orders.rs", "shop · test cart", &["orders::one"]),
        ("shop/src/bin/sell.rs", "shop · bin sell", &["run"]),
        ("shop/examples/demo.rs", "shop · example demo", &["run"]),
        ("loose.rs", "", &[]),
    ] {
        let tests = discover(&mut interface, &folder.join(path));
        assert_eq!(tests.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), names, "{path}");
        assert!(tests.iter().all(|test| test.group == group), "{tests:?}");
        if names.is_empty() {
            continue;
        }
        let names = if names[0] == "same" { &names[..1] } else { names };
        let news =
            run_with(&mut interface, group, names, if names[0] == "same" { 101 } else { 0 }, tests[0].features.clone());
        assert_eq!(news.last(), Some(&TestNews::End), "{path}: {news:?}");
        let found: Vec<_> =
            news.iter().filter_map(|n| if let TestNews::Result(t) = n { Some(t) } else { None }).collect();
        let mut reported: Vec<_> = found.iter().map(|test| test.name.as_str()).collect();
        reported.sort_unstable();
        assert_eq!(reported, names, "{path}: {news:?}");
        assert!(
            found.iter().all(|t| t.outcome == TestOutcome::Passed && protocol::cargo_group(&t.group) == group),
            "{news:?}"
        );
    }
    let whole = run(&mut interface, "shop · lib", &[], 101);
    let targets: Vec<_> =
        whole.iter().filter_map(|n| if let TestNews::Result(t) = n { Some(&*t.group) } else { None }).collect();
    assert_eq!(targets, ["shop · lib prices"; 4]);
    assert_eq!(run(&mut interface, "shop · lib", &["absent"], 0), [TestNews::End]);
    let missing = run(&mut interface, "shop · lib", &["same", "absent"], 101);
    assert!(missing.ends_with(&[TestNews::Found(1), TestNews::End]), "{missing:?}");
    let custom = run(&mut interface, "shop · test own", &["one"], 0);
    assert!(matches!(&custom[..],[TestNews::Found(1),TestNews::Result(test)] if test.outcome==TestOutcome::NotCounted));
    // A pass in the chosen package cannot complete the other package's unchecked report.
    let other = run(&mut interface, "other · test own", &["one"], 0);
    let [TestNews::Found(1), TestNews::Result(test), rest @ ..] = &other[..] else { panic!("{other:?}") };
    assert_eq!(test.outcome, TestOutcome::Passed);
    assert_eq!(rest, custom);
    for (group, name) in [
        ("shop · test", "one"),
        ("shop · test *", "one"),
        ("shop · bin ..", "one"),
        ("shop · test a/b", "one"),
        ("shop · lib", "--list"),
        ("shop · doc shop", "doc"),
        ("shop · lib", ""),
    ] {
        let scope = TestScope::Cargo { features: vec![], group: group.into(), names: vec![name.into()] };
        assert!(interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Cargo, scope))).is_err());
    }
    #[cfg(any(target_os = "linux", windows))]
    {
        let long = TestScope::Cargo { features: vec![], group: "shop · lib".into(), names: vec!["a".repeat(1 << 20)] };
        let reason = interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Cargo, long))).unwrap_err();
        assert!(
            matches!(reason, protocol::Failure::Failed(ref why) if why.contains("too long for one command")),
            "{reason:?}"
        );
    }
    // Cargo accepts this literal selector even on toolchains that reject the resulting crate name.
    let dotted = TestScope::CargoTarget { group: "shop · test v1.2".into(), features: vec![] };
    let response = interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Cargo, dotted))).unwrap();
    assert!(matches!(response, Response::TestsStarted{command} if command.ends_with(" --test v1.2")));
    interface.wait_for(|e| matches!(e, Event::DebugEnded { .. }));
    interface.end(end);
}

#[test]
fn a_proc_macro_is_a_library_target() {
    let directory = tempfile::Builder::new().prefix("rust derive ").tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let folder = directory.path();
    fs::create_dir(folder.join("src")).unwrap();
    fs::write(
        folder.join("Cargo.toml"),
        "[workspace]\n[package]\nname='derive'\nedition='2024'\n[lib]\nproc-macro=true",
    )
    .unwrap();
    let file = folder.join("src/lib.rs");
    fs::write(&file, "#[test] fn one() {}").unwrap();
    let (mut interface, end) = Interface::with_backend();
    interface.open(folder, true);
    let cases = discover(&mut interface, &file);
    assert_eq!(cases[0].group, "derive · lib");
    let news = run(&mut interface, &cases[0].group, &["one"], 0);
    assert!(
        matches!(&news[..],[TestNews::Found(1),TestNews::Result(test),TestNews::End] if test.outcome==TestOutcome::Passed),
        "{news:?}"
    );
    interface.end(end);
}

#[test]
fn package_ids_with_and_without_the_name_after_the_hash() {
    let directory =
        tempfile::Builder::new().prefix("rust package ids ").tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let folder = directory.path();
    fs::write(folder.join("Cargo.toml"), "[workspace]\nmembers=['twin','renamed']\nexclude=['deps']\nresolver='3'")
        .unwrap();
    for (dir, name) in [("twin", "twin"), ("renamed", "another")] {
        for (path, version) in [(dir.to_owned(), "1.0.0"), (format!("deps/{dir}"), "2.0.0")] {
            let root = folder.join(path);
            fs::create_dir_all(root.join("src")).unwrap();
            let mut manifest = format!("[package]\nname='{name}'\nversion='{version}'\nedition='2024'\n");
            if version == "1.0.0" {
                manifest += &format!("[dependencies]\nother={{package='{name}', path='../deps/{dir}'}}");
            }
            fs::write(root.join("Cargo.toml"), manifest).unwrap();
            fs::write(root.join("src/lib.rs"), "#[test] fn one() {}").unwrap();
        }
    }
    let (mut interface, end) = Interface::with_backend();
    interface.open(folder, true);
    for (dir, name) in [("twin", "twin"), ("renamed", "another")] {
        let cases = discover(&mut interface, &folder.join(dir).join("src/lib.rs"));
        assert_eq!(cases[0].group, format!("{name} · lib"));
        let news = run(&mut interface, &cases[0].group, &["one"], 0);
        assert!(
            matches!(&news[..],[TestNews::Found(1),TestNews::Result(test),TestNews::End] if test.outcome==TestOutcome::Passed),
            "{news:?}"
        );
    }
    interface.end(end);
}
