//! Which files somebody means who types a part of a path. "Go to file" lists the best of them.
//!
//! A path fits if it has the typed letters in that order, whatever is between them. So `gtf` finds `go_to_file.rs`.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;

/// The list shows no more. Whoever does not find a file among so many types one more letter.
const MOST: usize = 100;

/// What a letter is worth that directly follows the one before it, that starts a word, and that is in the name of the file.
const RUN: i32 = 5;
const WORD: i32 = 4;
const NAME: i32 = 3;

/// The best of all paths, the best one first. If two are equally good, one that was open lately comes first, and then the shorter one.
pub(crate) fn best(letters: &str, recent: &[String], listed: &[Arc<Vec<String>>]) -> Vec<String> {
    let letters: Vec<char> = letters.chars().map(plain).collect();
    let mut points = Points::default();
    let seen: HashSet<&String> = recent.iter().collect();
    let recent = recent.iter().enumerate();
    let others =
        listed.iter().flat_map(|part| part.iter()).filter(|path| !seen.contains(path)).map(|path| (usize::MAX, path));
    let mut found: Vec<_> = recent
        .chain(others)
        .filter_map(|(age, path)| Some((Reverse(points.of(path, &letters)?), age, path.len(), path)))
        .collect();
    if found.len() > MOST {
        found.select_nth_unstable(MOST);
        found.truncate(MOST);
    }
    found.sort_unstable();
    found.into_iter().map(|(_, _, _, path)| path.clone()).collect()
}

/// Letters count as the same if only their case differs, and so do the two signs between folders.
fn plain(letter: char) -> char {
    match letter {
        '\\' => '/',
        _ if letter.is_ascii() => letter.to_ascii_lowercase(), // The rest gives the same, but takes much longer.
        _ => letter.to_lowercase().next().unwrap_or(letter),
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
    /// How well a path fits, or `None` if it does not.
    fn of(&mut self, path: &str, letters: &[char]) -> Option<i32> {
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
