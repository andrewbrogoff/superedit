//! Checks that the Rust code does what the Lean proofs are about.
//!
//! The proofs in this folder are about definitions written in Lean, not about the Rust code itself. So this test sends random cases
//! through both. `lake exe oracle` answers with the Lean definitions, and `Oracle.lean` explains the lines of text it reads and writes.
//!
//! It needs Lean, so a normal `cargo test` leaves it out. The `lean` job in `ci.yml` runs it with `--include-ignored`.
//!
//! Every edit here is an undo step of its own ([`Group::New`]), because the Lean definitions do not join steps.

use git::patch::{Patch, RawHunk, Span, select_hunks};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use text::{Buffer, Edit, Group, Selection};

#[test]
#[ignore = "needs Lean, see AGENTS.md"]
fn rust_gives_the_same_answers_as_the_proved_definitions() {
    let oracle = Oracle::start();
    oracle.compare(any_session(), edit_undo_and_recover);
    oracle.compare(vec((0..=30usize, 0..=30usize), 1..8), tidy_selections);
    oracle.compare((vec(any_part(), 0..6), any_lines()), stage);
    oracle.stop();
}

/// The running Lean program. It answers each line with one line.
struct Oracle {
    process: Child,
    pipes: RefCell<(ChildStdin, BufReader<ChildStdout>)>,
}

impl Oracle {
    fn start() -> Self {
        let mut command = Command::new("lake");
        command.args(["exe", "oracle"]).current_dir(env!("CARGO_MANIFEST_DIR"));
        let mut process = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("Lean is not installed");
        let pipes = (process.stdin.take().unwrap(), BufReader::new(process.stdout.take().unwrap()));
        Self { process, pipes: RefCell::new(pipes) }
    }

    /// Makes 10,000 random cases. For each, `run_rust` gives the question for the oracle and the answer of the Rust code.
    fn compare<S: Strategy>(&self, cases: S, run_rust: fn(S::Value) -> (String, String)) {
        let config = Config { cases: 10_000, failure_persistence: None, ..Config::default() };
        let agree = |case| {
            let (question, rust) = run_rust(case);
            let lean = self.ask(&question);
            prop_assert_eq!(rust, lean, "rust, then lean, for: {}", question);
            Ok(())
        };
        TestRunner::new(config).run(&cases, agree).unwrap_or_else(|failure| panic!("{failure}"));
    }

    fn ask(&self, question: &str) -> String {
        let (questions, answers) = &mut *self.pipes.borrow_mut();
        writeln!(questions, "{question}").unwrap();
        let mut answer = String::new();
        answers.read_line(&mut answer).unwrap();
        answer.strip_suffix('\n').expect("the oracle stopped").into()
    }

    /// The oracle ends when its input does.
    fn stop(mut self) {
        drop(self.pipes);
        assert!(self.process.wait().unwrap().success());
    }
}

fn numbers<T: ToString>(numbers: impl IntoIterator<Item = T>) -> String {
    let numbers: Vec<String> = numbers.into_iter().map(|number| number.to_string()).collect();
    numbers.join(" ")
}

fn bytes(text: &str) -> String {
    numbers(text.bytes())
}

/// Something the user does. An edit is a start, a length and the text to insert.
#[derive(Clone, Debug)]
enum Operation {
    Edit(Vec<(usize, usize, String)>),
    Undo,
    Redo,
    Cancel,
}

/// A text and what is done to it. Some edits reach past the end or overlap, so that refusing them is compared too.
fn any_session() -> impl Strategy<Value = (String, Vec<Operation>)> {
    let text = "[a-cé😀\r\n]{0,3}";
    let operation = prop_oneof![
        4 => vec((0..20usize, 0..3usize, text), 1..4).prop_map(Operation::Edit),
        3 => Just(Operation::Undo),
        2 => Just(Operation::Redo),
        1 => Just(Operation::Cancel),
    ];
    ("[a-cé😀\r\n]{0,30}", vec(operation, 0..16))
}

fn edit_undo_and_recover((original, operations): (String, Vec<Operation>)) -> (String, String) {
    let mut buffer = Buffer::new(&original).unwrap();
    let mut question = format!("edits | {}", bytes(&original));
    let mut journal = Vec::new();
    for operation in operations {
        let change = match operation {
            Operation::Edit(edits) => {
                let edits: Vec<Edit> = edits.into_iter().map(|edit| between_characters(&buffer, edit)).collect();
                question += &format!(" | {}", edit_list(&edits));
                buffer.edit(edits, Group::New).ok()
            }
            Operation::Undo => {
                question += " | undo";
                buffer.undo()
            }
            Operation::Redo => {
                question += " | redo";
                buffer.redo()
            }
            Operation::Cancel => {
                question += " | cancel";
                buffer.cancel()
            }
        };
        // A change without edits means that nothing happened, so there is nothing to write in the journal.
        journal.extend(change.filter(|change| !change.edits.is_empty()));
    }

    let mut recovered = Buffer::new(&original).unwrap();
    for change in &journal {
        recovered.edit(change.edits.clone(), Group::New).unwrap();
    }
    assert_eq!(recovered.text(), buffer.text(), "the journal gives another text");

    let mut answer = format!("{} | {}", buffer.version(), bytes(&buffer.text()));
    for change in &journal {
        answer += &format!(" | {}", edit_list(&change.edits));
    }
    (question, answer)
}

