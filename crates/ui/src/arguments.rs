//! The arguments that the user types for a program, such as `--name "two words" -v`. Each start of it gets them, with the debugger
//! or without. Tests get none.
//!
//! They are typed in the box of `picker`, and `text::split_arguments` reads them. They are kept as they were typed, in the state folder by
//! folder and program, and never in the project. A program that is renamed in superedit keeps its own. So does one that is gone, because
//! the next build or another branch brings it back.

use crate::document::name_of;
use crate::go_to::Purpose;
use crate::state_file;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::collections::BTreeMap;
use std::mem;
use std::path::Path;

const FILE: &str = "arguments.json";

/// What the file holds: for each folder, what the user typed for each program.
type Kept = BTreeMap<String, BTreeMap<String, String>>;

impl Workspace {
    /// Takes over what was typed for the programs of the folder that is being opened.
    pub(crate) fn recall_arguments(&mut self, cx: &mut Context<Self>) {
        match state_file::read::<Kept>(&self.state_dir, FILE) {
            Ok(mut kept) => self.debugger.arguments = kept.remove(&self.tree.root).unwrap_or_default(),
            Err(error) => {
                let file = self.state_dir.join(FILE);
                let text = "cannot be used, so programs start without the arguments that you typed earlier";
                self.tell(format!("{} {text}: {error}", file.display()), cx);
            }
        }
    }

    /// What a program gets, or why that cannot be read.
    pub(crate) fn arguments_of(&self, program: &str) -> Result<Vec<String>, String> {
        read(self.debugger.arguments.get(program).map_or("", String::as_str))
    }

    pub(crate) fn ask_for_arguments(&mut self, program: String, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.debugger.arguments.get(&program).cloned().unwrap_or_default();
        // There, it follows a rename that is still under way.
        self.debugger.choices = vec![program];
        let hint = r#"Such as --name "two words" -v"#;
        self.open_picker(Purpose::Arguments, "Arguments of the program", hint.into(), window, cx);
        if let Some(open) = &self.picking {
            open.view.update(cx, |view, cx| view.fill(typed, cx));
        }
        self.show_arguments(None, cx);
    }

    /// Says below the field what it is for, or why the last Enter did nothing.
    pub(crate) fn show_arguments(&mut self, refusal: Option<String>, cx: &mut Context<Self>) {
        let Some(open) = self.picking.as_ref().filter(|open| open.purpose == Purpose::Arguments) else { return };
        let signs = if cfg!(windows) { "Quotes" } else { "Quotes and backslashes" };
        let about = format!(
            "Enter keeps them for {}, outside of the project. {signs} work as in a shell, but ~, * and variables stand for themselves.",
            name_of(self.debugger.choices.first().map(String::as_str)),
        );
        open.view.update(cx, |view, cx| view.show(Vec::new(), Some(refusal.unwrap_or(about)), false, cx));
    }

    /// Keeps what is in the field.
    pub(crate) fn take_arguments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(typed) = self.picking.as_ref().map(|open| open.view.read(cx).text(cx)) else { return };
        let are_none = match read(&typed) {
            Ok(arguments) => arguments.is_empty(),
            Err(reason) => return self.show_arguments(Some(reason), cx),
        };
        self.close_picker(window, cx);
        let Some(program) = self.debugger.choices.pop() else { return };
        let before = self.debugger.arguments.clone();
        if are_none {
            self.debugger.arguments.remove(&program);
        } else {
            self.debugger.arguments.insert(program, typed);
        }
        self.keep_arguments(&before, cx);
    }

    /// Something was moved to `to`, and `destination` gives the new name of what was in it.
    pub(crate) fn arguments_follow(
        &mut self,
        to: &str,
        destination: impl Fn(&str) -> Option<String>,
        cx: &mut Context<Self>,
    ) {
        let before = mem::take(&mut self.debugger.arguments);
        let stays = before.iter().filter(|(program, _)| !Path::new(program).starts_with(to));
        let follow = |(program, typed): (&String, &String)| {
            (destination(program).unwrap_or_else(|| program.clone()), typed.clone())
        };
        self.debugger.arguments = stays.map(follow).collect();
        self.keep_arguments(&before, cx);
    }

    /// Writes only what has changed, because another window can have the same folder open.
    fn keep_arguments(&self, before: &BTreeMap<String, String>, cx: &mut Context<Self>) {
        let (folder, now) = (self.tree.root.clone(), &self.debugger.arguments);
        let gone = before.keys().filter(|program| !now.contains_key(*program)).cloned().collect::<Vec<_>>();
        let mut new = now.clone();
        new.retain(|program, typed| before.get(program) != Some(typed));
        if gone.is_empty() && new.is_empty() {
            return;
        }
        let write = move |state_dir: &Path| {
            state_file::change(state_dir, FILE, |kept: &mut Kept| {
                let of_folder = kept.entry(folder).or_default();
                of_folder.retain(|program, _| !gone.contains(program));
                of_folder.extend(new);
                kept.retain(|_, of_folder| !of_folder.is_empty());
            })
        };
        self.keep("The arguments are used until you close this folder, because they could not be kept", write, cx);
    }
}

fn read(typed: &str) -> Result<Vec<String>, String> {
    text::split_arguments(typed, !cfg!(windows))
        .map_err(|quote| format!("A quote in the arguments is still open. Another {quote} must close it"))
}
