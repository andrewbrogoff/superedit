//! Pasting into a terminal.
//!
//! A program reads what is pasted as if the user typed it, so a line break starts a command. A program that wants to know the difference asks
//! for a mark before and after it. Otherwise the user sees the lines before they run.

use super::State;
use crate::keys::Paste;
use crate::terminal::TermMode;
use crate::workspace::Workspace;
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
        if let Some(text) = cx.read_from_clipboard().as_ref().and_then(ClipboardItem::text) {
            let id = self.terminals.tabs[self.terminals.active].id;
            self.paste_in_terminal(id, &text, false, window, cx);
        }
    }

    /// All of it goes out at once, or nothing.
    fn paste_in_terminal(
        &mut self,
        id: u64,
        text: &str,
        is_confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.terminals.find(id) else { return };
        let (name, text) = (tab.name.clone(), cleaned(text));
        if text.is_empty() {
            return;
        }
        let has_marks = tab.terminal.mode().contains(TermMode::BRACKETED_PASTE);
        let input = if has_marks { format!("\x1b[200~{text}\x1b[201~") } else { text.clone() };
        let problem = match tab.state {
            _ if tab.takes_input() && input.len() <= MOST_TERMINAL_INPUT => None,
            _ if tab.takes_input() => Some("It is longer than a megabyte."),
            State::Starting if tab.terminal.end().is_none() => Some("Its shell is still starting."),
            _ => Some("No shell runs there."),
        };
        if let Some(problem) = problem {
            return self.tell(format!("{name} did not get the text. {problem}"), cx);
        }
        if has_marks || is_confirmed || !text.contains('\r') {
            return self.type_in_terminal(id, input);
        }
        let lines = text.replace('\r', "\n");
        let (count, rest) = (lines.lines().count(), lines.chars().count().saturating_sub(MOST_SHOWN));
        let question = format!("Paste {count} {} into {name}?", if count == 1 { "line" } else { "lines" });
        let mut detail = String::from("Each line break is like Enter, so commands run at once.\n\n");
        detail.extend(lines.chars().take(MOST_SHOWN));
        if rest > 0 {
            detail += &format!("…\n\n{rest} more characters are not shown.");
        }
        self.ask_user(&question, &detail, &["Cancel", "Paste"], window, cx, move |workspace, answer, window, cx| {
            if answer == 1 {
                workspace.paste_in_terminal(id, &text, true, window, cx);
            }
        });
    }
}
