//! What the tools can do about a problem, such as adding an import that is missing.
//!
//! Each language server of the file is asked. Most answer at once, and then the list has the best of all of them first. One that is slow
//! does not hold up the others: what it says later comes below, so that nothing moves that the user looks at.
//!
//! A fix is a change of texts, like a rename, and `rename` carries it out. So it is one step for Undo, nothing is saved, and if any text
//! is another one by then, nothing at all is changed.

use crate::button::button;
use crate::document::explain;
use crate::documentation::SHORT;
use crate::keys::{self, ShowFixes};
use crate::popup::{Content, MOST_ROWS, Popup, ROW, Spot};
use crate::problems::Mark;
use crate::rename::{OpenTexts, change_files};
use crate::workspace::Workspace;
use futures::stream::{FuturesUnordered, StreamExt};
use gpui::{App, Context, Div, Pixels, Stateful, Task, Window, prelude::*};
use protocol::{Failure, Fix, LanguageAsk, Response, language_servers};

/// What each tool has answered, or `None` if the user has cancelled the question.
type Answer = (&'static str, Option<Result<Response, Failure>>);

/// The list, and what is still to come.
pub(crate) struct Fixes {
    pub rows: Vec<Row>,
    /// The tools that have not answered yet.
    asked: Vec<&'static str>,
    /// Those that know nothing to do, and why others could not say.
    without: Vec<&'static str>,
    reasons: Vec<String>,
    /// Whether the user has waited so long that they must hear what for.
    is_late: bool,
    /// How many rows the list had when it opened.
    first_rows: usize,
    /// Whether a tool was still asked then. So the list is as wide as it can become, or a longer row would move it sideways.
    pub may_grow: bool,
    /// The texts that the fixes are for.
    before: OpenTexts,
    /// It ends with the list, and so do the questions.
    _task: Task<()>,
}

/// A line of the list.
#[derive(Debug)]
pub(crate) struct Row {
    /// The tool. If another fix has the same title, also where this one begins.
    pub detail: String,
    pub fix: Fix,
}

impl Fixes {
    /// Who is still asked, if the list is empty and the user has to know that.
    pub fn waits_for(&self) -> Option<String> {
        (self.rows.is_empty() && self.is_late).then(|| format!("Asking {}…", self.asked.join(" and ")))
    }

    /// The height of the list above the caret. It must not grow there, because that would move the rows.
    pub fn first_height(&self) -> Pixels {
        ROW * self.first_rows.min(MOST_ROWS) as f32
    }

    /// What to say if there is no fix.
    fn nothing(&self) -> String {
        let offer = if self.without.len() == 1 { "offers" } else { "offer" };
        let nothing =
            (!self.without.is_empty()).then(|| format!("{} {offer} no fix here.", self.without.join(" and ")));
        nothing.into_iter().chain(self.reasons.iter().cloned()).collect::<Vec<_>>().join("\n")
    }
}

impl Workspace {
    pub(crate) fn show_fixes(&mut self, _: &ShowFixes, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spot) = self.spot(cx).filter(|spot| self.is_at(*spot, window, cx)) else { return };
        let Some(editor) = self.editor().cloned() else { return };
        if self.renaming.is_some() {
            return self.note(spot, "The last change is still going on.".into(), cx);
        }
        let Some(at) = self.place_to_ask(spot.selection.head, cx) else {
            return self.note(spot, self.why_not_asked(&editor, cx), cx);
        };
        let tools = language_servers(&at.path);
        if tools.is_empty() {
            return self.note(spot, "No language server knows this kind of file.".into(), cx);
        }
        let ask = |tool: &&'static str| {
            let (tool, ask) = (*tool, LanguageAsk::Fixes { server: tool.to_string() });
            let answer = self.ask_patiently(at.clone(), ask, Some("looking for fixes".into()), None, cx);
            async move { (tool, answer.await) }
        };
        let mut answers: FuturesUnordered<_> = tools.iter().map(ask).collect();
        let task = cx.spawn_in(window, async move |workspace, cx| {
            let mut in_time = answers.by_ref().take_until(cx.background_executor().timer(SHORT));
            let mut first: Vec<Answer> = Vec::new();
            while let Some(answer) = in_time.next().await {
                first.push(answer);
            }
            // The order of the list must not depend on who was faster.
            first.sort_by_key(|(tool, _)| tools.iter().position(|asked| asked == tool));
            let _ = workspace.update(cx, |workspace, cx| workspace.fixes_came(spot, first, cx));
            while let Some(answer) = answers.next().await {
                let _ = workspace.update(cx, |workspace, cx| workspace.fixes_came(spot, vec![answer], cx));
            }
        });
        let fixes = Fixes {
            rows: Vec::new(),
            asked: tools.to_vec(),
            without: Vec::new(),
            reasons: Vec::new(),
            is_late: false,
            first_rows: 0,
            may_grow: false,
            before: self.open_texts(cx),
            _task: task,
        };
        self.popup = Some(Popup::new(spot, spot.selection.head, Content::Fixes(fixes)));
        cx.notify();
    }

    /// Adds what these tools offer below what is there, or says that nobody offers anything.
    fn fixes_came(&mut self, spot: Spot, answers: Vec<Answer>, cx: &mut Context<Self>) {
        let mut found = Vec::new();
        let (mut without, mut reasons) = (Vec::new(), Vec::new());
        let answered: Vec<_> = answers.iter().map(|(tool, _)| *tool).collect();
        for (tool, answer) in answers {
            match answer {
                Some(Ok(Response::Fixes(fixes))) if !fixes.is_empty() => {
                    found.extend(fixes.into_iter().map(|fix| (tool, fix)));
                }
                Some(Ok(_)) => without.push(tool),
                Some(Err(failure)) => reasons.push(explain(failure)),
                None => {}
            }
        }
        reasons.retain(|reason| !self.tools.is_told(reason));
        found.sort_by_key(|(_, fix)| fix.kind);
        let Some(Popup { content: Content::Fixes(fixes), .. }) = &self.popup else { return };
        let titles = || fixes.rows.iter().map(|row| &row.fix.title).chain(found.iter().map(|(_, fix)| &fix.title));
        let detail = |(tool, fix): &(&str, Fix)| {
            let is_twice = titles().filter(|title| **title == fix.title).count() > 1;
            let place = fix.files.iter().find_map(|file| Some((&file.path, file.edits.first()?.start.line + 1)));
            match place.filter(|_| is_twice) {
                Some((path, line)) => format!("{tool} {}:{line}", self.path_inside(path)),
                None => tool.to_string(),
            }
        };
        let details: Vec<_> = found.iter().map(detail).collect();
        let rows = details.into_iter().zip(found).map(|(detail, (_, fix))| Row { detail, fix });

        let Some(Popup { content: Content::Fixes(fixes), .. }) = &mut self.popup else { return };
        fixes.rows.extend(rows);
        fixes.asked.retain(|tool| !answered.contains(tool));
        fixes.without.extend(without);
        fixes.reasons.extend(reasons);
        fixes.is_late = true;
        if fixes.first_rows == 0 {
            (fixes.first_rows, fixes.may_grow) = (fixes.rows.len(), !fixes.asked.is_empty());
        }
        cx.notify();
        if fixes.rows.is_empty() && fixes.asked.is_empty() {
            let nothing = fixes.nothing();
            self.popup = None; // If a line at the bottom says already why, there is no need to say it twice.
            if !nothing.is_empty() {
                self.note(spot, nothing, cx);
            }
        }
    }

    pub(crate) fn make_fix(&mut self, mut fixes: Fixes, chosen: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Fix { title, files, .. } = fixes.rows.swap_remove(chosen).fix;
        self.renaming = Some(format!("Changing {}", crate::rename::files(files.len())));
        cx.spawn_in(window, async move |workspace, cx| {
            let result = change_files(&workspace, files, "fix", None, fixes.before, cx).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.change_ended(result, &format!("Nothing was changed by \u{201c}{title}\u{201d}"), cx);
            });
        })
        .detach();
    }

    /// A button for the small window that says what is wrong. The keyboard has a shortcut instead, because it stays in the text.
    pub(crate) fn fix_button(cx: &mut Context<Self>) -> Stateful<Div> {
        button("fix", format!("Fix… ({})", keys::shortcut(&ShowFixes, cx)), cx).on_click(cx.listener(
            |workspace, _, window, cx| {
                let (Some(place), Some(editor)) = (workspace.place_to_fix(cx), workspace.editor().cloned()) else {
                    workspace.popup = None; // The problem has gone while its message was open.
                    return cx.notify();
                };
                editor.update(cx, |editor, cx| editor.go_to(place, cx));
                workspace.focus_document(window, cx);
                workspace.show_fixes(&ShowFixes, window, cx);
            },
        ))
    }

    /// The caret, or where the problem begins if the mouse has opened its message. A tool can have reported the same again since.
    fn place_to_fix(&self, cx: &App) -> Option<usize> {
        let Content::Known(known) = &self.popup.as_ref()?.content else { return None };
        let editor = self.editor()?.read(cx);
        if !known.by_mouse {
            return Some(editor.lead().head);
        }
        let is_shown = |mark: &&Mark| known.problems.contains(&mark.found);
        Some(editor.marks.iter().find(is_shown)?.range.start)
    }
}
