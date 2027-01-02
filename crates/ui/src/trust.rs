//! Remembers which folders the user trusts, so that each is asked about only once.
//!
//! The answers are in one small file, such as `{"/home/ann/project": true}`. If it is lost or damaged, the user is asked again.
//!
//! The user can take their trust back. Every window with the folder and every `superedit mcp` looks into the file every two seconds, so a
//! "no" counts for all of them. A "yes" in one window starts nothing in another one.

use crate::state_file::{self, StateWriter};
use crate::terminal_panel::Ending;
use crate::workspace::{LAST_WRITES, LOOK_INTERVAL, Workspace};
use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui::{AppContext, Context, Window};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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
    let is_yes = remembered(state_dir, name).ok()? == Some(true);
    // It may be gone since, or a link may have taken its place, and the user was not asked about where that leads. This comes last,
    // because reading the answers can take a while.
    Some(is_yes && folder.is_dir() && real_folder(folder) == folder)
}

/// What the user said about a folder, or `None` if they were not asked yet.
fn remembered(state_dir: &Path, folder: &str) -> io::Result<Option<bool>> {
    Ok(state_file::read::<BTreeMap<String, bool>>(state_dir, FILE)?.remove(folder))
}

fn remember(state_dir: &Path, folder: &str, trusted: bool) -> io::Result<()> {
    state_file::change(state_dir, FILE, |answers: &mut BTreeMap<String, bool>| {
        answers.insert(folder.into(), trusted);
    })
}

/// What the user has said in this window and the disk does not have yet, by folder. It goes along when the window opens another folder:
/// after five seconds that no longer waits for the disk, and would find the old answer there. One that cannot be written stays valid here.
#[derive(Clone, Default)]
pub(crate) struct Unwritten(Arc<Mutex<BTreeMap<String, Arc<Answer>>>>);

struct Answer {
    trusted: bool,
    /// Whether the user has trusted the folder before, so that the disk may still say so.
    was_trusted: bool,
}

impl Unwritten {
    fn get(&self, folder: &str) -> Option<bool> {
        self.0.lock().expect(NEVER_POISONED).get(folder).map(|answer| answer.trusted)
    }

    /// What the user said last about a folder.
    pub fn or_remembered(&self, state_dir: &Path, folder: &str) -> Option<bool> {
        // A damaged file holds no answer.
        self.get(folder).or_else(|| remembered(state_dir, folder).unwrap_or_default())
    }

    /// The folders that the next start would trust, although the user no longer does.
    fn taken_back(&self) -> Vec<String> {
        let answers = self.0.lock().expect(NEVER_POISONED);
        let is_no = |(_, answer): &(&String, &Arc<Answer>)| answer.was_trusted && !answer.trusted;
        answers.iter().filter(is_no).map(|(folder, _)| folder.clone()).collect()
    }

    /// The answer counts from now on, and the result says how it went on the disk.
    fn write(&self, writer: &StateWriter, folder: &str, answer: Answer) -> oneshot::Receiver<io::Result<()>> {
        let (folder, unwritten) = (folder.to_owned(), self.0.clone());
        let mut answers = unwritten.lock().expect(NEVER_POISONED);
        let was_trusted = answer.was_trusted || answers.get(&folder).is_some_and(|before| before.was_trusted);
        let trusted = answer.trusted;
        let answer = Arc::new(Answer { trusted, was_trusted });
        answers.insert(folder.clone(), answer.clone());
        drop(answers);
        writer.run(move |state_dir| {
            remember(state_dir, &folder, trusted)?;
            // A newer answer still waits for its turn.
            let mut unwritten = unwritten.lock().expect(NEVER_POISONED);
            if unwritten.get(&folder).is_some_and(|newest| Arc::ptr_eq(newest, &answer)) {
                unwritten.remove(&folder);
            }
            Ok(())
        })
    }
}

const NEVER_POISONED: &str = "no code panics while holding this lock";

/// Giving trust and taking it back.
impl Workspace {
    /// The user has answered. The backend does not know it yet.
    pub(crate) fn set_trust(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.stop_closing(); // Or the window could close before the disk has the answer.
        let was_trusted = self.trusted.replace(trusted) == Some(true);
        let lost = match was_trusted {
            true => {
                "The next start, other windows and agents may still trust this folder, because your answer could not be kept"
            }
            false => "Your answer will be asked for again, because it could not be kept",
        };
        let answer = Answer { trusted, was_trusted };
        self.tell_if_lost(lost, self.unwritten_trust.write(&self.state_writer, &self.tree.root, answer), cx);
    }

    pub(crate) fn ask_to_stop_trusting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detail = format!(
            "These end at once, also in other windows and for agents: terminals, language servers, a debugged program, tests and the \
            work of Git. Unsaved text stays as it is. What the local history holds stays too.\n\n{}",
            self.tree.root
        );
        let answers = ["Cancel", "Stop trusting"];
        self.ask_user("Stop trusting this folder?", &detail, &answers, window, cx, |workspace, answer, window, cx| {
            if answer == 1 {
                let was_trusted = workspace.trusted == Some(true);
                workspace.set_trust(false, cx);
                if was_trusted {
                    workspace.end_trust(window, cx);
                }
            }
        });
    }

    /// Looks from time to time whether the user has taken their trust back in another window.
    pub(crate) fn watch_trust(window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |workspace, cx| {
            let mut last = None;
            loop {
                cx.background_executor().timer(LOOK_INTERVAL).await;
                let look = workspace.update(cx, |workspace, _| {
                    let folder = workspace.tree.root.clone();
                    let is_written = workspace.unwritten_trust.get(&folder).is_none();
                    (workspace.trusted == Some(true)).then(|| (workspace.state_dir.clone(), folder, is_written))
                });
                let Ok(look) = look else { return };
                let Some((state_dir, folder, is_written)) = look else {
                    last = None;
                    continue;
                };
                // Not on the thread that writes, which can wait for other windows. A file that cannot be read at the moment says nothing.
                let answer = cx.background_spawn(async move { remembered(&state_dir, &folder) }).await;
                let Ok(answer) = answer else { continue };
                // If the disk does not have the yes of this window, only a "no" that was not there before is newer.
                let was_no = last.replace(answer).is_none_or(|last| last == Some(false));
                let is_new_no = answer == Some(false) && !was_no;
                let is_gone = if is_written { answer != Some(true) } else { is_new_no };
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
        let folders = self.unwritten_trust.taken_back();
        let Some(folder) = folders.first().filter(|_| self.next.is_none()) else { return true };
        if self.keeping_no.is_some() {
            return false; // Otherwise someone who tries again and again would wait for ever.
        }
        let written =
            self.unwritten_trust.write(&self.state_writer, folder, Answer { trusted: false, was_trusted: true });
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
                    folders.join("\n")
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
