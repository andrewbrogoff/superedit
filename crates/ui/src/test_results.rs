//! What became of each test of a run: what the backend tells is sorted by file here, counted, and put into words. `test_panel` shows it.
//!
//! There can be very many tests, and more come while the list is on the screen. So each is only added at the end of a list, and its
//! [`Row`] stays the same from then on.

use crate::test_run::TestSelection;
use protocol::{RustTest, TestNews, TestOutcome, TestResult, TestRunner};
use std::collections::HashMap;
use std::iter;

/// How the tests can end, in the order in which they are counted for the user.
const OUTCOMES: [TestOutcome; 10] = [
    TestOutcome::Failed,
    TestOutcome::SetupFailed,
    TestOutcome::CleanupFailed,
    TestOutcome::Unreadable,
    TestOutcome::Passed,
    TestOutcome::Skipped,
    TestOutcome::ExpectedFailure,
    TestOutcome::NotCounted,
    TestOutcome::NoTests,
    TestOutcome::NotRun,
];

/// The separator in the names of Node.
pub(crate) const NODE: &str = " > ";

pub(crate) fn in_words(outcome: TestOutcome) -> &'static str {
    match outcome {
        TestOutcome::Failed => "failed",
        TestOutcome::SetupFailed => "failed in setup",
        TestOutcome::CleanupFailed => "failed in cleanup",
        TestOutcome::Unreadable => "could not be read",
        TestOutcome::Passed => "passed",
        TestOutcome::Skipped => "skipped",
        TestOutcome::ExpectedFailure => "failed as expected",
        TestOutcome::NotCounted => "not counted",
        TestOutcome::NoTests => "no tests reported",
        TestOutcome::NotRun => "not run",
    }
}

pub(crate) fn is_failure(outcome: TestOutcome) -> bool {
    use TestOutcome::{CleanupFailed, Failed, SetupFailed, Unreadable};
    matches!(outcome, Failed | SetupFailed | CleanupFailed | Unreadable)
}

/// The one of these that counts most.
pub(crate) fn worst(outcomes: &[TestOutcome]) -> Option<TestOutcome> {
    OUTCOMES.into_iter().find(|outcome| outcomes.contains(outcome))
}

/// How many tests ended in each way.
type Counts = [usize; OUTCOMES.len()];

/// The first and the last line of some tests in their file.
pub(crate) type Lines = Option<(u32, u32)>;

/// Such as "2 failed, 17 passed". It is empty if no test is over.
fn sum(counts: &Counts) -> String {
    let part = |outcome| {
        let count = counts[outcome as usize];
        let words = match outcome {
            TestOutcome::NoTests if count == 1 => "file without tests",
            TestOutcome::NoTests => "files without tests",
            _ => in_words(outcome),
        };
        (count > 0).then(|| format!("{count} {words}"))
    };
    OUTCOMES.into_iter().filter_map(part).collect::<Vec<_>>().join(", ")
}

#[derive(Default)]
pub(crate) struct TestResults {
    /// What stands between the name of a class or suite and that of a test in it.
    pub separator: &'static str,
    groups: Vec<Group>,
    /// Where each group is, by its name.
    places: HashMap<String, usize>,
    /// The groups with a failure, in the order in which they got their first one.
    bad: Vec<usize>,
    counts: Counts,
    /// Only the selected Node declaration and its children.
    selected: Counts,
    /// Node can report a broken suite or file even when only one test was requested. Neither is an extra test.
    pub other_tests: bool,
    own: Option<TestOutcome>,
    /// How many tests there are to run.
    found: usize,
    /// Whether there are more results than the backend sends.
    pub lack_room: bool,
    /// Node may have registered the test through a helper in a different file.
    pub unknown_caller: bool,
    /// Whether the tool has told everything.
    has_end: bool,
}

/// The tests of a file, or of a target of a package.
#[derive(Default)]
pub(crate) struct Group {
    counts: Counts,
    pub name: String,
    pub failed: Vec<TestResult>,
    pub others: Vec<TestResult>,
    /// The same tests by their names in the code: all cases of a test together, and all tests of a class or suite.
    by_name: HashMap<String, Named>,
}

#[derive(Default)]
struct Named {
    counts: Counts,
    /// Where those are that have exactly this name. One from another file is behind every line.
    own: Lines,
    /// How they ended. With several, one that has not passed counts. In Rust, `parse` and `parse::fails` can be separate tests.
    exact: Option<TestOutcome>,
    /// Its place in the failed or the other results, for running the parent of a subtest again.
    index: Option<usize>,
    /// Where all of them are that stand in this file.
    lines: Lines,
}

impl Group {
    /// The outermost test around this one, or else itself. Node cannot run one alone that is inside of another test and not of a suite.
    /// With two results of the same name, only the whole file is safe to run again.
    pub fn outermost<'test>(&'test self, test: &'test TestResult) -> Option<&'test TestResult> {
        for (depth, &end) in test.around.iter().enumerate() {
            let named = self.by_name.get(test.name.get(..end as usize)?)?;
            let Some(outcome) = named.exact else { continue };
            let cases = if is_failure(outcome) { &self.failed } else { &self.others };
            let outer = &cases[named.index?];
            if outer.around == test.around[..depth] {
                return Some(outer);
            }
        }
        Some(test)
    }

