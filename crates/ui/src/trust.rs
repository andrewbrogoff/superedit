//! Remembers which folders the user trusts, so that each is asked about only once.
//!
//! The answers are in one small file, such as `{"/home/ann/project": true}`. If it is lost or damaged, the user is asked again.
//! Another one has the repositories of which the user trusts all working copies, also later ones, by their Git folders. An answer for the
//! folder itself counts first, so a "no" for one copy wins. Which repository a folder belongs to says [`repository_of`].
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
const REPOSITORIES: &str = "trusted-repositories.json";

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
    let is_yes = is_yes(state_dir, name, || repository_of(folder)).ok()?;
    // It may be gone since, or a link may have taken its place, and the user was not asked about where that leads. This comes last,
    // because reading the answers can take a while.
    Some(is_yes && folder.is_dir() && real_folder(folder) == folder)
}

/// What the disk says about a folder, or else about its repository.
fn is_yes(state_dir: &Path, folder: &str, repository: impl FnOnce() -> Option<String>) -> io::Result<bool> {
    if let Some(answer) = remembered(state_dir, FILE, folder)? {
        return Ok(answer);
    }
    let Some(repository) = repository() else { return Ok(false) };
    Ok(remembered(state_dir, REPOSITORIES, &repository)? == Some(true))
}

/// What the user said about a folder or a repository, or `None` if they were not asked yet.
fn remembered(state_dir: &Path, file: &str, path: &str) -> io::Result<Option<bool>> {
    Ok(state_file::read::<BTreeMap<String, bool>>(state_dir, file)?.remove(path))
}

fn remember(state_dir: &Path, file: &str, path: &str, trusted: bool) -> io::Result<()> {
    state_file::change(state_dir, file, |answers: &mut BTreeMap<String, bool>| {
        answers.insert(path.into(), trusted);
    })
}

/// Forgets what the user said about a folder and about what is in it.
pub(crate) fn forget(state_dir: &Path, folder: &str) -> io::Result<()> {
    state_file::forget_folder(state_dir, FILE, folder)?;
    state_file::forget_folder(state_dir, REPOSITORIES, folder)
}

/// What the user has said in this window and the disk does not have yet, by the file and the path in it. It goes along when the window
/// opens another folder: after five seconds that no longer waits for the disk, and would find the old answer there. One that cannot be
/// written stays valid here.
#[derive(Clone, Default)]
pub(crate) struct Unwritten(Arc<Mutex<BTreeMap<Key, Arc<Answer>>>>);

