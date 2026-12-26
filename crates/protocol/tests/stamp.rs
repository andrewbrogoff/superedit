//! Stamps are compared across restarts and releases, so they must match the published method, not just themselves.

use protocol::Stamp;

#[test]
fn matches_the_published_fnv_1a_values() {
    // From the test list of the method's authors: http://www.isthe.com/chongo/tech/comp/fnv/
    for (content, expected) in
        [("", 0xcbf2_9ce4_8422_2325_u64), ("a", 0xaf63_dc4c_8601_ec8c), ("foobar", 0x8594_4171_f739_67e8)]
    {
        let stamp = Stamp::of(content.as_bytes());
        assert_eq!(serde_json::to_string(&stamp).unwrap(), expected.to_string(), "stamp of {content:?}");
        assert_eq!(format!("{stamp:016x}"), format!("{expected:016x}"));
    }
}

/// A save must not go where the user never looked: a file that became a link to another one has changed, even with the same content.
#[cfg(unix)]
#[test]
fn the_stamp_of_a_file_behind_a_link_says_where_the_file_really_is() {
    use std::os::unix::fs::symlink;
    use std::{fs, path::Path};
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stamp");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(folder.join("real")).unwrap();
    let folder = folder.canonicalize().unwrap();
    for name in ["one", "two", "real/one"] {
        fs::write(folder.join(name), "same").unwrap();
    }
    symlink("real", folder.join("linked")).unwrap();
    let of = |name: &str| Stamp::of_file(&folder.join(name), b"same");
    let link_to = |target: &str| {
        let _ = fs::remove_file(folder.join("link"));
        symlink(target, folder.join("link")).unwrap();
        of("link")
    };
    // Without a link, also for a file that is not there yet, it is the stamp of the content, as it always was.
    assert_eq!([of("one"), of("two"), of("real/one"), of("new")], [Stamp::of(b"same"); 4]);
    let places = [link_to("one"), link_to("two"), link_to("gone"), of("linked/one"), of("one")];
    for (index, place) in places.iter().enumerate() {
        assert!(!places[..index].contains(place), "the place {index} has the stamp of another one");
    }
    assert_eq!(link_to("one"), places[0], "the same place is the same stamp");
}
