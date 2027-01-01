//! Searches the text of all files of a folder, for the Search panel.
//!
//! The files are those of `walk`, in its order, and their lines are sent in that order too. So the list in the window only grows at its
//! end, and the line that the user has chosen stays where it is. Reading takes most of the time, so [`WORKERS`] threads do it: the
//! files are dealt out to them in turn, and their answers are taken in the same turn.
//!
//! Nothing piles up. Each thread holds one file and one answer, and the thread that sends waits if the interface is slow to read.

use crate::files::{failed, open_regular, to_unicode};
use crate::walk::{file_in, walker};
use ignore::overrides::{Override, OverrideBuilder};
use protocol::{Event, Failure, FileMatches, MOST_FOUND_BYTES, MOST_FOUND_LINES, Response, ToUi};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use std::{mem, thread};
use text::{MAX_BYTES, Match, Pattern, Query};

const WORKERS: usize = 4;

/// How many bytes of lines go into one message, which has at most 256 KiB. Other answers get their turn between two of them.
const PART: usize = 255 << 10;

/// A file and its list in a message, without the path and the lines: `{"path":,"lines":[]},`.
const AROUND_FILE: usize = 21;

/// Lines that do not fill a message wait this long for more, so the window draws a few times and not for every file. A full message
/// is sent at once.
const INTERVAL: Duration = Duration::from_millis(100);

/// A zero byte this near the start means that the file is no text, and the rest is not read.
const START: u64 = 8 << 10;

/// Keeps the search going. Dropping it ends the search, which then answers `Stale`.
pub type Handle = Arc<()>;

/// Sends the lines that `query` finds below `folder` in some [`Event::Found`], and then answers request `id`.
pub fn start(
    id: u64,
    folder: String,
    query: Query,
    only: String,
    unsaved: Vec<String>,
    send: SyncSender<ToUi>,
) -> Handle {
    let handle = Handle::default();
    let wanted = Arc::downgrade(&handle);
    thread::spawn(move || {
        let mut search = Search { id, wanted, send, part: Vec::new(), part_bytes: 0, next_part: Instant::now() };
        let result = search.run(&folder, &query, &only, &unsaved);
        let _ = search.send.send(ToUi::Response { id, result });
    });
    handle
}

struct Search {
    id: u64,
    /// Whether somebody still holds the [`Handle`].
    wanted: Weak<()>,
    send: SyncSender<ToUi>,
    /// The files for the next message, their size in it, and when it may be sent.
    part: Vec<FileMatches>,
    part_bytes: usize,
    next_part: Instant,
}

impl Search {
    /// It ends in one of three ways: the files run out, the lines reach a limit, which the answer calls `more`, or nobody holds the
    /// [`Handle`] any more, which is answered with `Stale`.
    fn run(&mut self, folder: &str, query: &Query, only: &str, unsaved: &[String]) -> Result<Response, Failure> {
        let (mut left_out, mut more) = (BTreeMap::new(), false);
        if query.text.is_empty() {
            return Ok(Response::Searched { left_out: Vec::new(), unread: 0, more });
        }
        let pattern = Pattern::new(query).map_err(Failure::Unsupported)?;
        let only = only_in(folder, only)?;
        fs::read_dir(folder).map_err(|error| failed(folder, error))?;
        let is_unsaved = |name: &String| unsaved.contains(name);
        // Set at the limit, so that no thread goes on with a large file.
        let is_over = AtomicBool::new(false);
        let wanted = self.wanted.clone();
        let goes_on = || wanted.strong_count() > 0 && !is_over.load(Relaxed);
        let unread = AtomicU32::new(0);
        let files = walker(Path::new(folder), None, |_| true).take_while(|_| goes_on()).filter_map(|entry| {
            // An error that names no folder counts, like a folder that holds everything.
            let count = |unread_folder: PathBuf| {
                let inside = unread_folder.strip_prefix(folder).unwrap_or(Path::new(""));
                unread.fetch_add(u32::from(only.may_take_below(inside)), Relaxed);
            };
            let entry = entry.map_err(count).ok()?;
            let name = file_in(Path::new(folder), &entry)?;
            only.takes(&name).then(|| (name, entry.into_path()))
        });
        thread::scope(|scope| {
            let (mut jobs, mut answers) = (Vec::new(), Vec::new());
            for _ in 0..WORKERS {
                let (job, work) = mpsc::sync_channel::<(String, PathBuf)>(1);
                let (answer, found) = mpsc::sync_channel(1);
                jobs.push(job);
                answers.push(found);
                let pattern = &pattern;
                scope.spawn(move || {
                    for (name, path) in work {
                        let found = if is_unsaved(&name) { Ok(Vec::new()) } else { look_in(&path, pattern, &goes_on) };
                        if answer.send((name, found)).is_err() {
                            break;
                        }
                    }
                });
            }
            // Sending fails once the search is over, because the threads have ended.
            scope.spawn(move || files.zip((0..WORKERS).cycle()).all(|(file, turn)| jobs[turn].send(file).is_ok()));
            let (mut lines, mut bytes) = (0, 0);
            for turn in (0..WORKERS).cycle() {
                let Some((name, found)) = self.next(&answers[turn]).filter(|_| goes_on()) else { break };
                let found = found.unwrap_or_else(|reason| {
                    *left_out.entry(reason).or_default() += 1;
                    Vec::new()
                });
                let mut size = bytes + name.len();
                let fits = |line: &&Match| {
                    size += line.text.len();
                    size <= MOST_FOUND_BYTES
                };
                let count = found.iter().take(MOST_FOUND_LINES - lines).take_while(fits).count();
                more = count < found.len();
                is_over.store(more, Relaxed);
                if count > 0 {
                    (lines, bytes) = (lines + count, size);
                }
                if count > 0 || is_unsaved(&name) {
                    self.add(name, found.into_iter().take(count));
                }
            }
            drop(answers); // So that a thread which waits to give its answer ends too.
        });
        if self.wanted.strong_count() == 0 {
            return Err(Failure::Stale);
        }
        self.send_part();
        Ok(Response::Searched {
            left_out: left_out.into_iter().map(|(reason, count)| (reason.into(), count)).collect(),
            unread: unread.into_inner(),
            more,
        })
    }

