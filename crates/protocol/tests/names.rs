//! The tree and the file worker agree on which names can be made on every system.

use std::path::Path;

#[test]
fn a_name_stays_inside_the_folder_and_can_be_used_on_windows() {
    let root = Path::new("project");
    let check = |name: &str| protocol::tree_path(root, &root.join(name)).map(Path::to_owned);
    for name in ["", "..", "dir/../a", "a.", "x ", "con.txt", "COM1", "lpt².ini", "a:b", "a?", "a\x1f"] {
        assert!(check(name).is_err(), "{name:?}");
    }
    for name in ["COM10.rs", "a b/.gitignore", "auxiliary", "lpt", "x/你好"] {
        assert_eq!(check(name).unwrap(), Path::new(name));
    }
    assert!(protocol::tree_path(root, Path::new("project2/a")).is_err());
}
