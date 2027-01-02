//! The list of branches: switching to one, and making a new one.
//!
//! It opens from the bar on top or with a key, in the box that also goes to files. Git decides whether a switch is possible, and refuses if
//! a change would be lost. We never help that along: the user reads why, and nothing is put away or thrown away for them.
//!
//! What follows from a switch needs no code here. The backend sees the files change, as it does after a switch in a terminal.
//!
//! Text that is not saved stays in the window. Each document knows the file that it is based on, so saving it over another file asks first.

use crate::backend::Asked;
use crate::document::{explain, name_of};
use crate::git::{Job, UNTRUSTED};
use crate::go_to::Purpose;
use crate::keys::ChooseBranch;
use crate::picker::Row;
use crate::workspace::Workspace;
use futures::channel::oneshot;
use gpui::{Context, Window};
use protocol::{Branch, Failure, GitRequest, Request, Response, SwitchTo};
use std::path::Path;

const NOT_SWITCHED: &str = "The branch was not switched";

#[derive(Default)]
pub(crate) struct Branches {
    /// What Git has said since the box was opened, or why there is no list.
    listed: Option<Result<Vec<Branch>, String>>,
    /// What each line of the box stands for. `None` is for a new branch.
    offered: Vec<Option<Branch>>,
}

/// The box.
impl Workspace {
    pub(crate) fn choose_branch(&mut self, _: &ChooseBranch, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.is_none() {
            return;
        }
        self.open_picker(Purpose::Branch, "Switch to a branch", "A part of its name".into(), window, cx);
        self.branches = Branches::default();
        if self.trusted == Some(true) {
            let answer = self.request(Request::Git(GitRequest::Branches), cx);
            cx.spawn_in(window, async move |workspace, cx| {
                let listed = match answer.await {
                    Ok(Response::Branches(branches)) => Ok(branches),
                    Ok(_) => return,
                    Err(failure) => Err(explain(failure)),
                };
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.branches.listed = Some(listed);
                    workspace.show_branches(None, window, cx);
                });
            })
            .detach();
        } else {
            self.branches.listed = Some(Err(UNTRUSTED.into()));
        }
        self.show_branches(None, window, cx);
    }

    /// Shows what fits the text of the field, if one of the two boxes for branches is open. `refusal` says why the last Enter did nothing.
    pub(crate) fn show_branches(&mut self, refusal: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, purpose)) = self.picking.as_ref().map(|open| (open.view.clone(), open.purpose)) else { return };
        if purpose == Purpose::NewBranch {
            let about = "It begins at the last commit here. What is not committed stays as it is.";
            let news = refusal.unwrap_or(about.into());
            view.update(cx, |view, cx| view.show(Vec::new(), Some(news), false, cx));
            return;
        }
        if purpose != Purpose::Branch {
            return;
        }
        let text = view.read(cx).text(cx);
        let typed = text.trim();
        let fits = |branch: &&Branch| branch.name.to_lowercase().contains(&typed.to_lowercase());
        let mut offered: Vec<Option<Branch>> = Vec::new();
        let mut news = None;
        match &self.branches.listed {
            None => news = Some("Asking Git…".into()),
            Some(Err(reason)) => news = Some(reason.clone()),
            Some(Ok(branches)) => {
                offered.extend(branches.iter().filter(fits).cloned().map(Some));
                offered.sort_by_key(|branch| branch.as_ref().is_some_and(|branch| branch.name != typed));
                if offered.is_empty() && !typed.is_empty() {
                    news = Some("No branch has this in its name.".into());
                }
                // First, so that it is seen in a long list. But whoever types wants what fits, and Enter takes the first line.
                offered.insert(if typed.is_empty() { 0 } else { offered.len() }, None);
            }
        }
        let rows = offered.iter().map(Option::as_ref).map(row).collect();
        let more_come = self.branches.listed.is_none();
        self.branches.offered = offered;
        if view.update(cx, |view, cx| view.show(rows, refusal.or(news), more_come, cx)) {
            self.take_branch(window, cx); // Enter was pressed before the lines were there.
        }
    }

    /// Goes to the chosen branch, or asks for the name of a new one.
    pub(crate) fn take_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.picking.as_ref().map(|open| open.view.clone()) else { return };
        let one_comes = self.branches.listed.is_none();
        let taken = view.update(cx, |view, _| view.take(one_comes));
        let Some(taken) = taken.and_then(|index| self.branches.offered.get(index).cloned()) else { return };
        let Some(branch) = taken else {
            let typed = view.read(cx).text(cx).trim().to_owned();
            self.open_picker(Purpose::NewBranch, "Make a new branch", "Its name".into(), window, cx);
            if let Some(open) = &self.picking {
                open.view.update(cx, |view, cx| view.fill(typed, cx));
            }
            return self.show_branches(None, window, cx);
        };
        if branch.elsewhere.is_some() {
            return; // Below the list stands why.
        }
        if branch.is_current {
            return self.close_picker(window, cx);
        }
        if let Some(reason) = self.why_not_now() {
            return self.show_branches(Some(reason), window, cx);
        }
        self.close_picker(window, cx);
        self.ask_before_switch(branch, window, cx);
    }

    /// Makes the branch whose name is in the field. The box stays open until Git has taken the name.
    pub(crate) fn make_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.picking.as_ref().map(|open| open.view.read(cx).text(cx).trim().to_owned()) else {
            return;
        };
        if name.is_empty() {
            return; // The field says what it waits for.
        }
        match self.why_not_now() {
            Some(reason) => self.show_branches(Some(reason), window, cx),
            None => self.switch(SwitchTo::New(name), window, cx),
        }
    }
}

