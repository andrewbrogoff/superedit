//! Remembers which folders the user trusts, so that each is asked about only once.
//!
//! The answers are in one small file, such as `{"/home/ann/project": true}`. If it is lost or damaged, the user is asked again.
//! The user can also trust all working copies of a repository, also later ones. That answer has the name of the Git folder with a slash at
//! its end, which no open folder has. An answer for the folder itself counts first, so a "no" for one copy wins. Both are in one file, so
//! that a damaged one never loses only the "no". Which repository a folder belongs to says [`repository_of`].
//!
//! The user can take their trust back. Every window with the folder and every `superedit mcp` looks into the file every two seconds, so a
//! "no" counts for all of them. A "yes" in one window starts nothing in another one.

use crate::keys::NewTerminal;
use crate::notice::add_tick;
use crate::state_file::{self, StateWriter};
use crate::terminal_panel::Ending;
use crate::working_copy::{copies_of, repository_of};
use crate::workspace::{LAST_WRITES, LOOK_INTERVAL, Workspace};
use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui::{AppContext, Context, Window};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::{io, mem};

pub(crate) const FILE: &str = "trusted-folders.json";

/// The name by which tools know a folder. They follow links, and we must mean the same files.
pub fn real_folder(folder: &Path) -> PathBuf {
    // Windows writes real places in a form that tools do not understand. Links are rare there.
    let real = if cfg!(windows) { None } else { folder.canonicalize().ok() };
    // Taking the path apart removes a slash at its end.
    let path = real.unwrap_or_else(|| folder.components().collect());
    // A host and a window can spell the same drive differently.
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next()
        && let std::path::Prefix::Disk(drive) = prefix.kind()
    {
        let mut normalized = PathBuf::from(format!("{}:", char::from(drive.to_ascii_uppercase())));
        normalized.extend(path.components().skip(1));
        return normalized;
    }
    path
}

/// Whether the user trusts this folder, given as [`real_folder`] names it. Whoever is not a window asks here. `None` if the answers
/// cannot be read at the moment.
pub fn is_trusted(state_dir: &Path, folder: &Path) -> Option<bool> {
    let Some(name) = folder.to_str() else { return Some(false) };
    let answers = state_file::read(state_dir, FILE).ok()?;
    let about = |name: &str| answer_about(&answers, name, IGNORES_CAPITALS);
    let is_yes = about(name).or_else(|| about(&repository_of(folder)?)) == Some(true);
    // It may be gone since, or a link may have taken its place, and the user was not asked about where that leads. This comes last,
    // because reading the answers can take a while.
    Some(is_yes && folder.is_dir() && real_folder(folder) == folder)
}

type Answers = BTreeMap<String, bool>;

/// Whether names that differ only in capitals mean the same folder. On a Mac, a disk can be set up otherwise. Then the user is asked again.
const IGNORES_CAPITALS: bool = cfg!(any(windows, target_os = "macos"));

fn is_same(name: &str, other: &str, ignores_capitals: bool) -> bool {
    name == other || ignores_capitals && name.to_lowercase() == other.to_lowercase()
}

/// What the user said about a folder or a repository, or `None` if they were not asked yet. A "no" counts under other capitals too.
pub fn answer_about(answers: &Answers, name: &str, ignores_capitals: bool) -> Option<bool> {
    let is_no = answers.iter().any(|(known, trusted)| !trusted && is_same(known, name, ignores_capitals));
    if is_no { Some(false) } else { answers.get(name).copied() }
}

/// Notes an answer in place of each earlier one about the same folder.
pub fn set_answer(answers: &mut Answers, name: &str, trusted: bool, ignores_capitals: bool) {
    answers.retain(|known, _| !is_same(known, name, ignores_capitals));
    answers.insert(name.into(), trusted);
}

/// What the user has said in this window and the disk does not have yet. It goes along when the window opens another folder: after five
/// seconds that no longer waits for the disk, and would find the old answer there. One that cannot be written stays valid here.
#[derive(Clone, Default)]
pub(crate) struct Unwritten(Arc<Mutex<BTreeMap<String, Arc<Answer>>>>);

struct Answer {
    trusted: bool,
    /// Whether the user has trusted the folder before, so that the disk may still say so.
    was_trusted: bool,
}

impl Unwritten {
    fn waiting(&self) -> Answers {
        let waiting = self.0.lock().expect(NEVER_POISONED);
        waiting.iter().map(|(name, answer)| (name.clone(), answer.trusted)).collect()
    }

