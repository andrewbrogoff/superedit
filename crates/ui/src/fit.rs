//! Which files somebody means who types a part of a path. "Go to file" lists the best of them.
//!
//! A path fits if it has the typed letters in that order, whatever is between them. So `gtf` finds `go_to_file.rs`.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

/// The list shows no more. Whoever does not find a file among so many types one more letter.
const MOST: usize = 100;

/// What a letter is worth that directly follows the one before it, that starts a word, that is in the name of the file, and that starts
/// this name.
const RUN: i32 = 5;
const WORD: i32 = 4;
const NAME: i32 = 3;
const START: i32 = 5;

/// The best of all paths, the best one first. Those whose whole name was typed come first, and among them the typed path itself. Then come
/// those whose name without its ending was typed. For the others, blanks do not count. If two are equally good, one that was open lately
/// comes first, and then the shorter one.
///
/// A program can have written more before a path. So `typed` has the whole text and then its shorter ends, and the first one that is there
/// counts, or else the whole text. The words before a name can also be a part of the path, so files that they fit come before others with
/// this name.
pub(crate) fn best(typed: &[String], recent: &[String], listed: &[Arc<Vec<String>>]) -> Vec<String> {
    let all = || recent.iter().chain(listed.iter().flat_map(|part| part.iter()));
    let is_there = |typed: &&String| {
        let whole: Vec<char> = typed.chars().map(plain).collect();
        all().any(|path| ends_with(path, &whole))
    };
    let letters_of =
        |text: &str| -> Vec<char> { text.chars().filter(|letter| !letter.is_whitespace()).map(plain).collect() };
    let all_letters = letters_of(&typed[0]);
    let typed = typed.iter().find(is_there).unwrap_or(&typed[0]);
    let letters = letters_of(typed);
    let typed = typed.replace('\\', "/");
    let whole: Vec<char> = typed.chars().map(plain).collect();
    let mut points = Points::default();
    let seen: HashSet<&String> = recent.iter().collect();
    let recent = recent.iter().enumerate();
    let others =
        listed.iter().flat_map(|part| part.iter()).filter(|path| !seen.contains(path)).map(|path| (usize::MAX, path));
    let mut found: Vec<_> = recent
        .chain(others)
        .filter_map(|(age, path)| {
            let worth = points.of(path, &letters)?;
            let stem = Path::new(path).extension().map_or(&path[..], |ending| &path[..path.len() - ending.len() - 1]);
            let name = [path, stem].iter().position(|name| ends_with(name, &whole)).unwrap_or(2);
            let fits_all = name < 2 && points.of(path, &all_letters).is_some(); // For the others it would only take time.
            Some((name, !fits_all, *path != typed, Reverse(worth), age, path.len(), path))
        })
        .collect();
    if found.len() > MOST {
        found.select_nth_unstable(MOST);
        found.truncate(MOST);
    }
    found.sort_unstable();
    found.into_iter().map(|(.., path)| path.clone()).collect()
}

/// Whether these letters are the name of the file, or that and some of the folders before it.
fn ends_with(path: &str, letters: &[char]) -> bool {
    let mut path = path.chars().rev().map(plain);
    letters.iter().rev().all(|letter| path.next() == Some(*letter)) && path.next().is_none_or(|letter| letter == '/')
}

/// Letters count as the same if only their case differs, and so do the two signs between folders.
fn plain(letter: char) -> char {
    if letter == '\\' {
        '/'
    } else if letter.is_ascii() {
        letter.to_ascii_lowercase() // The rest gives the same, but takes much longer.
    } else {
        letter.to_lowercase().next().unwrap_or(letter)
    }
}

/// Kept from one path to the next, because making new lists for each takes time.
#[derive(Default)]
struct Points {
    /// The most points that the first letters can have, for each number of letters that were found.
    anywhere: Vec<i32>,
    /// The same if the last of them is the one that was found last, and where the path goes on behind that.
    newest: Vec<(i32, usize)>,
}

impl Points {
    /// How well a path fits, or `None` if it does not. It gets the most points that any way to find the letters in it gives.
    ///
    /// For `gtf`, `go_to_file` has 29. All three letters are in the name and start a word, which gives 1 + `NAME` + `WORD` = 8 for each, and
    /// the `g` gets `START` too. `xgxtxf` has 12, because its letters are only in the name. `gtf` itself has 13 + 9 + 9 = 31: the last two
    /// start no word, but get `RUN`.
    fn of(&mut self, path: &str, letters: &[char]) -> Option<i32> {
        if letters.len() > path.len() {
            return None; // Such as a long text that was pasted.
        }
        let Self { anywhere, newest } = self;
        anywhere.clear();
        anywhere.resize(letters.len() + 1, 0);
        newest.clear();
        newest.resize(letters.len() + 1, (0, usize::MAX));
        let name = path.rfind('/').map_or(0, |slash| slash + 1);
        let (mut found, mut before) = (0, '/');
        for (index, letter) in path.char_indices() {
            let same = plain(letter);
            // From the last one on, because each needs what was known about the one before it at the letter before this.
            for count in (0..letters.len().min(found + 1)).rev() {
                if letters[count] != same {
                    continue;
                }
                let starts_word = !before.is_alphanumeric() || before.is_lowercase() && letter.is_uppercase();
                let own = 1 + if starts_word { WORD } else { 0 } + if index >= name { NAME } else { 0 };
                let own = own + if index == name { START } else { 0 };
                let (points, end) = newest[count];
                let run = if end == index { points + RUN } else { 0 };
                let points = own + run.max(anywhere[count]);
                newest[count + 1] = (points, index + letter.len_utf8());
                anywhere[count + 1] = points.max(anywhere[count + 1]);
                found = found.max(count + 1);
            }
            before = letter;
        }
        (found == letters.len()).then(|| anywhere[found])
    }
}