/// Switching.
impl Workspace {
    /// The user can stop only the last work of Git, so there is one at a time.
    fn why_not_now(&self) -> Option<String> {
        self.git.work.as_ref().map(|work| format!("Git is still busy with a {}.", work.job.name()))
    }

    fn ask_before_switch(&mut self, branch: Branch, window: &mut Window, cx: &mut Context<Self>) {
        let Branch { name, is_remote, .. } = branch;
        let to = if is_remote { SwitchTo::Remote(name.clone()) } else { SwitchTo::Local(name.clone()) };
        // Git waits for what is being saved.
        let editors = self.editors.iter().filter(|editor| !self.is_being_saved(editor, cx));
        let documents = editors.map(|editor| &editor.read(cx).document);
        let inside = documents.filter(|document| document.is_unsaved()).filter_map(|document| document.path());
        let inside: Vec<_> = inside.filter(|path| Path::new(path).starts_with(&self.tree.root)).collect();
        let (who, its_file) = match inside[..] {
            [] => return self.switch(to, window, cx),
            [path] => (format!("{} has", name_of(Some(path))), "If its file is another one there"),
            _ => (format!("{} files have", inside.len()), "If a file is another one there"),
        };
        let question = format!("Switch to {name} with unsaved text?");
        let detail = format!(
            "{who} changes that are not saved. They stay in this window, and do not belong to either branch. \
            {its_file}, you are asked before your text replaces it."
        );
        self.ask_user(&question, &detail, &["Cancel", "Switch"], window, cx, move |workspace, answer, window, cx| {
            if answer != 1 {
                return;
            }
            match workspace.why_not_now() {
                Some(reason) => workspace.tell(format!("{NOT_SWITCHED}. {reason}"), cx),
                None => workspace.switch(to, window, cx),
            }
        });
    }

    fn switch(&mut self, to: SwitchTo, window: &mut Window, cx: &mut Context<Self>) {
        let (SwitchTo::Local(name) | SwitchTo::Remote(name) | SwitchTo::New(name)) = to.clone();
        let (send, receive) = oneshot::channel();
        self.ask(Request::Git(GitRequest::Switch(to)), Asked::Once(send), cx);
        self.work_begins(Job::Switch(name), cx);
        cx.spawn_in(window, async move |workspace, cx| {
            let answer = receive.await.ok();
            let _ = workspace.update_in(cx, |workspace, window, cx| workspace.switch_is_over(answer, window, cx));
        })
        .detach();
    }

    /// `answer` is `None` if the backend ended meanwhile.
    fn switch_is_over(
        &mut self,
        answer: Option<Result<Response, Failure>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(work) = self.git.work.take() else { return };
        let asks_for_name = self.picking.as_ref().is_some_and(|open| open.purpose == Purpose::NewBranch);
        let (switched, has_begun, said) = match answer {
            Some(Ok(Response::Switched { switched, has_begun, said })) => (switched, has_begun, said),
            Some(answer) => (false, false, answer.err().map(explain).unwrap_or_default()),
            None => {
                let text = "Nobody knows whether the branch was switched, because the backend ended meanwhile. \
                    Look at its name in the bar on top.";
                self.tell(text.into(), cx);
                (true, false, String::new())
            }
        };
        if switched {
            if asks_for_name {
                self.close_picker(window, cx);
            }
            if !said.is_empty() {
                self.show_output("The branch was switched, and this was printed", &said, cx);
            }
        } else if asks_for_name && !work.is_stopping {
            self.show_branches(Some(said.trim_start_matches("fatal: ").into()), window, cx);
        } else {
            let title = match (work.is_stopping, has_begun) {
                (true, false) => "The switch was stopped",
                (true, true) => "The switch was stopped. Some files may be those of the other branch already",
                (false, false) => NOT_SWITCHED,
                (false, true) => "The branch was not switched. Some files may be those of the other branch already",
            };
            self.show_output(title, if said.is_empty() { "Nothing was printed." } else { &said }, cx);
        }
        self.look_at_everything(cx); // Where changes are not told, such as on a disk in the network, this is how they are seen.
    }
}

/// A line of the list. `None` is for a new branch.
fn row(branch: Option<&Branch>) -> Row {
    let Some(Branch { name, is_remote, is_current, elsewhere }) = branch else {
        let about = "From the last commit here. You are asked for its name.";
        return Row { label: "New branch…".into(), about: about.into(), ..Default::default() };
    };
    let (detail, about) = match elsewhere {
        Some(folder) => (
            format!("in {folder}"),
            format!("Git allows a branch in one folder at a time, and this one is checked out in {folder}."),
        ),
        None if *is_current => ("current".into(), String::new()),
        None if *is_remote => ("remote".into(), "Makes a local branch that follows this one.".into()),
        None => (String::new(), String::new()),
    };
    Row {
        key: format!("{is_remote} {name}"),
        label: name.clone(),
        detail,
        about,
        end_counts: elsewhere.is_some(),
        is_faint: false,
    }
}
