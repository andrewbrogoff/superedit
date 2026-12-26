//! Reads files and folders for the interface.
//!
//! Any path is allowed, trusted or not and inside the open folder or not: "go to definition" often leads to a library elsewhere.

use protocol::{Entry, Failure, RealPlace, Response, Stamp};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;
use text::MAX_BYTES;

/// Lists a folder: folders first, then files, each by name.
pub fn read_dir(path: &str) -> Result<Response, Failure> {
    let folder = exact(path)?;
    let list = || -> io::Result<Vec<Entry>> {
        fs::read_dir(folder)?
            .map(|item| {
                let item = item?;
                // A name that is not Unicode is shown with replacement marks. `exact` explains it if the user opens the file.
                let name = item.file_name().to_string_lossy().into_owned();
                // This follows links, so a link to a folder can be opened like a folder.
                Ok(Entry { name, is_dir: item.path().is_dir() })
            })
            .collect()
    };
    let mut entries = list().map_err(|error| failed(path, error))?;
    entries.sort_by_cached_key(|entry| (!entry.is_dir, entry.name.clone()));
    Ok(Response::Entries(entries))
}

/// Reads a text file, or the start of a large one. It also says whether a link leads to it from the folder that the user trusts.
pub fn read_file(path: &str, trusted_folder: Option<&Path>) -> Result<Response, Failure> {
    let file = exact(path)?;
    let (bytes, stamp) = read_with_stamp(file).map_err(|error| failed(path, error))?;
    let through_link = trusted_folder.is_some_and(|folder| {
        file.starts_with(folder) && file.ancestors().take_while(|part| *part != folder).any(Path::is_symlink)
    });
    text_of(bytes, stamp, through_link)
}

/// The same for a file that was opened without following a link.
pub fn read_text(path: &str, input: File) -> Result<Response, Failure> {
    let bytes = first_bytes(input).map_err(|error| failed(path, error))?;
    let stamp = Stamp::of(&bytes);
    text_of(bytes, stamp, false)
}

fn text_of(mut bytes: Vec<u8>, stamp: Stamp, through_link: bool) -> Result<Response, Failure> {
    let is_whole = bytes.len() <= MAX_BYTES;
    if !is_whole {
        bytes.truncate(MAX_BYTES);
        // The end may be in the middle of a character. Bytes that are wrong anywhere else stay, and are refused below.
        if let Err(error) = str::from_utf8(&bytes)
            && error.error_len().is_none()
        {
            bytes.truncate(error.valid_up_to());
        }
    }
    let text = to_unicode(bytes)?;
    Ok(if is_whole { Response::File { text, stamp, through_link } } else { Response::Start { text, stamp } })
}

/// Gives the text in these bytes, or says why there is none.
pub fn to_unicode(bytes: Vec<u8>) -> Result<String, Failure> {
    // Zeros are valid in UTF-8, but no text has them. Windows often writes text in UTF-16, which is full of them and starts with a mark.
    let is_utf_16 = bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff");
    if bytes.contains(&0) && !is_utf_16 {
        return Err(Failure::Unsupported(
            "it looks like data, such as a picture or a program, and not like text".into(),
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| Failure::Unsupported("it is not text in UTF-8, the only encoding that superedit can read".into()))
}

/// Reads the start of a file in the place where it really is, and makes its stamp from that place: see [`RealPlace`].
pub fn read_with_stamp(path: &Path) -> io::Result<(Vec<u8>, Stamp)> {
    let place = RealPlace::of(path)?;
    let bytes = read_start(&place.path)?;
    let stamp = Stamp::of_file(&place, &bytes);
    Ok((bytes, stamp))
}

/// Reads a file, but at most one byte more than a document may have.
///
/// That byte shows that the file is too large, and no huge file fills the memory.
pub fn read_start(path: &Path) -> io::Result<Vec<u8>> {
    first_bytes(open_regular(path, OpenOptions::new().read(true))?)
}

fn first_bytes(file: File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Opens a normal file. Opening a pipe or a device could wait forever, so those are refused.
pub fn open_regular(path: &Path, options: &OpenOptions) -> io::Result<File> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("this is not a normal file"));
    }
    options.open(path)
}

/// The file or folder that the user chose, which every request from the tree has to pass.
///
/// A name that is not Unicode arrives with replacement marks. Another file can really have the name with the marks, and it would be the
/// wrong one. Both look the same, so neither can be used.
pub fn exact(path: &str) -> Result<&Path, Failure> {
    if path.contains(char::REPLACEMENT_CHARACTER) {
        return Err(Failure::Unsupported(format!("{path}: a name that is not valid Unicode cannot be used")));
    }
    Ok(Path::new(path))
}

/// Explains to the user why working with `path` failed.
pub fn failed(path: &str, error: io::Error) -> Failure {
    Failure::Failed(format!("{path}: {error}"))
}
