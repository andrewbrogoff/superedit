//! Pasting into a terminal.
//!
//! A program reads what is pasted as if the user typed it, so a line break starts a command. A program that wants to know the difference asks
//! for a mark before and after it. Otherwise the user sees the lines before they run.

use super::State;
use crate::keys::Paste;
use crate::terminal::TermMode;
use crate::workspace::Workspace;
use futures::channel::oneshot;
use gpui::{ClipboardItem, Context, Window};
use protocol::MOST_TERMINAL_INPUT;

/// How many characters the question shows.
const MOST_SHOWN: usize = 1000;

/// The text as a program may get it. Control characters would do something to it: Escape can end the paste, and Ctrl+C the program.
fn cleaned(text: &str) -> String {
    let text = text.replace("\x1b[201~", "").replace("\r\n", "\r").replace('\n', "\r");
    text.replace(|character: char| character.is_control() && !matches!(character, '\r' | '\t'), "")
}

impl Workspace {
    pub(super) fn paste_from_clipboard(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_item(cx.read_from_clipboard(), window, cx);
    }

    pub(super) fn paste_item(&mut self, item: Option<ClipboardItem>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.as_ref().and_then(ClipboardItem::text).filter(|text| !text.is_empty()) {
            let id = self.terminals.tabs[self.terminals.active].id;
            self.paste_in_terminal(id, cleaned(&text), false, window, cx);
        }
    }

    /// All of it goes out at once, or nothing.
    fn paste_in_terminal(
        &mut self,
        id: u64,
        text: String,
        is_confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_terminal(id); // If it was about to close, the question would come too late.
        let is_composing = !self.terminals.composing.is_empty();
        let Some(tab) = self.terminals.find(id) else { return };
        // What the program has asked for last. Without its marks, Vim would take the text for commands.
        let mode = tab.terminal.newest_mode();
        let has_marks = mode.is_some_and(|mode| mode.contains(TermMode::BRACKETED_PASTE));
        let name = tab.name.clone();
        let must_ask = !has_marks && !is_confirmed && text.contains('\r');
        let input = if has_marks { format!("\x1b[200~{text}\x1b[201~") } else { text.clone() };
        let problem = if !tab.takes_input() {
            let is_starting = matches!(tab.state, State::Starting) && tab.terminal.end().is_none();
            Some(if is_starting { "Its shell is still starting." } else { "No shell runs there." })
        } else if text.is_empty() {
            Some("It has only control characters.")
        } else if mode.is_none() {
            Some("It is busy. Paste again.")
        } else if input.len() > MOST_TERMINAL_INPUT {
            Some("It is longer than a megabyte.")
        } else if must_ask && is_composing {
            Some("Finish what you are composing first.") // The question takes the keyboard, and with it what is composed.
        } else {
            None
        };
        if let Some(problem) = problem {
            let refusal = format!("{name} did not get the text.");
            if tab.takes_input() && !is_composing {
                // The user may press Enter next, which must not run the command without the text.
                return self.ask_user(&refusal, problem, &["Dismiss"], window, cx, |_, _, _, _| ());
            }
            return self.tell(format!("{refusal} {problem}"), cx);
        }
        if !must_ask {
            return self.type_in_terminal(id, input);
        }
        let lines = text.replace('\r', "\n");
        let (count, length) = (lines.lines().count(), lines.chars().count());
        let question = format!("Paste {count} {} into {name}?", if count == 1 { "line" } else { "lines" });
        let mut detail = String::from("Each line break is like Enter, so commands run at once.");
        if length > MOST_SHOWN {
            detail += &format!(" Only the first {MOST_SHOWN} of {length} characters are shown.");
        }
        detail += "\n\n";
        detail.extend(lines.chars().take(MOST_SHOWN));
        let (is_answered, answered) = oneshot::channel();
        self.ask_user(&question, &detail, &["Cancel", "Paste"], window, cx, move |workspace, answer, window, cx| {
            let _ = is_answered.send(());
            if answer == 1 {
                workspace.paste_in_terminal(id, text, true, window, cx);
            }
        });
        cx.spawn(async move |workspace, cx| {
            if answered.await.is_err() {
                let problem = format!("{name} did not get the text, because another question came up.");
                let _ = workspace.update(cx, |workspace, cx| workspace.tell(problem, cx));
            }
        })
        .detach();
    }
}