    /// Whether this is only a helper of other files: Node found no test in it, but some that it has made for them.
    pub fn is_helper(&self) -> bool {
        let empty = self.counts[TestOutcome::NoTests as usize];
        empty > 0 && self.failed.len() + self.others.len() > empty
    }

    pub fn sum(&self) -> String {
        if self.counts[TestOutcome::NoTests as usize] == 1 && self.failed.len() + self.others.len() == 1 {
            return in_words(TestOutcome::NoTests).into();
        }
        sum(&self.counts)
    }

    /// Takes in a result for each name in the code that it belongs to, such as `TestA::test_b` and `TestA` for `TestA::test_b[1]`.
    fn add_by_name(&mut self, result: &TestResult, separator: &str) {
        let line = result.place.as_ref().filter(|(path, _)| *path == self.name).map(|(_, line)| *line);
        // In a name of Node, these signs can be ones like any other.
        let is_plain = separator != NODE;
        let whole = result.name.split('[').next().filter(|_| is_plain).unwrap_or(&result.name);
        let classes = whole.match_indices(separator).map(|(end, _)| end).filter(|_| is_plain);
        let ends = classes.chain(result.around.iter().map(|end| *end as usize));
        for name in ends.filter_map(|end| whole.get(..end)).chain([whole]).filter(|name| !name.is_empty()) {
            if !self.by_name.contains_key(name) {
                self.by_name.insert(name.into(), Named::default());
            }
            let named = self.by_name.get_mut(name).expect("it was just added");
            named.counts[result.outcome as usize] += 1;
            let with =
                |lines: Lines, line| lines.map_or((line, line), |(first, last)| (first.min(line), last.max(line)));
            if name == result.name {
                named.own = Some(with(named.own, line.unwrap_or(u32::MAX)));
                let index = if is_failure(result.outcome) { self.failed.len() } else { self.others.len() };
                named.index = named.exact.is_none().then_some(index);
                if named.exact.is_none_or(|exact| exact == TestOutcome::Passed) {
                    named.exact = Some(result.outcome);
                }
            }
            named.lines = line.map(|line| with(named.lines, line)).or(named.lines);
        }
    }
}

/// A line of the list.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Row {
    /// The whole run.
    All,
    Group(usize),
    /// A test, by its group and its place among the failed ones there.
    Failed(usize, usize),
    /// The same for all others.
    Other(usize, usize),
}

impl TestResults {
    pub fn new(runner: TestRunner) -> Self {
        Self { separator: if runner == TestRunner::Node { NODE } else { "::" }, ..Self::default() }
    }

    pub fn add(&mut self, news: TestNews, selected: &TestSelection) {
        match news {
            TestNews::UnknownCaller => self.unknown_caller = true,
            TestNews::Found(count) => self.found += count as usize,
            TestNews::NoRoom => self.lack_room = true,
            TestNews::End => self.has_end = true,
            TestNews::Result(result) => {
                let next = self.groups.len();
                let index = *self.places.entry(result.group.clone()).or_insert(next);
                if index == next {
                    let group = protocol::cargo_group(&result.group);
                    if group != result.group {
                        self.places.insert(group.into(), index);
                    }
                    self.groups.push(Group { name: result.group.clone(), ..Group::default() });
                }
                self.counts[result.outcome as usize] += 1;
                if self.separator == NODE && !result.is_suite {
                    if selected.includes(&result) {
                        self.selected[result.outcome as usize] += 1;
                        if result.around == selected.around && self.own.is_none_or(|own| own == TestOutcome::Passed) {
                            self.own = Some(result.outcome);
                        }
                    } else if !matches!(result.outcome, TestOutcome::NoTests | TestOutcome::Unreadable) {
                        self.other_tests = true;
                    }
                }
                self.groups[index].add_by_name(&result, self.separator);
                let Group { counts, failed, others, .. } = &mut self.groups[index];
                counts[result.outcome as usize] += 1;
                if !is_failure(result.outcome) {
                    return others.push(result);
                }
                if failed.is_empty() {
                    self.bad.push(index);
                }
                failed.push(result);
            }
        }
    }

    /// Whether the tool has told anything.
    pub fn are_told(&self) -> bool {
        self.found > 0 || self.has_end
    }

    /// Whether there is exactly one result of each test. If there are more, nobody knows which of them count. If something was not counted,
    /// nobody knows how many there are.
    pub fn is_whole(&self) -> bool {
        self.has_end && self.count() == self.found && self.counts[TestOutcome::NotCounted as usize] == 0
    }

    pub fn found(&self) -> usize {
        self.found
    }

    /// How many tests are over.
    pub fn count(&self) -> usize {
        self.counts.iter().sum()
    }

