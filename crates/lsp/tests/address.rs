//! File addresses. The rules of both kinds of system are tested on every system.

use lsp::address::{HERE, System, from_path, to_path};
use proptest::prelude::*;

/// Names with the characters that are special in addresses or on some system.
fn names() -> impl Strategy<Value = String> {
    prop::collection::vec("[a-zA-Z%#?:&+ .é😀~|-]{1,6}", 1..5).prop_map(|names| names.join("/"))
}

proptest! {
    #[test]
    fn a_path_survives_the_way_to_an_address_and_back(names in names(), drive in "[A-Z]", server in "[a-z][a-z0-9.-]{0,9}") {
        let windows_names = names.replace('/', "\\");
        for (path, system) in [
            (format!("/{names}"), System::Unix),
            (format!("{drive}:\\{windows_names}"), System::Windows),
            (format!("\\\\{server}\\share\\{windows_names}"), System::Windows),
        ] {
            let address = from_path(&path, system).unwrap();
            prop_assert!(address.is_ascii() && !address.contains(['#', '?', ' ', '\\']), "{}", address);
            prop_assert_eq!(to_path(&address, system), Some(path));
        }
    }

    /// The `url` crate follows the rules of the system it runs on, so CI compares each system's rules on that system.
    #[test]
    fn the_url_crate_agrees(names in "[a-zA-Z%#?& é😀~+-]{2,9}(/[a-zA-Z%#?& é😀~+-]{2,9}){0,3}") {
        let path = if cfg!(windows) { format!("C:\\{}", names.replace('/', "\\")) } else { format!("/{names}") };
        let theirs = url::Url::from_file_path(&path).unwrap();
        prop_assert_eq!(to_path(theirs.as_str(), HERE), Some(path.clone()));
        let ours = url::Url::parse(&from_path(&path, HERE).unwrap()).unwrap();
        prop_assert_eq!(ours.to_file_path().unwrap(), std::path::PathBuf::from(path));
    }
}

#[test]
fn servers_may_spell_an_address_in_their_own_way() {
    for (address, system, path) in [
        ("file:///c%3A/a%20b.py", System::Windows, r"C:\a b.py"),
        ("file:///C:/a%20b.py", System::Windows, r"C:\a b.py"),
        ("file:///d:/a%23b/%C3%A9", System::Windows, r"D:\a#b\é"),
        ("file://server/share/a%20b.py", System::Windows, r"\\server\share\a b.py"),
        ("file:///home/%61%2e%70y", System::Unix, "/home/a.py"),
        ("file:///c%3A/x", System::Unix, "/c:/x"),
    ] {
        assert_eq!(to_path(address, system).as_deref(), Some(path), "{address}");
    }
}

#[test]
fn the_drive_letter_is_the_same_in_every_address_of_a_file() {
    assert_eq!(from_path(r"c:\a.py", System::Windows), from_path(r"C:\a.py", System::Windows));
    assert_eq!(from_path("c:/a.py", System::Windows).as_deref(), Some("file:///C:/a.py"));
}

#[test]
fn what_is_not_an_absolute_file_path_has_no_address() {
    for path in ["", "a.py", "./a.py", r"C:\a.py"] {
        assert_eq!(from_path(path, System::Unix), None, "{path}");
    }
    for path in
        ["", "a.py", "/a.py", "C:a.py", "CC:/a.py", "1:/a.py", r"\\server", r"\\?\C:\a.py", r"\\.\COM1\x", r"\\\a\b"]
    {
        assert_eq!(from_path(path, System::Windows), None, "{path}");
    }
}

#[test]
fn what_is_not_a_file_address_has_no_path() {
    for address in
        ["", "/a.py", "http://server/a.py", "bundled:///a.d.ts", "file://", "file:///%", "file:///%zz", "file:///%FF"]
    {
        assert_eq!(to_path(address, System::Unix), None, "{address}");
        assert_eq!(to_path(address, System::Windows), None, "{address}");
    }
    assert_eq!(to_path("file://server/a.py", System::Unix), None);
    for address in ["file:///home/a.py", "file://.//#", r"file://\/_", "file://%3F/C:/a.py"] {
        assert_eq!(to_path(address, System::Windows), None, "{address}");
    }
}
