//! Anything in any order: typing, saving, other programs that write the same files, late answers, and either process dying.
//!
//! Six promises are checked. Text changes only when the user changes it, or if it was saved and another program wrote the file.
//! Unsaved text comes back if the window dies. Only a text that the user asked to save is written. What another program wrote is never overwritten before
//! the user has seen it or has chosen so. The window closes only if the user still wants it to. Once all is quiet, a tab
//! without a mark shows what its file holds. And after each step, something on the screen has the keyboard.

use crate::fake::{FOLDER, Fake, LARGE, path};
use crate::screen::{Screen, empty_folder};
use crate::trash::TRASH;
use gpui::EntityId;
use proptest::prelude::*;
use protocol::Failure;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The last one does not exist at first, and is where new documents are saved.
const FILES: [&str; 3] = ["one.txt", "src/two.txt", "new.txt"];

#[derive(Clone, Copy, Debug)]
enum Step {
    Type,
    Press(&'static str),
    /// Clicks a file in the tree.
    Open(&'static str),
    /// Moves a file from the tree to the trash.
    Trash(&'static str),
    /// Clicks one of these, if there is such a question.
    Answer(&'static [&'static str]),
    /// Compares a text with its file, or takes over something from there.
    Compare(&'static str),
    /// Another program writes something new, something old, or deletes the file.
    Write(&'static str),
    WriteOld(&'static str),
    /// Another program makes a file so large that only its start is shown.
    WriteLarge(&'static str),
    Delete(&'static str),
    /// The backend does one thing. If the chosen part of it has nothing to do, the next part does something.
    Backend(usize),
    /// From now on, saves fail or work again.
    SavesFail(bool),
    Wait,
    CloseWindow,
    BackendDies,
    /// It does all it was asked for, but dies before it says so. For the next one, saves fail.
    BackendDiesUnheard,
    WindowDies,
}

const PARTS: [fn(&Fake) -> bool; 7] = [
    Fake::take_messages,
    Fake::let_save_overtake,
    Fake::do_file_work,
    Fake::do_git_work,
    Fake::look_for_changes,
    |fake| fake.tell(true),
    |fake| fake.tell(false),
];

fn step() -> impl Strategy<Value = Step> {
    let file = || prop::sample::select(&FILES[..]);
    let keys = vec!["ctrl-shift-z", "backspace", "ctrl-a ctrl-x", "ctrl-v", "alt-insert", "ctrl-f4"];
    let answers =
        [&["Save", "Save mine", "Retry"][..], &["Discard", "Use theirs", "Close the tab", "Save as"], &["Cancel"]];
    prop_oneof![
        6 => Just(Step::Type),
        6 => Just(Step::Press("ctrl-s")),
        3 => Just(Step::Press("ctrl-tab")),
        3 => Just(Step::Press("ctrl-z")),
        3 => prop::sample::select(keys).prop_map(Step::Press),
        2 => prop::sample::select(&["tree:one.txt", "tree:two.txt"][..]).prop_map(Step::Open),
        1 => prop::sample::select(&["tree:one.txt", "tree:two.txt"][..]).prop_map(Step::Trash),
        8 => prop::sample::select(answers.to_vec()).prop_map(Step::Answer),
        4 => prop::sample::select(&["Compare", "Take theirs", "Use all of theirs"][..]).prop_map(Step::Compare),
        3 => file().prop_map(Step::Write),
        1 => file().prop_map(Step::WriteOld),
        1 => file().prop_map(Step::WriteLarge),
        1 => file().prop_map(Step::Delete),
        25 => (0..PARTS.len()).prop_map(Step::Backend),
        1 => Just(Step::SavesFail(true)),
        3 => Just(Step::SavesFail(false)),
        1 => Just(Step::Wait),
        4 => Just(Step::CloseWindow),
        1 => Just(Step::BackendDies),
        2 => Just(Step::BackendDiesUnheard),
        1 => Just(Step::WindowDies),
    ]
}

/// The text of each tab, and whether it is unsaved.
type Tabs = BTreeMap<EntityId, (String, bool)>;

/// The window and its backend, and what the user knows.
struct World {
    fake: Fake,
    screen: Screen,
    state_dir: PathBuf,
    /// Counts the texts, so that no two are the same.
    texts: usize,
    /// What the user has seen of the files, written into them, or agreed to overwrite: paths and texts.
    known: BTreeSet<(String, String)>,
    /// What the user asked to save.
    to_save: BTreeSet<String>,
    /// What was in the files at first, or was written by another program.
    others: BTreeSet<String>,
    /// The texts that the user may have given up for the one in the file.
    given_up: BTreeSet<String>,
    /// Whether the user has asked to close the window, and has not done anything since that says otherwise.
    wants_to_quit: bool,
}

impl World {
    fn new() -> Self {
        let fake = Fake::with_files(&[(FILES[0], "first one"), (FILES[1], "first two")]);
        let state_dir = empty_folder("random");
        let mut screen = fake.open(&state_dir);
        for row in ["tree:src", "tree:two.txt", "tree:one.txt"] {
            screen.double_click(row);
            fake.work(&mut screen);
        }
        let known = fake.state().disk.clone().into_iter().collect();
        let others = fake.state().disk.values().cloned().collect();
        let (to_save, given_up) = Default::default();
        Self { fake, screen, state_dir, texts: 0, known, to_save, others, given_up, wants_to_quit: false }
    }

    fn take(&mut self, step: Step) {
        self.texts += 1;
        let new = format!("t{} ", self.texts);
        let mut before = self.tabs();
        let front = self.screen.cx.read(|cx| self.screen.workspace.read(cx).editor().map(|editor| editor.entity_id()));
        if let (Step::Press("ctrl-s"), Some(front)) = (step, front) {
            self.to_save.insert(before[&front].0.clone());
        }
        if matches!(step, Step::Press("ctrl-s")) && self.screen.sees("differences") {
            self.to_save.extend(self.screen.texts()); // One of them is compared.
        }
        match step {
            Step::Type => drop(self.screen.type_text(&new)),
            Step::Press(keys) => drop(self.screen.press(keys)),
            Step::Open(row) if self.screen.sees(row) => drop(self.screen.double_click(row)),
            Step::Trash(row) if self.screen.sees(row) => {
                self.screen.click(row).press(TRASH);
                self.check_texts(&before);
                // A failed save can leave an undone edit clean before the next answer closes the tab.
                while self.screen.is_open()
                    && !self.screen.sees("button:Move to trash")
                    && (self.fake.take_messages() | self.fake.do_file_work() | self.fake.tell(true))
                {
                    before = self.tabs();
                    self.screen.cx.run_until_parked();
                    self.check_texts(&before);
                }
                if self.screen.is_open() {
                    self.click("button:Move to trash");
                }
            }
            Step::Open(_) | Step::Trash(_) => {}
            Step::Answer(answers) => self.answer(answers),
            Step::Compare(name) => self.compare(name),
            Step::CloseWindow => self.close_window(),
            Step::WindowDies => self.window_dies(),
            _ => {
                match step {
                    Step::Write(file) => {
                        self.others.insert(new.clone());
                        self.fake.write(file, Some(&new));
                    }
                    Step::WriteOld(file) => self.fake.write(file, Some("first one")),
                    Step::WriteLarge(file) => {
                        self.others.insert(LARGE.into());
                        self.fake.write(file, Some(&(LARGE.to_owned() + &new)));
                    }
                    Step::Delete(file) => self.fake.write(file, None),
                    Step::Backend(part) => {
                        PARTS.iter().cycle().skip(part).take(PARTS.len()).any(|part| part(&self.fake));
                    }
                    Step::SavesFail(fail) => {
                        self.fake.state().save_failure = fail.then(|| Failure::Failed("no access".into()));
                    }
                    Step::Wait => drop(self.screen.wait(60)),
                    Step::BackendDiesUnheard => {
                        while self.fake.take_messages() | self.fake.do_file_work() {}
                        self.fake.state().save_failure = Some(Failure::Failed("no access".into()));
                        self.fake.end(&mut self.screen);
                    }
                    _ => self.fake.end(&mut self.screen),
                }
                self.screen.cx.run_until_parked();
                self.check_texts(&before);
            }
        }
        if matches!(step, Step::Type | Step::Press(_) | Step::Compare(_)) && self.has_new_draft(&before) {
            self.wants_to_quit = false;
        }
        self.check_closed();
        if self.screen.cx.did_prompt_for_new_path() {
            self.screen.cx.simulate_new_path_selection(|_| Some(path(FILES[2]).into()));
            self.screen.cx.run_until_parked();
        }
        self.screen.check_keyboard();
        self.check_overwritten();
    }

    fn click(&mut self, name: &str) -> bool {
        let is_there = self.screen.sees(name);
        if is_there {
            self.screen.click(name);
        }
        is_there
    }

    /// The texts that the question on the screen is about. If it does not name the tab in front, it can be about any of them.
    fn texts_in_question(&mut self) -> Vec<String> {
        let is_about = |name: &str| {
            [
                format!("Save the changes in {name}?"),
                format!("There is already a file {name}"),
                format!("Another program changed {name}"),
                format!("The file of {name} cannot be read"),
            ]
        };
        for name in FILES.map(|file| file.rsplit('/').next().unwrap()) {
            let mut questions = is_about(name).into_iter().map(|question| format!("question:{question}"));
            if self.screen.sees(&format!("front:{name}")) && questions.any(|question| self.screen.sees(&question)) {
                return vec![self.screen.text()];
            }
        }
        self.screen.texts()
    }

    fn answer(&mut self, answers: &[&str]) {
        let texts = self.texts_in_question();
        let Some(answer) = answers.iter().find(|answer| self.click(&format!("button:{answer}"))) else { return };
        // "Retry" can be about another text. Like Ctrl+S, it says nothing about closing.
        self.wants_to_quit &= ["Save", "Save mine", "Discard", "Retry"].contains(answer);
        match *answer {
            "Use theirs" => self.given_up.extend(texts),
            "Save" | "Save mine" => self.to_save.extend(texts),
            "Retry" | "Save as" => self.to_save.extend(self.screen.texts()),
            _ => {}
        }
        if *answer == "Save mine" {
            self.known.extend(self.fake.state().told.clone());
        }
    }

    fn compare(&mut self, name: &str) {
        let texts = self.screen.texts();
        // Behind a question, no button can be clicked.
        if !self.screen.sees("button:Cancel") && self.click(&format!("button:{name}")) && name == "Use all of theirs" {
            self.given_up.extend(texts);
        }
    }

    fn close_window(&mut self) {
        if self.screen.cx.simulate_close() {
            assert!(self.tabs().values().all(|(_, is_unsaved)| !is_unsaved));
            self.window_dies();
        } else {
            self.screen.cx.run_until_parked();
            self.wants_to_quit = true;
        }
    }

    /// If the window has closed by itself, the user opens another one.
    fn check_closed(&mut self) {
        if !self.screen.is_open() {
            assert!(self.wants_to_quit, "the window closed, but nobody wanted that any more");
            self.open_window();
            assert!(self.screen.texts().is_empty(), "everything was saved or discarded");
        }
    }

    fn open_window(&mut self) {
        let next = Screen::empty(self.fake.connect(), &self.state_dir);
        std::mem::replace(&mut self.screen, next).kill();
        self.screen.open_folder(FOLDER);
        self.wants_to_quit = false;
    }

    fn has_new_draft(&self, before: &Tabs) -> bool {
        self.tabs().iter().any(|(id, tab)| tab.1 && before.get(id).is_some_and(|old| old.0 != tab.0))
    }

    /// All unsaved text must come back, and nothing that was not there.
    fn window_dies(&mut self) {
        let before = self.tabs();
        self.open_window();
        let found = self.screen.texts();
        for (text, is_unsaved) in before.values() {
            assert!(!is_unsaved || found.contains(text), "{text:?} was lost, and only {found:?} came back");
        }
        assert!(
            found.iter().all(|text| before.values().any(|(known, _)| known == text)),
            "{found:?} is not {before:?}"
        );
    }

    /// Nothing but the user may change unsaved text, and saved text follows only other programs. If the tab of an unsaved text is
    /// gone, that was because it was saved.
    fn check_texts(&mut self, before: &Tabs) {
        let after = self.tabs();
        for (id, (text, is_unsaved)) in before {
            match after.get(id) {
                Some((new, false)) if *is_unsaved && new == text => {
                    let state = self.fake.state();
                    assert!(
                        state.saved.contains(text) || state.told.values().any(|read| read == text),
                        "{text:?} lost its mark without being saved or read from disk"
                    );
                }
                Some((new, _)) if new == text => {}
                Some((new, _)) => assert!(
                    self.given_up.contains(text) || !is_unsaved && self.others.contains(new),
                    "{text:?} became {new:?}"
                ),
                None if !is_unsaved => {}
                None => assert!(self.fake.state().saved.contains(text), "{text:?} is gone"),
            }
        }
        let seen = self.fake.state().told.clone().into_iter();
        self.known.extend(seen.filter(|(_, told)| after.values().any(|(text, _)| text == told)));
    }

    fn check_overwritten(&mut self) {
        for (saved, _) in self.fake.saves() {
            assert_ne!(saved.text, LARGE, "the rest of the file would be lost");
            assert!(self.to_save.contains(&saved.text), "nobody asked to save {:?}", saved.text);
            self.known.insert((saved.path, saved.text));
        }
        for old in std::mem::take(&mut self.fake.state().overwritten) {
            assert!(self.known.contains(&old), "{old:?} was overwritten");
        }
    }

    fn tabs(&self) -> Tabs {
        self.screen.cx.read(|cx| {
            let editors = self.screen.workspace.read(cx).editors().iter();
            let tab = |buffer: &text::Buffer| (buffer.text(), buffer.is_dirty());
            editors.map(|editor| (editor.entity_id(), tab(editor.read(cx).buffer()))).collect()
        })
    }

    fn finish_work(&mut self) {
        self.screen.cx.run_until_parked();
        let mut before = self.tabs();
        while PARTS.iter().any(|part| part(&self.fake)) {
            self.screen.cx.run_until_parked();
            self.check_texts(&before);
            self.check_overwritten();
            self.check_closed();
            before = self.tabs();
        }
    }

    /// Lets everything come to rest, and compares the tabs with the disk.
    fn rest(&mut self) {
        self.screen.press("escape");
        self.fake.state().save_failure = None;
        self.click("button:Restart");
        self.finish_work();
        self.screen.press("escape"); // A question that came only now.
        self.finish_work();
        for file in FILES {
            let name = file.rsplit('/').next().unwrap();
            let marks = ["●", "changed on disk", "name taken", "not on disk"];
            let has_mark = marks.iter().any(|mark| self.screen.sees(&format!("{mark}:{name}")));
            if self.click(&format!("tab:{name}")) && !has_mark {
                let gone = format!("its file cannot be read any more: {}: no such file", path(file));
                let is_gone = self.screen.sees(&format!("notice:{name} cannot be changed here: {gone}."));
                let shown = match self.fake.read(file) {
                    Some(text) if text.starts_with(LARGE) => Some(LARGE.into()),
                    None if is_gone => Some(self.screen.text()),
                    text => text,
                };
                assert_eq!(Some(self.screen.text()), shown, "{name} has no mark");
            }
        }
        self.window_dies();
    }
}

#[test]
fn undo_restores_the_file_before_the_trash_closes_its_tab() {
    use Step::*;
    let mut world = World::new();
    for step in [BackendDiesUnheard, Backend(3), Type, Press("ctrl-s"), Press("ctrl-z"), Trash("tree:one.txt")] {
        world.take(step);
    }
    assert_eq!(world.fake.read(FILES[0]).as_deref(), Some("first one"));
    assert!(world.screen.texts().contains(&"first one".to_string()));
    world.take(Trash("tree:one.txt"));
    assert_eq!(world.fake.read(FILES[0]), None);
    assert_eq!(world.screen.texts(), ["first two"]);
    world.rest();
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 150, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn no_order_of_events_loses_text(steps in prop::collection::vec(step(), 1..200)) {
        let mut world = World::new();
        steps.into_iter().for_each(|step| world.take(step));
        world.rest();
    }
}
