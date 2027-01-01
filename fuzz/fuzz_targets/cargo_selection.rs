//! Check Cargo target arguments and exact libtest filters without starting either program.
#![no_main]

use backend::cargo_selection;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (u8, &str, Vec<String>)| {
    let (choice, text, names) = input;
    let kind = ["bin", "test", "example"][usize::from(choice) % 3];
    let target = format!("shop · {kind} {text}");
    let literal = !names.is_empty()
        && names
            .iter()
            .all(|name| !name.is_empty() && !name.starts_with(['-', '@']) && !name.contains(char::is_control));
    for group in [text, &target, "shop · lib"] {
        let Ok(args) = cargo_selection(group, None, &[], false) else {
            assert!(cargo_selection(group, Some(&names), &[], false).is_err());
            continue;
        };
        assert_eq!(args.join(" "), format!("--{}", group.split_once(" · ").unwrap().1));
        if let [_, name] = args.as_slice() {
            assert!(!matches!(name.as_str(), "" | "." | "..") && !name.starts_with('-'));
            assert!(name.chars().all(|c| c.is_alphanumeric() || "_.-".contains(c)));
        }
        let selected = cargo_selection(group, Some(&names), &[], false);
        assert_eq!(selected.is_ok(), literal);
        if let Ok(selected) = selected {
            assert_eq!(&selected[..args.len()], args);
            assert_eq!(&selected[args.len()..args.len() + 2], ["--", "--exact"]);
            assert_eq!(&selected[args.len() + 2..], names);
        }
    }
    assert!(cargo_selection(&format!("shop · {kind} {text}*"), None, &[], false).is_err());
    assert!(cargo_selection(&format!("shop · {kind} -{text}"), None, &[], false).is_err());
    for prefix in ["-", "@"] {
        let options = ["one".into(), format!("{prefix}{text}")];
        assert!(cargo_selection("shop · lib", Some(&options), &[], false).is_err());
    }

    if let Ok(args) = cargo_selection("shop · lib", None, &[text.into()], false) {
        assert!(args.len() > 1 && args[1..].iter().all(|arg| arg.starts_with("--features=") && arg.contains('/')));
        assert!(!text.contains(char::is_control));
    }
    // Reach both sides of the Windows limit even with a tiny corpus.
    if choice < 3 {
        let names = ["🦀".repeat(15_998), "a".repeat(usize::from(choice) + 1)];
        assert_eq!(cargo_selection("shop · lib", Some(&names), &[], true).is_ok(), choice <= 1);
    }
});
