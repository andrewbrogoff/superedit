//! Arguments of a program as the user types them, compared with what a real shell makes of the same line.

use proptest::prelude::*;
use text::split_arguments;

fn split(text: &str) -> Vec<String> {
    split_arguments(text, true).unwrap()
}

#[test]
fn quotes_and_backslashes_hold_an_argument_together() {
    assert_eq!(split(r#"--name "two words"  -v"#), ["--name", "two words", "-v"]);
    assert_eq!(split(r#"a\ b --x='1 "2"' "" \" "\"\a""#), ["a b", "--x=1 \"2\"", "", "\"", "\"\\a"]);
    assert_eq!(split("$HOME ~ *.py ; rm $(x) # no"), ["$HOME", "~", "*.py", ";", "rm", "$(x)", "#", "no"]);
    assert_eq!(split(r#""\$HOME \`""#), ["$HOME `"]);
    assert!(split(" \t ").is_empty());
}

#[test]
fn a_path_of_windows_keeps_its_backslashes() {
    let typed = r#"C:\new\table "C:\My files\" '"'"#;
    assert_eq!(split_arguments(typed, false).unwrap(), [r"C:\new\table", r"C:\My files\", "\""]);
}

#[test]
fn a_quote_that_stays_open_is_named() {
    assert_eq!(split_arguments("-m 'it", true), Err('\''));
    assert_eq!(split_arguments("it's \"", true), Err('\''));
    assert_eq!(split_arguments(r#"a "b\""#, true), Err('"'));
    assert_eq!(split_arguments(r#"a "b\""#, false), Ok(vec!["a".into(), r"b\".into()]));
}

proptest! {
    #[test]
    fn arguments_that_are_written_out_are_read_again(arguments: Vec<String>, has_escapes: bool) {
        let written = |argument: &String| format!("'{}'", argument.replace('\'', r#"'"'"'"#));
        let text = arguments.iter().map(written).collect::<Vec<_>>().join(" ");
        prop_assert_eq!(split_arguments(&text, has_escapes), Ok(arguments));
    }
}

/// Only signs that mean the same to both. A shell would run or replace the others.
#[cfg(unix)]
#[test]
fn a_shell_reads_the_same() {
    use proptest::test_runner::{Config, TestRunner};
    let config = Config { failure_persistence: None, ..Config::default() };
    let mut runner = TestRunner::new(config);
    let text = r#"[ab \t"'\\é-]{0,16}"#;
    let result = runner.run(&text, |text| {
        let script = format!("for one in {text}\ndo printf '%s\\0' \"$one\"; done");
        let shell = std::process::Command::new("sh").args(["-c", &script]).output().unwrap();
        let read = String::from_utf8(shell.stdout).unwrap();
        // An open quote takes in the rest of the script, which is an error in the shell too. So is a backslash before the line's end.
        match split_arguments(&text, true) {
            Ok(arguments) if (text.len() - text.trim_end_matches('\\').len()).is_multiple_of(2) => {
                prop_assert!(shell.status.success());
                let read: Vec<_> = read.split_terminator('\0').collect();
                prop_assert_eq!(arguments, read);
            }
            Ok(_) => {}
            Err(_) => prop_assert!(!shell.status.success()),
        }
        Ok(())
    });
    result.unwrap();
}
