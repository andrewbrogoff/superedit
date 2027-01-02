//! The bars beside the lines that changed since the last commit. They must never be at a wrong line.

use crate::fake::{Fake, path};
use crate::screen::{Screen, empty_folder};
use gpui::{Bounds, Hsla, Pixels, Rgba, px};
use protocol::{Event, Failure, GitRequest, LineChange, Request, ToBackend};

const LINE: f32 = 22.0;

fn change(start: u32, added: u32, removed: u32) -> LineChange {
    LineChange { start, added, removed }
}

/// What is painted beside the lines: the upper end, counted in lines, how many lines high it is, its place, and its
/// colour. Zero lines stand for the sign between two lines.
pub fn bars(screen: &mut Screen) -> Vec<(f32, f32, Bounds<Pixels>, Hsla)> {
    let Some(text) = screen.cx.debug_bounds("text") else { return Vec::new() };
    screen.cx.update(|window, _| {
        let scale = window.scale_factor();
        let quads = window.painted_quads().into_iter();
        let bars = quads.filter_map(|quad| {
            let bounds = quad.bounds.map(|length| px(length.as_f32() / scale));
            let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
            let place = (bounds.top() - text.top()).as_f32();
            let shape = match (width, height) {
                (3.0, height) if height > 0.0 => (place / LINE, height / LINE),
                (9.0, 3.0) => ((place + 1.5) / LINE, 0.0),
                _ => return None,
            };
            let is_beside_text = (text.left()..text.right() - px(20.0)).contains(&bounds.left()); // Then comes the scrollbar.
            is_beside_text.then(|| (shape.0, shape.1, bounds, quad.background.as_solid().unwrap()))
        });
        bars.collect()
    })
}

pub fn places(screen: &mut Screen) -> Vec<(f32, f32)> {
    bars(screen).into_iter().map(|(top, height, ..)| (top, height)).collect()
}

/// Opens a file with ten lines, `a` to `j`, of which some have changed.
fn open(changes: &[LineChange]) -> (Fake, Screen) {
    let text: String = ('a'..='j').map(|line| format!("{line}\n")).collect();
    let fake = Fake::with_files(&[("file", &text), ("other", "x\ny\n")]);
    fake.state().repo.get_or_insert_default().changed_lines.insert(path("file"), changes.to_vec());
    let mut screen = fake.open(&empty_folder("marks"));
    screen.double_click("tree:file");
    fake.settle(&mut screen);
    (fake, screen)
}

fn questions(fake: &Fake) -> usize {
    fake.take_messages();
    let asks = |message: &&ToBackend| {
        matches!(message, ToBackend::Request { body: Request::Git(GitRequest::ChangedLines { .. }), .. })
    };
    fake.state().received.iter().filter(asks).count()
}

#[test]
fn new_changed_and_gone_lines_have_bars_of_their_own() {
    let (_, mut screen) = open(&[change(0, 0, 1), change(1, 1, 0), change(3, 2, 1), change(10, 0, 2)]);
    let bars = bars(&mut screen);
    let shapes: Vec<_> = bars.iter().map(|(top, height, ..)| (*top, *height)).collect();
    assert_eq!(shapes, [(0.0, 0.0), (1.0, 1.0), (3.0, 2.0), (10.0, 0.0)]);
    assert_eq!(bars[0].3, bars[3].3);
    // All end at the same place, a little before the text, where the caret is.
    let caret = screen.cx.update(|window, _| {
        let scale = window.scale_factor();
        let mut places =
            window.painted_quads().into_iter().map(|quad| quad.bounds.map(|side| px(side.as_f32() / scale)));
        places.find(|bounds| bounds.size.width == px(2.0) && bounds.size.height == px(LINE)).unwrap().left()
    });
    assert_eq!(bars.iter().map(|bar| caret - bar.2.right()).collect::<Vec<_>>(), [px(4.0); 4]);
    let is_mostly = |colour: Hsla| {
        let Rgba { r, g, b, .. } = colour.into();
        if r > g.max(b) {
            "red"
        } else if g > b {
            "green"
        } else {
            "blue"
        }
    };
    assert_eq!([0, 1, 2].map(|index| is_mostly(bars[index].3)), ["red", "green", "blue"]);
}

#[test]
fn the_last_line_has_its_bar_without_a_line_ending_too() {
    let (fake, mut screen) = open(&[change(1, 1, 0), change(2, 0, 1)]);
    fake.write("file", Some("x\ny"));
    fake.settle(&mut screen);
    assert_eq!(places(&mut screen), [(1.0, 1.0), (2.0, 0.0)]);
}