    /// How many tests have no result.
    pub fn missing(&self) -> usize {
        self.found.saturating_sub(self.count())
    }

    pub fn has_failures(&self) -> bool {
        !self.bad.is_empty()
    }

    pub fn sum(&self) -> String {
        sum(&self.counts)
    }

    /// The groups with a failure come first, and in each the failed tests.
    pub fn rows(&self) -> impl Iterator<Item = Row> {
        let good = (0..self.groups.len()).filter(|index| self.groups[*index].failed.is_empty());
        let of_group = |index: usize| {
            let failed = (0..self.groups[index].failed.len()).map(move |test| Row::Failed(index, test));
            let others = (0..self.groups[index].others.len()).map(move |test| Row::Other(index, test));
            iter::once(Row::Group(index)).chain(failed).chain(others)
        };
        iter::once(Row::All).chain(self.bad.iter().copied().chain(good).flat_map(of_group))
    }

    /// What became of all that has this name in the code of a file, and the same in words. `None` as long as that is not known. A failure
    /// counts at once. But other cases can still fail after a good one, or were not run. `had_all_to_run` says whether they were asked for.
    /// `is_here` says whether what ran in some lines can be the one that is meant. The second ones are of those that have the name itself.
    pub fn became(
        &self,
        file: &str,
        name: &str,
        is_here: impl Fn(Lines, Lines) -> bool,
        had_all_to_run: bool,
    ) -> Option<(TestOutcome, String)> {
        let named = self.named(file, name)?;
        if !is_here(named.lines, named.own) {
            return None;
        }
        let (worst, words) = outcome(&named.counts, named.exact.is_some() || had_all_to_run && self.is_whole())?;
        // A test of Node can be left out after one in it has passed.
        let own = named.exact.filter(|_| self.separator == NODE && !is_failure(worst));
        Some((own.unwrap_or(worst), words))
    }

    /// Cargo counts a sibling function under the module's name. Only its descendants belong to the module.
    pub fn rust_module_failure(&self, group: &str, path: &str) -> Option<(TestOutcome, String)> {
        let named = self.groups[*self.places.get(group)?].by_name.get(path)?;
        let mut below = named.counts;
        if let Some(sibling) = named.exact {
            below[sibling as usize] -= 1;
        }
        outcome(&below, false)
    }

    /// Each case has an exact name. A failure counts immediately, but every case must be known for a pass.
    pub fn rust_cases<'a>(
        &self,
        cases: impl Iterator<Item = &'a RustTest>,
        mut complete: bool,
    ) -> Option<(TestOutcome, String)> {
        let mut counts = Counts::default();
        for case in cases {
            let named = self.places.get(&case.group).and_then(|&i| self.groups[i].by_name.get(&case.name));
            if let Some(result) = named.and_then(|named| named.exact) {
                counts[result as usize] += 1;
            } else {
                complete = false;
            }
        }
        outcome(&counts, complete)
    }

    fn named(&self, file: &str, name: &str) -> Option<&Named> {
        self.groups[*self.places.get(file)?].by_name.get(name)
    }

    /// The rows of the tests that a name in the code of a file stands for, such as the cases of a test. The failed ones come first.
    pub fn rows_of(&self, file: &str, name: &str) -> impl Iterator<Item = Row> {
        let is_one = move |row: &Row| {
            let test = self.test(*row).filter(|test| test.group == file);
            let rest = test.and_then(|test| test.name.strip_prefix(name));
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['[', ':']))
        };
        self.rows().filter(is_one)
    }

    pub fn has_selected(&self) -> bool {
        self.selected.iter().any(|count| *count > 0)
    }

    /// A child can pass even when its parent was skipped. Only a suite relies on its children alone.
    pub fn has_one_passed(&self, is_test: bool) -> bool {
        if is_test { self.own == Some(TestOutcome::Passed) } else { self.selected[TestOutcome::Passed as usize] > 0 }
    }

    /// How many tests ended in this way.
    pub fn count_with(&self, outcome: TestOutcome) -> usize {
        self.counts[outcome as usize]
    }

    pub fn row_count(&self) -> usize {
        1 + self.groups.len() + self.count()
    }

    pub fn group(&self, index: usize) -> &Group {
        &self.groups[index]
    }

    /// The test in this row, if there is one.
    pub fn test(&self, row: Row) -> Option<&TestResult> {
        match row {
            Row::All | Row::Group(_) => None,
            Row::Failed(group, test) => Some(&self.groups[group].failed[test]),
            Row::Other(group, test) => Some(&self.groups[group].others[test]),
        }
    }
}

fn outcome(counts: &Counts, complete: bool) -> Option<(TestOutcome, String)> {
    let worst = OUTCOMES.into_iter().find(|outcome| counts[*outcome as usize] > 0)?;
    if worst == TestOutcome::NotRun {
        return None;
    }
    let words = if counts.iter().sum::<usize>() == 1 { in_words(worst).into() } else { sum(counts) };
    (is_failure(worst) || complete).then_some((worst, words))
}
