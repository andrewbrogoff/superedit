//! Turns file paths into the addresses that language servers use, and back.
//!
//! `/home/me/a b.py` is `file:///home/me/a%20b.py`, and on Windows `C:\a b.py` is `file:///C:/a%20b.py`.
//! Servers write the same address in different ways, such as `file:///c%3A/a%20b.py`. Turning an address into a path and
//! back gives our own spelling, so two addresses of one file can be compared.
//!
//! The `url` crate only knows the rules of the system it was built for. This module takes the system as an argument,
//! so the Windows rules are tested everywhere.

use std::fmt::Write;

/// Whose rules for paths to follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    /// Linux and macOS: `/folder/file`.
    Unix,
    /// `C:\folder\file`, or `\\server\share\file` on a network.
    Windows,
}

/// The system this program runs on.
pub const HERE: System = if cfg!(windows) { System::Windows } else { System::Unix };

/// Makes the address of an absolute path. Returns `None` for any other path.
pub fn from_path(path: &str, system: System) -> Option<String> {
    let location = match system {
        System::Unix => path.starts_with('/').then(|| path.to_owned())?,
        System::Windows => {
            let path = path.replace('\\', "/");
            match path.strip_prefix("//") {
                Some(network) => is_network(network).then(|| network.to_owned())?,
                None => format!("/{}", with_large_drive_letter(&path)?),
            }
        }
    };
    Some(format!("file://{}", encode(&location)))
}

/// Finds the path an address stands for. Returns `None` if it is not the address of a file.
pub fn to_path(address: &str, system: System) -> Option<String> {
    let address = address.strip_prefix("file://")?;
    let (host, path) = address.split_at(address.find('/')?);
    let (host, path) = (decode(host)?, decode(path)?);
    match system {
        System::Unix => host.is_empty().then_some(path),
        System::Windows if host.is_empty() => Some(with_large_drive_letter(&path[1..])?.replace('/', "\\")),
        System::Windows => {
            let network = format!("{host}{path}").replace('\\', "/");
            is_network(&network).then(|| format!("//{network}").replace('/', "\\"))
        }
    }
}

/// Tells `server/share` from the special paths of Windows, which start with `\\?\` or `\\.\`.
fn is_network(path: &str) -> bool {
    path.split_once('/').is_some_and(|(server, _)| !matches!(server, "" | "?" | "."))
}

/// Windows ignores the case of the drive letter, and servers change it. Returns `None` if there is no drive.
fn with_large_drive_letter(path: &str) -> Option<String> {
    let (drive, rest) = path.split_once(":/")?;
    (drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic())
        .then(|| format!("{}:/{rest}", drive.to_ascii_uppercase()))
}

/// Replaces every byte that has a meaning in addresses, or is not plain ASCII, by `%` and its number.
fn encode(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(char::from(byte));
            }
            _ => write!(encoded, "%{byte:02X}").expect("writing to a string cannot fail"),
        }
    }
    encoded
}

/// Undoes [`encode`]. Returns `None` if a `%` has no number after it, or if the result is not valid Unicode.
fn decode(text: &str) -> Option<String> {
    let mut parts = text.split('%');
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for part in parts {
        bytes.push(u8::from_str_radix(part.get(..2)?, 16).ok()?);
        bytes.extend_from_slice(&part.as_bytes()[2..]);
    }
    String::from_utf8(bytes).ok()
}