/// Everything above and below what is in view is left out, however much that is.
#[test]
fn only_what_is_in_view_is_drawn() {
    let changes: Vec<_> = (0..1000).map(|index| change(index * 3, 1, 1)).chain([change(3000, 90_000, 0)]).collect();
    let (fake, mut screen) = open(&changes);
    fake.write("file", Some(&"x\n".repeat(100_000)));
    fake.settle(&mut screen);
    let first = places(&mut screen);
    assert!(first.starts_with(&[(0.0, 1.0), (3.0, 1.0)]) && first.len() < 12, "{first:?}");
    screen.press("ctrl-end");
    assert_eq!(places(&mut screen), []);
    screen.press(&["pageup"; 500].join(" "));
    let [(top, height)] = places(&mut screen)[..] else { panic!("one bar goes over all lines in view") };
    assert!(top <= 0.0 && height > 20.0, "{top} {height}");
    // Such as a new file. Its only change starts at the first line.
    fake.change_repo(&mut screen, |repo| drop(repo.changed_lines.insert(path("file"), vec![change(0, 100_000, 0)])));
    let [(top, height)] = places(&mut screen)[..] else { panic!("one bar goes over all lines in view") };
    assert!(top <= 0.0 && height > 20.0, "{top} {height}");
}

#[test]
fn bars_are_hidden_while_the_text_differs_from_the_file() {
    let (fake, mut screen) = open(&[change(1, 1, 0)]);
    screen.type_text("1");
    assert_eq!(places(&mut screen), []);
    // The text of the file is back, and what is known about it still holds. It is also asked again.
    let before = questions(&fake);
    screen.press("ctrl-z");
    assert_eq!(places(&mut screen), [(1.0, 1.0)]);
    fake.settle(&mut screen);
    assert_eq!(questions(&fake), before + 1);

    fake.state().repo.as_mut().unwrap().changed_lines.insert(path("file"), vec![change(0, 2, 1)]);
    screen.press("enter ctrl-s");
    assert_eq!(places(&mut screen), []);
    fake.settle(&mut screen);
    assert_eq!(places(&mut screen), [(0.0, 2.0)]);
}

/// Undo leads to the text of the file, but the commit it was compared with is not the last one any more.
#[test]
fn bars_of_an_older_commit_do_not_come_back_with_undo() {
    let (fake, mut screen) = open(&[change(1, 1, 0)]);
    screen.type_text("1");
    fake.change_repo(&mut screen, |repo| repo.changed_lines.clear());
    screen.press("ctrl-z");
    assert_eq!(places(&mut screen), []);
}

#[test]
fn bars_follow_commits_other_programs_and_the_focus_of_the_window() {
    let (fake, mut screen) = open(&[change(1, 1, 0)]);
    fake.change_repo(&mut screen, |repo| drop(repo.changed_lines.insert(path("file"), vec![change(4, 1, 1)])));
    assert_eq!(places(&mut screen), [(4.0, 1.0)]);

    fake.state().repo.as_mut().unwrap().changed_lines.insert(path("file"), vec![change(0, 1, 1)]);
    fake.write("file", Some("one\ntwo\n"));
    fake.settle(&mut screen);
    assert_eq!(places(&mut screen), [(0.0, 1.0)]);

    // Such as after a commit in a submodule, of which nobody tells.
    fake.state().repo.as_mut().unwrap().changed_lines.clear();
    screen.cx.deactivate_window();
    fake.settle(&mut screen);
    assert_eq!(places(&mut screen), [(0.0, 1.0)]);
    screen.cx.update(|window, _| window.activate_window());
    fake.settle(&mut screen);
    assert_eq!(places(&mut screen), []);
}

/// The answer is about a file that another program has written since the window read it.
#[test]
fn an_answer_about_another_text_is_not_shown() {
    let (fake, mut screen) = open(&[]);
    fake.state().git_waits = true;
    fake.say(Event::GitChanged, &mut screen);
    fake.take_messages();
    fake.state().disk.insert(path("file"), "new\n".into());
    let repo = fake.state().repo.as_mut().unwrap().changed_lines.insert(path("file"), vec![change(0, 1, 10)]);
    assert!(repo.is_some());
    fake.state().git_waits = false;
    fake.work(&mut screen);
    assert_eq!(places(&mut screen), []);
}

