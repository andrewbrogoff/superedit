//! Places in files, as compilers write them.

use text::{place, split_place};

#[test]
fn a_place_is_read_from_the_end_of_a_path() {
    for (text, path, expected) in [
        ("main.rs", "main.rs", None),
        ("main.rs:12", "main.rs", Some((12, 1))),
        ("main.rs:12:5", "main.rs", Some((12, 5))),
        ("main.rs:12:5 - error", "main.rs", Some((12, 5))),
        ("main.rs: 12 ", "main.rs", Some((12, 1))),
        (r"C:\a.rs:12", r"C:\a.rs", Some((12, 1))),
        ("error: main.rs:12:", "error: main.rs", Some((12, 1))),
        ("main.rs:12a", "main.rs:12a", None),
        ("main.rs:1２", "main.rs:1２", None),
        (":7", "", Some((7, 1))),
        ("a:", "a:", None),
        ("a:99999999999999999999999:3", "a", Some((usize::MAX, 3))),
    ] {
        assert_eq!(split_place(text), (path, expected), "{text}");
    }
    assert_eq!(place("12:5"), Some((12, 5)));
    assert_eq!(place("main.rs:12"), None);
}