    /// Waits for what one thread has found in its next file, and sends the lines that are due. `None` after the last file.
    fn next<Answer>(&mut self, answer: &mpsc::Receiver<Answer>) -> Option<Answer> {
        loop {
            let now = Instant::now();
            if now >= self.next_part {
                self.send_part();
            }
            let wait = if self.part.is_empty() { Duration::MAX } else { self.next_part.saturating_duration_since(now) };
            match answer.recv_timeout(wait) {
                Ok(found) => return Some(found),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// Adds the lines of a file, or a file without lines, which the interface searches itself.
    fn add(&mut self, path: String, lines: impl Iterator<Item = Match>) {
        let size_of_name = size(serde_json::to_string(&path)) + AROUND_FILE;
        let mut file = FileMatches { path: path.clone(), lines: Vec::new() };
        let mut file_bytes = size_of_name;
        for line in lines {
            let size_of_line = size(serde_json::to_string(&line));
            if self.part_bytes + file_bytes + size_of_line > PART {
                if !file.lines.is_empty() {
                    self.part.push(FileMatches { path: path.clone(), lines: mem::take(&mut file.lines) });
                }
                self.send_part();
                file_bytes = size_of_name;
            }
            file_bytes += size_of_line;
            file.lines.push(line);
        }
        self.part_bytes += file_bytes;
        self.part.push(file);
    }

    fn send_part(&mut self) {
        self.part_bytes = 0;
        let files = mem::take(&mut self.part);
        if !files.is_empty() {
            let _ = self.send.send(ToUi::Event(Event::Found { id: self.id, files }));
            self.next_part = Instant::now() + INTERVAL;
        }
    }
}

/// How many bytes something takes in a message, with the comma. A single character can need six bytes there.
fn size(json: serde_json::Result<String>) -> usize {
    json.map_or(0, |json| json.len() + 1)
}

/// What "Only in" lets in.
#[derive(Debug)]
pub struct Only {
    patterns: Override,
    /// The paths that were meant letter for letter, if nothing else lets files in. Then no other folder holds what is wanted.
    places: Option<Vec<String>>,
}

impl Only {
    /// Whether this file is searched. Its path counts from the searched folder on.
    pub fn takes(&self, file: &str) -> bool {
        !self.patterns.matched(file, false).is_ignore()
    }

    /// Whether files below this folder would be searched. A pattern such as `*.rs` can fit a file anywhere.
    pub fn may_take_below(&self, folder: &Path) -> bool {
        let is_near = |place: &String| folder.starts_with(place) || Path::new(place).starts_with(folder);
        // The folder itself is asked, and no made-up name in it: `!_*` would fit such a name and nothing that is there.
        // The searched folder has no name in here, and `!*/` would fit even that.
        let is_left_out = !folder.as_os_str().is_empty() && self.patterns.matched(folder, true).is_ignore();
        !is_left_out && self.places.as_ref().is_none_or(|places| places.iter().any(is_near))
    }
}

/// Reads "Only in" as the `ignore` crate reads the patterns of a command line: those with `!` leave paths out, and if there are
/// others, only what fits one of them is searched. A typed `\` is a `/`, and a name also stands for all that is in a folder of that
/// name: `src` and `src/` are folders. But as with `rg -g '*.rs'`, a `*` in the last part names files and no folder `lit.rs`, unless
/// a `/` ends the pattern, which then names folders only. That is so for what is searched: `!build-*` leaves out such folders with
/// all that is in them.
///
/// What starts with `/` and is there below the folder is meant letter for letter. The tree gives such a path, and a folder can be
/// named `[id]`, `{x}`, `!top` or `a, b`.
pub fn only_in(folder: &str, only: &str) -> Result<Only, Failure> {
    let is_there = |typed: &str| typed.strip_prefix('/').is_some_and(|path| Path::new(folder).join(path).exists());
    let only = only.trim();
    let is_path = |field: &str| {
        let field = field.trim();
        is_there(field.strip_prefix('!').unwrap_or(field))
    };
    let mut typed = Vec::new();
    let mut start = 0;
    let mut depth = 0;
    if !is_path(only) {
        for (at, sign) in only.char_indices() {
            match sign {
                '{' => depth += 1,
                '}' => depth -= 1,
                // A comma in `*.{ts,tsx}` is part of the pattern, but braces in an existing path are literal.
                ',' if depth == 0 || is_path(&only[start..at]) => {
                    typed.push(&only[start..at]);
                    start = at + 1;
                    depth = 0;
                }
                _ => {}
            }
        }
    }
    typed.push(&only[start..]);
    let mut typed: Vec<_> =
        typed.iter().map(|typed| typed.trim()).map(|typed| (typed.starts_with('!'), typed)).collect();
    // The last pattern that fits a path decides, and what is left out stays out wherever it was typed.
    typed.sort_by_key(|(leaves_out, _)| *leaves_out);
    let mut patterns = OverrideBuilder::new(folder);
    let (mut places, mut fits_anywhere) = (Vec::new(), false);
    for (leaves_out, typed) in typed {
        let (not, typed) = if leaves_out { ("!", &typed[1..]) } else { ("", typed) };
        // As a shell completes it.
        let typed = typed.strip_prefix("./").map_or(typed.into(), |rest| format!("/{rest}"));
        let is_literal = is_there(&typed);
        let typed = typed.replace(if is_literal { MAIN_SEPARATOR } else { '\\' }, "/");
        let names_files = !is_literal && !leaves_out && typed.rsplit('/').next().is_some_and(|last| last.contains('*'));
        let path = typed.trim_end_matches('/');
        if path.is_empty() {
            continue;
        }
        match is_literal {
            true if !leaves_out => {
                let place = Path::new(folder).join(path.trim_start_matches('/'));
                let is_link = |above: &Path| above.is_symlink() && above.is_dir();
                if place.ancestors().take_while(|above| *above != Path::new(folder)).any(is_link) {
                    return Err(Failure::Unsupported(BEHIND_LINK.into()));
                }
                places.push(path.trim_start_matches('/').to_string());
            }
            _ => fits_anywhere |= !leaves_out,
        }
        let path = if is_literal { literal(path) } else { path.into() };
        // With a `/` in it, a pattern counts from the searched folder on, and otherwise in every folder.
        let inside = if path.contains('/') { format!("{not}{path}/**") } else { format!("{not}**/{path}/**") };
        // With a `/` at its end, it fits folders alone. `may_take_below` asks for a folder that is not read.
        let name = format!("{not}{path}{}", if typed.ends_with('/') { "/" } else { "" });
        for mut pattern in [name].into_iter().chain((!names_files).then_some(inside)) {
            // The matcher reads a leading # as a comment.
            if pattern.starts_with('#') {
                pattern.insert(0, '\\');
            }
            let wrong = |error| Failure::Unsupported(format!("\u{201c}Only in\u{201d} cannot be read: {error}"));
            patterns.add(&pattern).map_err(wrong)?;
        }
    }
    let patterns = patterns.build().map_err(|error| Failure::Unsupported(error.to_string()))?;
    Ok(Only { patterns, places: (!fits_anywhere && !places.is_empty()).then_some(places) })
}

/// The walk follows no link to a folder, so that it finds no file twice and never goes in a circle. Without this, the user
/// who chose such a folder in the tree would only see that nothing was found.
const BEHIND_LINK: &str =
    "\u{201c}Only in\u{201d} names a link to a folder, and what is behind such a link is not searched.";

/// A pattern that fits this path and nothing else.
fn literal(path: &str) -> String {
    let with_sign = |sign: char| r"\*?[]{}".contains(sign).then_some('\\').into_iter().chain([sign]);
    path.chars().flat_map(with_sign).collect()
}

/// The lines of one file, up to the limit and one more, or why it is not searched. It ends early if the search does not go on.
fn look_in(path: &Path, pattern: &Pattern, goes_on: &impl Fn() -> bool) -> Result<Vec<Match>, &'static str> {
    let read = || -> io::Result<Vec<u8>> {
        // One byte more than a document may have shows that the file is too large.
        let mut file = open_regular(path, OpenOptions::new().read(true))?.take(MAX_BYTES as u64 + 1);
        let mut bytes = Vec::new();
        file.by_ref().take(START).read_to_end(&mut bytes)?;
        if !bytes.contains(&0) {
            file.read_to_end(&mut bytes)?;
        }
        Ok(bytes)
    };
    let text = match read() {
        // Such as one that another program has just deleted.
        Err(_) => return Err("could not be read"),
        Ok(bytes) if bytes.len() > MAX_BYTES => return Err("larger than 8 MiB"),
        // What cannot be opened is not searched either.
        Ok(bytes) => to_unicode(bytes).map_err(|_| "not text in UTF-8")?,
    };
    Ok(pattern.lines(&text, goes_on).take(MOST_FOUND_LINES + 1).collect())
}