/// The file has been written and written back, so for the window nothing has changed. But Git has seen what was there in between.
#[test]
fn an_answer_about_a_text_that_was_there_for_a_moment_is_not_shown() {
    let (fake, mut screen) = open(&[]);
    fake.state().git_waits = true;
    fake.say(Event::GitChanged, &mut screen);
    fake.take_messages();
    let before = fake.state().disk.insert(path("file"), "new\n".into()).unwrap();
    fake.state().repo.as_mut().unwrap().changed_lines.insert(path("file"), vec![change(0, 1, 10)]);
    fake.state().git_waits = false;
    fake.do_git_work();
    fake.state().disk.insert(path("file"), before);
    fake.state().git_waits = true;
    fake.work(&mut screen);
    assert_eq!(places(&mut screen), []);
}

/// Another program writes the file after Git was asked. The bars stay where they are, because the window shows the old text.
#[test]
fn a_new_text_gets_no_bars_of_the_old_one() {
    let (fake, mut screen) = open(&[change(1, 1, 0)]);
    fake.state().git_waits = true;
    fake.write("file", Some("one\ntwo\n"));
    fake.settle(&mut screen);
    screen.shows("one\ntwo\n");
    assert_eq!(places(&mut screen), []);
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    assert_eq!(places(&mut screen), [(1.0, 1.0)]);
}

#[test]
fn a_failure_means_no_bars_and_no_message() {
    let (fake, mut screen) = open(&[change(1, 1, 0)]);
    fake.change_repo(&mut screen, |repo| repo.failure = Some(Failure::Failed("fatal: bad object".into())));
    assert_eq!(places(&mut screen), []);
    assert!(!screen.sees("button:Dismiss"));
}

/// Git fails while another program works on the repository, which then says that it has changed again.
#[test]
fn bars_do_not_flicker_if_git_is_asked_again_anyway() {
    let (fake, mut screen) = open(&[change(1, 1, 0)]);
    fake.state().git_waits = true;
    fake.say(Event::GitChanged, &mut screen);
    fake.say(Event::GitChanged, &mut screen);
    fake.state().repo.as_mut().unwrap().failure = Some(Failure::Failed("index.lock exists".into()));
    fake.state().git_waits = false;
    fake.work(&mut screen);
    assert_eq!(places(&mut screen), [(1.0, 1.0)]);
}

#[test]
fn bars_stay_while_the_backend_starts_again() {
    let (fake, mut screen) = open(&[change(1, 1, 0)]);
    fake.state().git_waits = true;
    fake.say(Event::GitChanged, &mut screen);
    fake.end(&mut screen);
    assert_eq!(places(&mut screen), [(1.0, 1.0)]);
    fake.state().repo.as_mut().unwrap().changed_lines.clear();
    fake.state().git_waits = false;
    fake.settle(&mut screen);
    assert_eq!(places(&mut screen), []);
}

#[test]
fn each_document_has_its_own_bars() {
    let (fake, mut screen) = open(&[change(1, 1, 0)]);
    fake.state().repo.as_mut().unwrap().changed_lines.insert(path("other"), vec![change(0, 1, 0)]);
    screen.double_click("tree:other");
    fake.settle(&mut screen);
    assert_eq!(places(&mut screen), [(0.0, 1.0)]);
    screen.press("ctrl-tab");
    assert_eq!(places(&mut screen), [(1.0, 1.0)]);
    screen.press("alt-insert");
    assert_eq!(places(&mut screen), []);
}

/// A rebase of 50 commits is as many events. Each round of questions stands for all that came before it.
#[test]
fn many_changes_at_once_are_asked_about_once_at_a_time() {
    let (fake, mut screen) = open(&[]);
    let before = questions(&fake);
    for _ in 0..50 {
        fake.say(Event::GitChanged, &mut screen);
    }
    fake.work(&mut screen);
    assert_eq!(questions(&fake), before + 1, "the next one waits a moment");
    fake.settle(&mut screen);
    assert_eq!(questions(&fake), before + 2);
}

#[test]
fn nothing_is_asked_in_a_folder_without_trust() {
    let fake = Fake::with_files(&[("file", "a\n")]);
    fake.state().repo.get_or_insert_default().changed_lines.insert(path("file"), vec![change(0, 1, 0)]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("marks"), crate::fake::FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    screen.double_click("tree:file");
    fake.settle(&mut screen);
    fake.change_repo(&mut screen, |_| {});
    assert_eq!((questions(&fake), places(&mut screen)), (0, vec![]));
    screen.click("button:Trust…").click("button:Trust");
    fake.settle(&mut screen);
    assert_eq!(places(&mut screen), [(0.0, 1.0)]);
}