/// Moves an edit out of the middle of a character. Rust refuses such an edit, but Lean only knows bytes.
fn between_characters(buffer: &Buffer, (start, length, insert): (usize, usize, String)) -> Edit {
    let text = buffer.text();
    let outside = |place: usize| if place > text.len() { place } else { text.floor_char_boundary(place) };
    Edit { range: outside(start)..outside(start + length), insert }
}

fn edit_list(edits: &[Edit]) -> String {
    let edits = edits.iter().map(|Edit { range, insert }| format!("{} {} {}", range.start, range.end, bytes(insert)));
    edits.map(|edit| edit.trim_end().into()).collect::<Vec<String>>().join(",")
}

/// Compares the places that are covered. At which end the caret of a merged selection goes is not part of the Lean definitions.
fn tidy_selections(selections: Vec<(usize, usize)>) -> (String, String) {
    let mut buffer = Buffer::new(&"x".repeat(30)).unwrap();
    let list = |pairs: Vec<[usize; 2]>| pairs.into_iter().map(numbers).collect::<Vec<_>>().join(",");
    let question = format!("selections | {}", list(selections.iter().map(|(anchor, head)| [*anchor, *head]).collect()));
    buffer.set_selections(selections.into_iter().map(|(anchor, head)| Selection { anchor, head }).collect()).unwrap();
    let tidy = buffer.selections().iter().map(|one| [one.anchor.min(one.head), one.anchor.max(one.head)]);
    (question, list(tidy.collect()))
}

/// Lines of a file. A number stands for the text of a line.
type Lines = Vec<u8>;

fn any_lines() -> impl Strategy<Value = Lines> {
    vec(0..3u8, 0..4)
}

/// One changed part of a file.
#[derive(Debug)]
struct Part {
    unchanged_above: Lines,
    old: Lines,
    new: Lines,
    chosen: bool,
}

fn any_part() -> impl Strategy<Value = Part> {
    let part = |(unchanged_above, old, new, chosen)| Part { unchanged_above, old, new, chosen };
    (any_lines(), any_lines(), any_lines(), any::<bool>()).prop_map(part)
}

fn stage((parts, unchanged_end): (Vec<Part>, Lines)) -> (String, String) {
    let (mut old_file, mut new_file, mut staged_file) = (Lines::new(), Lines::new(), Lines::new());
    let (mut diff, mut chosen, mut lean_hunks) = (String::new(), Vec::new(), String::new());
    for (position, part) in parts.iter().enumerate() {
        for file in [&mut old_file, &mut new_file, &mut staged_file] {
            file.extend(&part.unchanged_above);
        }
        lean_hunks +=
            &format!(" | {} {},{},{}", old_file.len(), new_file.len(), numbers(&part.old), numbers(&part.new));
        let (old, new) = (span(old_file.len(), part.old.len()), span(new_file.len(), part.new.len()));
        diff += &format!("@@ -{old} +{new} @@ part {position}\n");
        diff.extend(part.old.iter().map(|line| format!("-{line}\n")));
        diff.extend(part.new.iter().map(|line| format!("+{line}\n")));
        staged_file.extend(if part.chosen { &part.new } else { &part.old });
        old_file.extend(&part.old);
        new_file.extend(&part.new);
        chosen.extend(part.chosen.then_some(position));
    }
    old_file.extend(&unchanged_end);
    staged_file.extend(&unchanged_end);

    let hunks = Patch::parse(diff.as_bytes()).unwrap().hunks;
    let selected = select_hunks(&hunks, &chosen);
    let mut expected: Vec<RawHunk> = chosen.iter().map(|position| hunks[*position].clone()).collect();
    for (expected, selected) in expected.iter_mut().zip(&selected) {
        expected.new.start = selected.new.start; // Lean checks this number.
    }
    assert_eq!(selected, expected, "more than the start of a hunk changed");

    let starts = selected.iter().map(|hunk| hunk.new.start - u32::from(hunk.new.count > 0));
    let answer = format!("{} | {}", numbers(starts), numbers(staged_file));
    (format!("stage | {} | {}{lean_hunks}", numbers(old_file), numbers(chosen)), answer)
}

/// Git's way to write `count` lines after the first `before` lines. It counts from 1, but names the line above if `count` is 0.
fn span(before: usize, count: usize) -> Span {
    Span { start: before as u32 + u32::from(count > 0), count: count as u32 }
}
