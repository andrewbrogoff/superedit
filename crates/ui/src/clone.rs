//! "Clone a repository": the box of [`new_project`](crate::new_project) with an address in place of the kind and the ticks.
//!
//! All that the two have in common is there. Here is what only a clone has: the name that goes with the address, what Git says meanwhile, and a
//! clone that is whole but could not get its name. That one is never thrown away, and the next try only moves it.

use crate::document::explain;
use crate::editor::Editor;
use crate::find::fill;
use crate::new_project::{Made, Place, Problem, ask_for, says_step};
use crate::workspace::Workspace;
use futures::StreamExt;
use gpui::{AsyncWindowContext, Context, Entity, WeakEntity, Window};
use protocol::{Event, Request, Response, ToUi, clone_address};
use std::mem;

/// What the box has for a clone.
pub(crate) struct Source {
    pub address: Entity<Editor>,
    /// The name in the address.
    taken: String,
    /// What the field for the name got from it last. While it has that, or nothing, it goes with the address.
    given: String,
    /// A clone that only has to get its name: its address, and where it is.
    finished: Option<(String, String)>,
}

impl Source {
    /// The address, and where the clone of it is if there is one already.
    pub fn wanted(&self, cx: &Context<Workspace>) -> (String, Option<String>) {
        let address = self.address.read(cx).document.text().trim().to_owned();
        let finished = self.finished.as_ref().filter(|(its_address, _)| *its_address == address);
        (address, finished.map(|(_, folder)| folder.clone()))
    }
}

impl Workspace {
    pub(crate) fn ask_for_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = Self::form_field("Address", cx);
        self.open_box(Some(Source { address, taken: String::new(), given: String::new(), finished: None }), window, cx);
    }

    /// Takes the name from the address, unless the user has chosen one.
    pub(crate) fn follow_address(&mut self, cx: &mut Context<Self>) {
        let Some(new) = &mut self.new_project else { return };
        let Some(source) = &mut new.source else { return };
        let address = source.address.read(cx).document.text();
        let taken = clone_address(&address).map_or("", |(_, name)| name);
        let name = new.name.read(cx).document.text();
        let before = mem::replace(&mut source.taken, taken.into());
        if taken == before {
            return;
        }
        if name.is_empty() || name == source.given {
            source.given = taken.into();
            fill(&new.name, taken.into(), taken.len(), cx);
        } else {
            source.given.clear(); // The user may go back to that name, and then it is their own.
        }
    }

    /// Whether something would be lost if the window closed now.
    pub(crate) fn is_cloning(&self) -> bool {
        self.new_project.as_ref().is_some_and(|new| new.source.is_some() && new.making.is_some())
    }

    fn keep_finished(&mut self, finished: Option<(String, String)>) {
        if let Some(source) = self.new_project.as_mut().and_then(|new| new.source.as_mut()) {
            source.finished = finished;
        }
    }
}

/// What can be there if nobody was left to tidy up.
pub(crate) fn left_over(path: &str) -> String {
    format!("A part of it may be left beside {path}, in a folder whose name begins with .superedit-clone.")
}

pub(crate) async fn clone(
    workspace: &WeakEntity<Workspace>,
    place: Place,
    address: String,
    finished: Option<String>,
    cx: &mut AsyncWindowContext,
) -> Result<Made, Problem> {
    let its_address = address.clone();
    let body = |path, parent| Request::Clone { address, path, parent, finished };
    let (path, mut link) = ask_for(workspace, place, body, cx).await?;
    loop {
        match link.receive.next().await {
            Some(ToUi::Response { id: 1, result: Ok(Response::Cloned { folder, elsewhere: None, remarks }) }) => {
                let missing = Some(remarks).filter(|remarks| !remarks.is_empty()).into_iter().collect();
                return Ok(Made { what: "The clone", folder, main_file: None, missing });
            }
            Some(ToUi::Response { id: 1, result: Ok(Response::Cloned { folder, elsewhere: Some(why), remarks }) }) => {
                let _ =
                    workspace.update(cx, |workspace, _| workspace.keep_finished(Some((its_address, folder.clone()))));
                let text = format!(
                    "The clone is whole, but it is still in {folder}, because it cannot be moved: {}. Choose another \
                     name or place, and it is moved there without another download. {remarks}",
                    explain(why)
                );
                return Err(Problem { text: text.trim_end().into(), folder: Some(folder), is_new: true });
            }
            Some(ToUi::Response { id: 1, result: Err(failure) }) => {
                let _ = workspace.update(cx, |workspace, _| workspace.keep_finished(None));
                return Err(format!("The repository was not cloned.\n{}", explain(failure)).into());
            }
            Some(ToUi::Event(Event::Cloning { step, percent })) => says_step(workspace, step, Some(percent), cx),
            Some(_) => {} // Which programs run, and the answer to Stop.
            None => {
                let text = "The repository was not cloned: the backend ended meanwhile.";
                return Err(format!("{text} {}", left_over(&path)).into());
            }
        }
    }
}
