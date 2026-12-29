//! What became of each test of a run: what the backend tells is sorted by file here, counted, and put into words. `test_panel` shows it.
//!
//! There can be very many tests, and more come while the list is on the screen. So each is only added at the end of a list, and its
//! [`Row`] stays the same from then on.

use protocol::{RustTest, TestNews, TestOutcome, TestResult};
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
    /// The same tests by their names in the code: all cases of a test together, and all tests of a class.
    by_name: HashMap<String, Named>,
}

#[derive(Default)]
struct Named {
    counts: Counts,
    /// In Rust, `parse` and `parse::fails` can be separate tests in the same target.
    exact: Option<TestOutcome>,
    /// The line of the first of them, if that is in this file.
    line: Option<u32>,
}

impl Group {
    pub fn sum(&self) -> String {
        if self.counts[TestOutcome::NoTests as usize] == 1 && self.failed.len() + self.others.len() == 1 {
            return in_words(TestOutcome::NoTests).into();
        }
        sum(&self.counts)
    }

    /// Takes in a result for each name in the code that it belongs to, such as `TestA::test_b` and `TestA` for `TestA::test_b[1]`.
    fn add_by_name(&mut self, result: &TestResult) {
        let line = result.place.as_ref().filter(|(path, _)| *path == self.name).map(|(_, line)| *line);
        let mut names = result.name.split('[').next();
        while let Some(name) = names.filter(|name| !name.is_empty()) {
            if !self.by_name.contains_key(name) {
                self.by_name.insert(name.into(), Named::default());
            }
            let named = self.by_name.get_mut(name).expect("it was just added");
            named.counts[result.outcome as usize] += 1;
            if name == result.name {
                named.exact = Some(result.outcome);
            }
            named.line = named.line.or(line);
            names = name.rsplit_once("::").map(|(class, _)| class);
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
    pub fn add(&mut self, news: TestNews) {
        match news {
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
                self.groups[index].add_by_name(&result);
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
        if !named.line.is_none_or(is_here) {
            return None;
        }
        outcome(&named.counts, named.exact.is_some() || had_all_to_run && self.is_whole())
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
    let words = if counts.iter().sum::<usize>() == 1 { in_words(worst).into() } else { sum(counts) };
    (is_failure(worst) || complete).then_some((worst, words))
}
