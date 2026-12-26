//! Use rust-analyzer's exact names with Cargo in a virtual workspace. Each package has a test of the same name.

mod support;

use protocol::{
    DebugRequest, Event, LanguageAsk, Place, Request, Response, RustTest, Snapshot, TestNews, TestOutcome, TestRunner,
    TestScope, ToBackend,
};
use std::{fs, path::Path};
use support::{Interface, empty_folder, text_of};
use text::Point;

fn discover(interface: &mut Interface, path: &Path) -> Vec<RustTest> {
    let text = fs::read_to_string(path).unwrap();
    let path = text_of(path);
    interface.send(&ToBackend::Sync(Snapshot { path: path.clone(), version: 1, text }));
    let at = Place { path, version: 1, point: Point { line: 0, utf16: 0 } };
    match interface.ask(Request::Language { at, ask: LanguageAsk::RustTests }) {
        Ok(Response::RustTests(tests)) => tests,
        other => panic!("{other:?}"),
    }
}

fn run(interface: &mut Interface, group: &str, names: &[&str], exit: i32) -> Vec<TestNews> {
    let scope = TestScope::Cargo { group: group.into(), names: names.iter().map(|s| s.to_string()).collect() };
    let response = interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Cargo, scope))).unwrap();
    let Response::TestsStarted { command } = response else { panic!() };
    assert!(
        command.contains("--workspace") && command.ends_with(&format!("-- --exact {}", names.join(" "))),
        "{command}"
    );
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
fn only_the_chosen_target_counts() {
    let folder = empty_folder("rust selection");
    for (path, contents) in [
        ("Cargo.toml", "[workspace]\nmembers=['shop','other']\nresolver='3'"),
        ("other/Cargo.toml", "[package]\nname='other'\nedition='2024'"),
        ("other/src/lib.rs", "#[test] fn same() { panic!() }"),
        (
            "shop/Cargo.toml",
            "[package]\nname='shop'\nedition='2024'\n[lib]\nname='prices'\n[[test]]\nname='own'\nharness=false",
        ),
        ("shop/tests/own.rs", "fn main() {println!(\"custom harness\")}"),
        ("shop/src/lib.rs", "#[test] fn same() {}\n#[path=\"tax.rs\"] mod rate;\n#[test] fn wrong(){ panic!() }"),
        ("shop/src/tax.rs", "#[test] fn r#try() {}\n#[test] fn été() {}"),
        ("shop/tests/cart/main.rs", "mod orders;"),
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
    interface.open(&folder, true);
    for (path, group, names) in [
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
        let news = run(&mut interface, group, names, if names[0] == "same" { 101 } else { 0 });
        assert_eq!(news.last(), Some(&TestNews::End), "{path}: {news:?}");
        let found: Vec<_> =
            news.iter().filter_map(|n| if let TestNews::Result(t) = n { Some(t) } else { None }).collect();
        assert_eq!(found.len(), names.len(), "{news:?}");
        assert!(
            found.iter().all(|t| t.outcome == TestOutcome::Passed
                && protocol::cargo_group(&t.group) == group
                && names.contains(&t.name.as_str())),
            "{news:?}"
        );
    }
    assert_eq!(run(&mut interface, "shop · lib", &["absent"], 0), [TestNews::End]);
    let missing = run(&mut interface, "shop · lib", &["same", "absent"], 101);
    assert!(missing.ends_with(&[TestNews::Found(1), TestNews::End]), "{missing:?}");
    let custom = run(&mut interface, "shop · test own", &["one"], 0);
    assert!(matches!(&custom[..],[TestNews::Found(1),TestNews::Result(test)] if test.outcome==TestOutcome::NotCounted));
    for (group, name) in
        [("shop · test *", "one"), ("shop · lib", "--list"), ("shop · doc shop", "doc"), ("shop · lib", "")]
    {
        let scope = TestScope::Cargo { group: group.into(), names: vec![name.into()] };
        assert!(interface.ask(Request::Debug(DebugRequest::RunTests(TestRunner::Cargo, scope))).is_err());
    }
    interface.end(end);
}
