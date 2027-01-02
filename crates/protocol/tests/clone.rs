//! Which addresses can be cloned, and which name the new folder gets.

use proptest::prelude::*;
use protocol::{clone_address, project_name};

#[test]
fn an_address_gives_the_name_of_the_folder() {
    for (address, name) in [
        ("https://example.com/ann/shop.git", "shop"),
        ("  https://example.com/ann/shop/ \n", "shop"),
        ("https://token@example.com:8443/shop?a=b#c", "shop"),
        ("https://example.com/shop/.git", "shop"),
        ("https://example.com/a@b/shop", "shop"),
        ("ssh://git@example.com:22/~ann/shop.git", "shop"),
        ("git@example.com:shop.git", "shop"),
        ("git@example.com:ann/My shop.git/", "My shop"),
        ("git@example.com:ann/shop@2", "shop@2"),
        ("git@[::1]:shop.git", "shop"),
        // The user has to choose one.
        ("https://example.com", ""),
        ("https://example.com/..", ""),
        ("git@example.com:/", ""),
    ] {
        assert_eq!(clone_address(address), Ok((address.trim(), name)), "{address}");
    }
}

#[test]
fn other_addresses_are_refused_with_a_reason() {
    let begins = |address: &str, words: &str| {
        let why = clone_address(address).expect_err(address);
        assert!(why.starts_with(words), "{address}: {why}");
    };
    begins(" ", "Paste the address");
    begins(&format!("https://example.com/{}", "a".repeat(1981)), "This address is too long");
    assert!(clone_address(&format!("https://example.com/{}", "a".repeat(1980))).is_ok());
    for address in ["https://example.com/a\tb", "git@example.com:\0", "https://example.com/\u{7f}a"] {
        begins(address, "This address has a character in it that cannot be seen");
    }
    for address in [
        "-",
        "--upload-pack=touch x",
        "ext::sh -c x",
        "ext::sh -c me@example.com:x",
        "file:///home/ann/shop",
        "/home/ann/shop",
        "./me@example.com:shop",
        r"C:\ann\shop",
        r"C:\ann@work:shop",
        "http://example.com/shop",
        "git clone https://example.com/shop",
        "example.com:shop",
        "me@example.com",
        "me@example.com:",
        "@example.com:shop",
        "me@:shop",
        "-oProxyCommand=x@example.com:shop",
        "me@-oProxyCommand=x:shop",
        "me@exam ple.com:shop",
        "https://",
        "https:///shop",
        "https://@example.com/shop",
        "ssh://-oProxyCommand=x/shop",
        "ssh://me@-oProxyCommand=x/a@b",
        "ssh://-oProxyCommand=x@example.com/shop",
    ] {
        begins(address, "Use an address that begins with https:// or ssh://");
    }
    for address in ["https://ann:secret@example.com/shop", "https://:secret@example.com", "ann:secret@example.com:shop"]
    {
        begins(address, "Leave the password out");
    }
}

proptest! {
    /// Whatever signs it has. Git would say it aloud, such as in an error about a server with a strange name.
    #[test]
    fn a_password_is_never_taken(scheme in "https://|ssh://|", user in "[a-z]{0,9}", password in "[^@\\pC]{0,20}@?[^@\\pC]{0,20}") {
        let address = format!("{scheme}{user}:{password}@example.com:22/shop");
        prop_assert!(clone_address(&address).is_err(), "{}", address);
    }

    #[test]
    fn a_name_that_is_taken_can_be_used(typed in "(https://|ssh://|[a-z]{1,5}@)?[a-z@:/.?#\\\\ -]{0,30}") {
        if let Ok((address, name)) = clone_address(&typed) {
            prop_assert_eq!(address, typed.trim());
            prop_assert!(name.is_empty() || project_name(name).is_ok() && address.contains(name));
        }
    }
}
