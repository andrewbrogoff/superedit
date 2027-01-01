//! Read Linux mountinfo to decide whether moving a folder to the trash would take a mount with it.

use std::ffi::OsStr;
use std::io::{self, Write as _};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Whether something is mounted at this path, which is on the mount `own`, or below it. A disk can be mounted twice, and something else only
/// below its other path. So places inside the file systems are compared, and not paths.
pub(super) fn has_mount(path: &Path, own: u64, list: &[u8]) -> io::Result<bool> {
    // The list of the system has some signs as `\040`.
    let mut written = Vec::new();
    for byte in path.as_os_str().as_bytes() {
        if b" \t\n\\".contains(byte) {
            write!(written, "\\{byte:03o}")?;
        } else {
            written.push(*byte);
        }
    }
    let lines = list.split(|byte| *byte == b'\n');
    // Each has a number, that of the mount around it, its device, a folder in the file system there, and the path where that is seen.
    let mounts: Vec<_> = lines
        .filter_map(|line| {
            let mut words = line.split(|byte| *byte == b' ').map(OsStr::from_bytes);
            Some([words.next()?, words.next()?, words.next()?, words.next()?, words.next()?])
        })
        .collect();
    let place = |mount: &OsStr, path: &OsStr| {
        let mount = mounts.iter().find(|words| words[0] == mount)?;
        let below = Path::new(path).strip_prefix(mount[4]).ok()?;
        Some((mount[2], Path::new(mount[3]).join(below)))
    };
    let Some((device, folder)) = place(OsStr::new(&own.to_string()), OsStr::from_bytes(&written)) else {
        return Err(io::Error::other("the system does not say what is mounted there"));
    };
    let mut others = mounts.iter().filter_map(|words| place(words[1], words[4]));
    Ok(others.any(|other| other.0 == device && other.1.starts_with(&folder)))
}
