//! What became of each test of a run: what the backend tells is sorted by file here, counted, and put into words. `test_panel` shows it.
//!
//! There can be very many tests, and more come while the list is on the screen. So each is only added at the end of a list, and its
//! [`Row`] stays the same from then on.

use protocol::{TestNews, TestOutcome, TestResult, TestRunner};
use std::collections::HashMap;
use std::iter;

/// How the tests can end, in the order in which they are counted for the user.
const OUTCOMES: [TestOutcome; 9] = [
    TestOutcome::Failed,
    TestOutcome::SetupFailed,
    TestOutcome::CleanupFailed,
    TestOutcome::Unreadable,
    TestOutcome::Passed,
    TestOutcome::Skipped,
    TestOutcome::ExpectedFailure,
    TestOutcome::NotCounted,
    TestOutcome::NoTests,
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
    }
}

pub(crate) fn is_failure(outcome: TestOutcome) -> bool {
    use TestOutcome::{CleanupFailed, Failed, SetupFailed, Unreadable};
    matches!(outcome, Failed | SetupFailed | CleanupFailed | Unreadable)
}

/// How many tests ended in each way.
type Counts = [usize; OUTCOMES.len()];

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
    /// How many tests there are to run.
    found: usize,
    /// Whether there are more results than the backend sends.
    pub lack_room: bool,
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
    /// Whether a result has exactly this name. Then there are no cases.
    is_single: bool,
    /// The first and the last line of them in this file.
    lines: Option<(u32, u32)>,
}

impl Group {
    /// The outermost test around this one, or else itself. Node cannot run one alone that is inside of another test and not of a suite.
    pub fn outermost<'name>(&self, name: &'name str) -> &'name str {
        // Only a test has a result of its own, or a suite that has failed as a whole.
        let is_test = |outer: &&str| self.by_name.get(*outer).is_some_and(|named| named.is_single);
        name.match_indices(NODE).map(|(end, _)| &name[..end]).find(is_test).unwrap_or(name)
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
        // In a name of Node, this sign is one like any other.
        let mut names = if separator == NODE { Some(&*result.name) } else { result.name.split('[').next() };
        while let Some(name) = names.filter(|name| !name.is_empty()) {
            if !self.by_name.contains_key(name) {
                self.by_name.insert(name.into(), Named::default());
            }
            let named = self.by_name.get_mut(name).expect("it was just added");
            named.counts[result.outcome as usize] += 1;
            named.is_single |= name == result.name;
            if let Some(line) = line {
                let (first, last) = named.lines.unwrap_or((line, line));
                named.lines = Some((first.min(line), last.max(line)));
            }
            names = name.rsplit_once(separator).map(|(class, _)| class);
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

    pub fn add(&mut self, news: TestNews) {
        match news {
            TestNews::Found(count) => self.found += count as usize,
            TestNews::NoRoom => self.lack_room = true,
            TestNews::End => self.has_end = true,
            TestNews::Result(result) => {
                let next = self.groups.len();
                let index = *self.places.entry(result.group.clone()).or_insert(next);
                if index == next {
                    self.groups.push(Group { name: result.group.clone(), ..Group::default() });
                }
                self.counts[result.outcome as usize] += 1;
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

    pub fn has_passed_one(&self) -> bool {
        self.counts[TestOutcome::Passed as usize] > 0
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
    /// `is_here` says whether what ran in a line can be the one that is meant.
    pub fn became(
        &self,
        file: &str,
        name: &str,
        is_here: impl Fn(u32) -> bool,
        had_all_to_run: bool,
    ) -> Option<(TestOutcome, String)> {
        let named = self.groups[*self.places.get(file)?].by_name.get(name)?;
        let Named { counts, is_single, .. } = named;
        if !named.lines.is_none_or(|(first, last)| is_here(first) && is_here(last)) {
            return None;
        }
        let worst = OUTCOMES.into_iter().find(|outcome| counts[*outcome as usize] > 0)?;
        let is_known = is_failure(worst) || *is_single || had_all_to_run && self.is_whole();
        let words = if counts.iter().sum::<usize>() == 1 { in_words(worst).into() } else { sum(counts) };
        is_known.then_some((worst, words))
    }

    /// How many tests have this name in the code of a file, or are in the class or suite with this name.
    pub fn count_of(&self, file: &str, name: &str) -> usize {
        let named = self.places.get(file).and_then(|group| self.groups[*group].by_name.get(name));
        named.map_or(0, |named| named.counts.iter().sum())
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