    /// What the user said last about a folder, or else about its repository, and whether they trust all its working copies.
    fn about(&self, state_dir: &Path, folder: &str, repository: Option<&str>) -> io::Result<(Option<bool>, bool)> {
        let waiting = self.waiting(); // Before the disk, or one that is written just now would be missing in both.
        let mut answers: Answers = state_file::read(state_dir, FILE)?;
        if repository.is_some_and(|repository| waiting.get(repository) == Some(&false)) {
            answers.remove(folder); // That "no" will take back this one too.
        }
        waiting.iter().for_each(|(name, trusted)| set_answer(&mut answers, name, *trusted, IGNORES_CAPITALS));
        let about = |name| answer_about(&answers, name, IGNORES_CAPITALS);
        let all = repository.and_then(about);
        Ok((about(folder).or(all), all == Some(true)))
    }

    /// What is known about a folder at once. While a "no" for a whole repository waits, a yes on the disk may be too old, and only
    /// [`look_at`] finds out.
    pub fn about_folder(&self, state_dir: &Path, folder: &str) -> Option<bool> {
        let waiting = self.waiting();
        match waiting.iter().any(|(name, trusted)| name.ends_with('/') && !trusted) {
            true => waiting.get(folder).copied(),
            false => self.about(state_dir, folder, None).ok()?.0,
        }
    }

    /// What the next start would trust, although the user no longer does.
    fn taken_back(&self) -> Vec<String> {
        let answers = self.0.lock().expect(NEVER_POISONED);
        let is_no = |(_, answer): &(&String, &Arc<Answer>)| answer.was_trusted && !answer.trusted;
        answers.iter().filter(is_no).map(|(name, _)| name.clone()).collect()
    }

    /// The answer counts from now on, and the result says how it went on the disk. All names get it there at once. A "no" for a repository
    /// is also one for each working copy that the user trusts on its own, in whichever window they have said that.
    fn write(
        &self,
        writer: &StateWriter,
        names: Vec<String>,
        trusted: bool,
        was_trusted: bool,
    ) -> oneshot::Receiver<io::Result<()>> {
        let unwritten = self.0.clone();
        let mut waiting = unwritten.lock().expect(NEVER_POISONED);
        let was_trusted =
            was_trusted || names.iter().any(|name| waiting.get(name).is_some_and(|last| last.was_trusted));
        if !trusted && names.iter().any(|name| name.ends_with('/')) {
            waiting.retain(|_, earlier| !earlier.trusted); // It can be about another copy. If not, the user is asked again.
        }
        let answer = Arc::new(Answer { trusted, was_trusted });
        waiting.extend(names.iter().map(|name| (name.clone(), answer.clone())));
        drop(waiting);
        self.write_waiting(writer, names)
    }

    /// Writes what the user has said last about these names, and each "no" that the disk does not have. An older "no" for a repository
    /// would otherwise go on to count more than a newer yes that the disk has.
    fn write_waiting(&self, writer: &StateWriter, names: Vec<String>) -> oneshot::Receiver<io::Result<()>> {
        let unwritten = self.0.clone();
        writer.run(move |state_dir| {
            let mut said = unwritten.lock().expect(NEVER_POISONED).clone();
            said.retain(|name, answer| !answer.trusted || names.contains(name));
            if said.is_empty() {
                return Ok(());
            }
            let repositories = said.iter().filter(|(name, answer)| name.ends_with('/') && !answer.trusted);
            let copies: Vec<_> = repositories.flat_map(|(repository, _)| copies_of(repository)).collect();
            state_file::change(state_dir, FILE, |answers: &mut Answers| {
                for (known, answer) in &mut *answers {
                    *answer &= !copies.iter().any(|copy| is_same(known, copy, IGNORES_CAPITALS));
                }
                said.iter().for_each(|(name, answer)| set_answer(answers, name, answer.trusted, IGNORES_CAPITALS));
            })?;
            // A newer answer still waits for its turn.
            let mut waiting = unwritten.lock().expect(NEVER_POISONED);
            waiting.retain(|name, newest| said.get(name).is_none_or(|written| !Arc::ptr_eq(newest, written)));
            Ok(())
        })
    }

    /// Another answer is newer than each yes that waits. At worst the user is asked again.
    fn drop_yes(&self) {
        self.0.lock().expect(NEVER_POISONED).retain(|_, answer| !answer.trusted);
    }
}

const NEVER_POISONED: &str = "no code panics while holding this lock";

/// What there is to know before the user is asked about the open folder.
#[derive(Default)]
struct Looked {
    repository: Option<String>,
    /// Whether the user trusts all working copies of the repository, and whether they trust this folder, by its own answer or by that one.
    trusts_all: bool,
    is_trusted: bool,
}