type Key = (&'static str, String);

struct Answer {
    trusted: bool,
    /// Whether the user has trusted the folder before, so that the disk may still say so.
    was_trusted: bool,
}

const NO_LONGER: Answer = Answer { trusted: false, was_trusted: true };

impl Unwritten {
    fn get(&self, file: &'static str, path: &str) -> Option<bool> {
        self.0.lock().expect(NEVER_POISONED).get(&(file, path.to_owned())).map(|answer| answer.trusted)
    }

    /// What the user said last about a folder or a repository.
    pub fn or_remembered(&self, state_dir: &Path, file: &'static str, path: &str) -> Option<bool> {
        // A damaged file holds no answer.
        self.get(file, path).or_else(|| remembered(state_dir, file, path).unwrap_or_default())
    }

    /// What the next start would trust, although the user no longer does.
    fn taken_back(&self) -> Vec<Key> {
        let answers = self.0.lock().expect(NEVER_POISONED);
        let is_no = |(_, answer): &(&Key, &Arc<Answer>)| answer.was_trusted && !answer.trusted;
        answers.iter().filter(is_no).map(|(key, _)| key.clone()).collect()
    }

    /// The answer counts from now on, and the result says how it went on the disk.
    fn write(&self, writer: &StateWriter, key: Key, answer: Answer) -> oneshot::Receiver<io::Result<()>> {
        let unwritten = self.0.clone();
        let mut answers = unwritten.lock().expect(NEVER_POISONED);
        let was_trusted = answer.was_trusted || answers.get(&key).is_some_and(|before| before.was_trusted);
        let trusted = answer.trusted;
        let answer = Arc::new(Answer { trusted, was_trusted });
        answers.insert(key.clone(), answer.clone());
        drop(answers);
        writer.run(move |state_dir| {
            remember(state_dir, key.0, &key.1, trusted)?;
            // A newer answer still waits for its turn.
            let mut unwritten = unwritten.lock().expect(NEVER_POISONED);
            if unwritten.get(&key).is_some_and(|newest| Arc::ptr_eq(newest, &answer)) {
                unwritten.remove(&key);
            }
            Ok(())
        })
    }
}

const NEVER_POISONED: &str = "no code panics while holding this lock";

/// The repository that says that the open folder is a working copy of it.
struct Repository {
    git_folder: String,
    /// Whether the user trusts all its working copies, and the folders of those that they also trust on their own.
    is_trusted: bool,
    trusted_copies: Vec<String>,
}

fn look_at(state_dir: &Path, folder: &str, unwritten: &Unwritten) -> Option<Repository> {
    let git_folder = repository_of(Path::new(folder))?;
    let is_yes = |file, path: &str| unwritten.or_remembered(state_dir, file, path) == Some(true);
    let is_trusted = is_yes(REPOSITORIES, &git_folder);
    let mut trusted_copies = if is_trusted { copies_of(Path::new(&git_folder)) } else { Vec::new() };
    trusted_copies.retain(|copy| is_yes(FILE, copy));
    Some(Repository { git_folder, is_trusted, trusted_copies })
}

/// Giving trust and taking it back.
impl Workspace {
    /// Asks whether the user trusts the open folder, unless they trust all working copies of its repository and have not said otherwise.
    pub(crate) fn ask_for_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // What the disk says can still be about an earlier folder at this place.
        let is_new = mem::take(&mut self.opens_new);
        let wants_terminal = mem::take(&mut self.terminals.is_wanted);
        self.look_at_repository(window, cx, move |workspace, repository, window, cx| {
            let is_trusted = !is_new && repository.as_ref().is_some_and(|repository| repository.is_trusted);
            if is_trusted && workspace.trusted.is_none() {
                workspace.trusted = Some(true);
                return workspace.trust_is_known(wants_terminal, window, cx);
            }
            // The user has opened something else meanwhile, and this must not take its place. The button "Trust…" stays.
            if workspace.picking.is_some() || workspace.new_project.is_some() || window.has_active_prompt() {
                return;
            }
            let question = "Do you trust this folder?";
            let detail = format!(
                "If you do, terminals, language servers, Git, debuggers, tests and programs can run code from it. \
                superedit then also keeps private copies of its files for 30 days, except of those that Git ignores. \
                Otherwise all this is off, and you can still read, edit and save files.\n\n{}",
                workspace.tree.root
            );
            let git_folder = repository.filter(|_| !is_trusted).map(|repository| repository.git_folder);
            let with_others = Rc::new(Cell::new(false));
            let (has_repository, is_on) = (git_folder.is_some(), with_others.clone());
            let answers = ["Do not trust", "Trust"];
            workspace.ask_user(question, &detail, &answers, window, cx, move |workspace, answer, window, cx| {
                let trusted = match answer {
                    0 => false,
                    1 => true,
                    _ => return,
                };
                workspace.set_trust(trusted, cx);
                if let Some(git_folder) = git_folder.filter(|_| trusted && with_others.get()) {
                    workspace.write_trust(REPOSITORIES, git_folder, Answer { trusted, was_trusted: false }, cx);
                }
                workspace.trust_is_known(wants_terminal, window, cx);
            });
            if has_repository {
                add_tick("Also trust the other worktrees of this repository, and later ones", is_on, cx);
            }
        });
    }

    fn trust_is_known(&mut self, wants_terminal: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.tell_folder(cx);
        if wants_terminal && self.trusted == Some(true) {
            self.new_terminal(&NewTerminal, window, cx);
        }
    }

    /// Finds the repository of the open folder. Not on the window's thread, because a folder can name a place that never answers. After two
    /// seconds `then` hears of none.
    fn look_at_repository(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<Repository>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (state_dir, folder) = (self.state_dir.clone(), self.tree.root.clone());
        let unwritten = self.unwritten_trust.clone();
        let found = cx.background_spawn(async move { look_at(&state_dir, &folder, &unwritten) });
        let late = cx.background_executor().timer(LOOK_INTERVAL);
        self.asking_trust = Some(cx.spawn_in(window, async move |workspace, cx| {
            let repository = match select(found, late).await {
                Either::Left((repository, _)) => repository,
                Either::Right(_) => None,
            };
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.asking_trust = None;
                cx.notify();
                if let Some(repository) = &repository {
                    workspace.repository = Some(repository.git_folder.clone());
                }
                if !workspace.has_left() {
                    then(workspace, repository, window, cx);
                }
            });
        }));
    }

    /// The user has answered. The backend does not know it yet.
    pub(crate) fn set_trust(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.stop_closing(); // Or the window could close before the disk has the answer.
        let was_trusted = self.trusted.replace(trusted) == Some(true);
        self.write_trust(FILE, self.tree.root.clone(), Answer { trusted, was_trusted }, cx);
    }

    fn write_trust(&self, file: &'static str, path: String, answer: Answer, cx: &mut Context<Self>) {
        let lost = match answer.was_trusted {
            true => {
                "The next start, other windows and agents may still trust this folder, because your answer could not be kept"
            }
            false => "Your answer will be asked for again, because it could not be kept",
        };
        self.tell_if_lost(lost, self.unwritten_trust.write(&self.state_writer, (file, path), answer), cx);
    }

    /// Asks once what to trust no longer: the open folder, or with it all working copies of its repository if the user trusts those.
    pub(crate) fn ask_to_stop_trusting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look_at_repository(window, cx, |workspace, repository, window, cx| {
            let repository = repository.filter(|repository| repository.is_trusted);
            let (others, answers) = match repository {
                Some(_) => (
                    " You also trust the other worktrees of this repository, and later ones.",
                    &["Cancel", "Only this folder", "All worktrees"][..],
                ),
                None => ("", &["Cancel", "Stop trusting"][..]),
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
                workspace.set_trust(false, cx);
                if let Some(repository) = repository.filter(|_| answer == 2) {
                    workspace.write_trust(REPOSITORIES, repository.git_folder, NO_LONGER, cx);
                    for copy in repository.trusted_copies {
                        workspace.write_trust(FILE, copy, NO_LONGER, cx);
                    }
                }
                if was_trusted {
                    workspace.end_trust(window, cx);
                }
            });
        });
    }

    /// Looks from time to time whether the user has taken their trust back in another window.
    pub(crate) fn watch_trust(window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |workspace, cx| {
            loop {
                cx.background_executor().timer(LOOK_INTERVAL).await;
                let look = workspace.update(cx, |workspace, _| {
                    let (folder, repository) = (workspace.tree.root.clone(), workspace.repository.clone());
                    // An answer of this window that the disk does not have yet is newer.
                    let is_newer = |file, path: &String| workspace.unwritten_trust.get(file, path).is_some();
                    let is_known = workspace.trusted != Some(true)
                        || is_newer(FILE, &folder)
                        || repository.iter().any(|repository| is_newer(REPOSITORIES, repository));
                    (!is_known).then(|| (workspace.state_dir.clone(), folder, repository))
                });
                let Ok(look) = look else { return };
                let Some((state_dir, folder, repository)) = look else { continue };
                // Not on the thread that writes, which can wait for other windows. A file that cannot be read at the moment says nothing.
                let answer = cx.background_spawn(async move { is_yes(&state_dir, &folder, || repository) }).await;
                let is_gone = answer.is_ok_and(|is_yes| !is_yes);
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    if is_gone && workspace.trusted == Some(true) && !workspace.has_left() {
                        workspace.trusted = Some(false);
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
        let Some(first) = taken_back.first().filter(|_| self.next.is_none()) else { return true };
        if self.keeping_no.is_some() {
            return false; // Otherwise someone who tries again and again would wait for ever.
        }
        let written = self.unwritten_trust.write(&self.state_writer, first.clone(), NO_LONGER);
        let late = cx.background_executor().timer(LAST_WRITES);
        self.keeping_no = Some(cx.spawn_in(window, async move |workspace, cx| {
            let problem = match select(written, late).await {
                Either::Left((Ok(Ok(())), _)) => None,
                Either::Left((Ok(Err(error)), _)) => Some(error.to_string()),
                _ => Some("the disk does not answer".into()),
            };
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                workspace.keeping_no = None;
                let Some(problem) = problem else {
                    // The next one, if the user has taken their trust back in several folders.
                    if workspace.keeps_no(window, cx) {
                        workspace.end(Ending::Window, window, cx);
                    }
                    return;
                };
                let detail = format!(
                    "That you no longer trust it could not be kept: {problem}. The next start, other windows and agents may still \
                    trust it.\n\n{}",
                    taken_back.iter().map(|(_, path)| path.as_str()).collect::<Vec<_>>().join("\n")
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