fn look_at(state_dir: &Path, folder: &str, unwritten: &Unwritten) -> Looked {
    let repository = repository_of(Path::new(folder));
    let (answer, trusts_all) = unwritten.about(state_dir, folder, repository.as_deref()).unwrap_or_default();
    Looked { repository, trusts_all, is_trusted: answer == Some(true) }
}

/// Giving trust and taking it back.
impl Workspace {
    /// Asks whether the user trusts the open folder, unless they trust all working copies of its repository and have not said otherwise.
    pub(crate) fn ask_for_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // What the disk says can still be about an earlier folder at this place.
        let is_new = mem::take(&mut self.opens_new);
        let wants_terminal = mem::take(&mut self.terminals.is_wanted);
        self.look_at_repository(window, cx, move |workspace, looked, window, cx| {
            if looked.is_trusted && !is_new && workspace.trusted.is_none() {
                workspace.trusted = Some(true);
                return workspace.trust_is_known(wants_terminal, window, cx);
            }
            if workspace.is_asking(window) {
                return; // The button "Trust…" stays.
            }
            let question = "Do you trust this folder?";
            let detail = format!(
                "If you do, terminals, language servers, Git, debuggers, tests and programs can run code from it. \
                superedit then also keeps private copies of its files for 30 days, except of those that Git ignores. \
                Otherwise all this is off, and you can still read, edit and save files.\n\n{}",
                workspace.tree.root
            );
            let repository = looked.repository.filter(|_| is_new || !looked.trusts_all);
            let with_others = Rc::new(Cell::new(false));
            let (has_repository, is_on) = (repository.is_some(), with_others.clone());
            let answers = ["Do not trust", "Trust"];
            workspace.ask_user(question, &detail, &answers, window, cx, move |workspace, answer, window, cx| {
                let trusted = match answer {
                    0 => false,
                    1 => true,
                    _ => return,
                };
                workspace.set_trust(trusted, repository.filter(|_| trusted && with_others.get()), cx);
                workspace.trust_is_known(wants_terminal, window, cx);
            });
            if has_repository {
                add_tick("Also trust the other worktrees of this repository, and later ones", is_on, cx);
            }
        });
    }

    /// Whether the user has opened something else while the repository was looked for. A question must not take its place.
    fn is_asking(&self, window: &Window) -> bool {
        self.picking.is_some() || self.new_project.is_some() || window.has_active_prompt()
    }

    fn trust_is_known(&mut self, wants_terminal: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.tell_folder(cx);
        if wants_terminal && self.trusted == Some(true) {
            self.new_terminal(&NewTerminal, window, cx);
        }
    }

    /// Finds the repository of the open folder. Not on the window's thread, because a folder can name a place that never answers. After two
    /// seconds `then` hears of nothing.
    fn look_at_repository(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Looked, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (state_dir, folder) = (self.state_dir.clone(), self.tree.root.clone());
        let unwritten = self.unwritten_trust.clone();
        let found = cx.background_spawn(async move { look_at(&state_dir, &folder, &unwritten) });
        let late = cx.background_executor().timer(LOOK_INTERVAL);
        self.asking_trust = Some(cx.spawn_in(window, async move |workspace, cx| {
            let looked = match select(found, late).await {
                Either::Left((looked, _)) => looked,
                Either::Right(_) => Looked::default(),
            };
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.asking_trust = None;
                cx.notify();
                if let Some(repository) = &looked.repository {
                    workspace.repository = Some(repository.clone());
                }
                if !workspace.has_left() {
                    then(workspace, looked, window, cx);
                }
            });
        }));
    }

    /// The user has answered, for the open folder and perhaps for its whole repository. The backend does not know it yet.
    fn set_trust(&mut self, trusted: bool, repository: Option<String>, cx: &mut Context<Self>) {
        self.stop_closing(); // Or the window could close before the disk has the answer.
        let was_trusted = self.trusted.replace(trusted) == Some(true) || !trusted && repository.is_some();
        let lost = match was_trusted {
            true => {
                "The next start, other windows and agents may still trust this folder, because your answer could not be kept"
            }
            false => "Your answer will be asked for again, because it could not be kept",
        };
        let names = repository.into_iter().chain([self.tree.root.clone()]).collect();
        self.tell_if_lost(lost, self.unwritten_trust.write(&self.state_writer, names, trusted, was_trusted), cx);
    }

    /// Asks once what to trust no longer: the open folder, or with it all working copies of its repository if the user trusts those.
    pub(crate) fn ask_to_stop_trusting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look_at_repository(window, cx, |workspace, looked, window, cx| {
            if workspace.is_asking(window) {
                return;
            }
            let (others, answers) = match looked.repository {
                Some(_) if looked.trusts_all => (
                    " You also trust the other worktrees of this repository, and later ones. \"Only this folder\" leaves them trusted.",
                    &["Cancel", "Only this folder", "All worktrees"][..],
                ),
                // The disk does not answer, or the folder has lost its repository.
                None if workspace.repository.is_some() => (
                    " If you also trust the other worktrees of its repository, they stay trusted.",
                    &["Cancel", "Stop trusting"][..],
                ),
                _ => ("", &["Cancel", "Stop trusting"][..]),
            };
            let detail = format!(
                "These end at once, also in other windows and for agents: terminals, language servers, a debugged program, \
                tests and the work of Git. Unsaved text stays as it is. What the local history holds stays too.{others}\n\n{}",
                workspace.tree.root
            );
            let question = "Stop trusting this folder?";
            workspace.ask_user(question, &detail, answers, window, cx, |workspace, answer, window, cx| {
                if ![1, 2].contains(&answer) {
                    return;
                }
                let was_trusted = workspace.trusted == Some(true);
                workspace.set_trust(false, looked.repository.filter(|_| answer == 2), cx);
                if was_trusted {
                    workspace.end_trust(window, cx);
                }
            });
        });
    }

    /// Looks from time to time whether the user has taken their trust back in another window.
    pub(crate) fn watch_trust(window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |workspace, cx| {
            let mut last = None;
            loop {
                cx.background_executor().timer(LOOK_INTERVAL).await;
                let look = workspace.update(cx, |workspace, _| {
                    let (folder, repository) = (workspace.tree.root.clone(), workspace.repository.clone());
                    let unwritten = workspace.unwritten_trust.clone();
                    let is_trusted = workspace.trusted == Some(true);
                    is_trusted.then(|| (workspace.state_dir.clone(), folder, repository, unwritten))
                });
                let Ok(look) = look else { return };
                let Some((state_dir, folder, repository, unwritten)) = look else {
                    last = None;
                    continue;
                };
                // Not on the thread that writes, which can wait for other windows. A file that cannot be read at the moment says nothing.
                let answers = cx.background_spawn(async move {
                    let about = |unwritten: &Unwritten| unwritten.about(&state_dir, &folder, repository.as_deref());
                    Ok::<_, io::Error>((about(&unwritten)?.0, about(&Unwritten::default())?.0))
                });
                let Ok((answer, on_disk)) = answers.await else { continue };
                // If the disk does not have the yes of this window, only a "no" that was not there before is newer.
                let was_no = last.replace(on_disk).is_none_or(|last| last == Some(false));
                let is_gone = answer != Some(true) || on_disk == Some(false) && !was_no;
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    if is_gone && workspace.trusted == Some(true) && !workspace.has_left() {
                        workspace.trusted = Some(false);
                        workspace.unwritten_trust.drop_yes();
                        workspace.end_trust(window, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// Whether the disk has every "no" of this window, so that it may close. If not, it is written once more. Then closing goes on, or the
    /// user hears who would still trust the folder. For another folder, the window stays and has the "no".
    pub(crate) fn keeps_no(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let taken_back = self.unwritten_trust.taken_back();
        if taken_back.is_empty() || self.next.is_some() {
            return true;
        }
        if self.keeping_no.is_some() {
            return false; // Otherwise someone who tries again and again would wait for ever.
        }
        let written = self.unwritten_trust.write_waiting(&self.state_writer, taken_back.clone());
        let late = cx.background_executor().timer(LAST_WRITES);
        self.keeping_no = Some(cx.spawn_in(window, async move |workspace, cx| {
            let problem = match select(written, late).await {
                Either::Left((Ok(Ok(())), _)) => None,
                Either::Left((Ok(Err(error)), _)) => Some(error.to_string()),
                _ => Some("the disk does not answer".into()),
            };
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.keeping_no = None;
                let Some(problem) = problem else { return workspace.end(Ending::Window, window, cx) };
                let detail = format!(
                    "That you no longer trust it could not be kept: {problem}. The next start, other windows and agents may still \
                    trust it.\n\n{}",
                    taken_back.join("\n")
                );
                let answers = ["Keep the window open", "Close anyway"];
                let (question, hold) = ("This folder may still be trusted", workspace.hold_requests());
                workspace.ask_user(question, &detail, &answers, window, cx, move |workspace, answer, window, cx| {
                    drop(hold);
                    match answer {
                        1 => workspace.end(Ending::Window, window, cx),
                        _ => workspace.stop_closing(), // The user may have closed the window again meanwhile.
                    }
                });
            });
        }));
        false
    }
}
