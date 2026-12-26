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

/// What waits behind a paste.
pub(super) enum Input {
    Typed(String),
    Pasted { text: String, is_confirmed: bool },
}

impl Workspace {
    pub(super) fn paste_from_clipboard(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) =
            cx.read_from_clipboard().as_ref().and_then(ClipboardItem::text).filter(|text| !text.is_empty())
        {
            let id = self.terminals.tabs[self.terminals.active].id;
            self.paste(id, cleaned(&text), false, window, cx);
        }
    }

    /// Whether the lines would run depends on what the program has asked for last, so the output that has arrived is read first.
    fn paste(&mut self, id: u64, text: String, is_confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_terminal(id); // If it was about to close, the question would come too late.
        let Some(tab) = self.terminals.find(id) else { return };
        if let Some(waiting) = &mut tab.after_paste {
            return waiting.push(Input::Pasted { text, is_confirmed });
        }
        tab.after_paste = Some(Vec::new());
        let mode = tab.terminal.newest_mode();
        cx.spawn_in(window, async move |workspace, cx| {
            let Ok(mode) = mode.await else { return }; // The terminal is closed.
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                let waiting = workspace.terminals.find(id).and_then(|tab| tab.after_paste.take());
                workspace.paste_in_terminal(id, text, mode, is_confirmed, window, cx);
                for input in waiting.into_iter().flatten() {
                    match input {
                        Input::Typed(text) => workspace.type_in_terminal(id, text),
                        Input::Pasted { text, is_confirmed } => workspace.paste(id, text, is_confirmed, window, cx),
                    }
                }
            });
        })
        .detach();
    }

    /// All of it goes out at once, or nothing.
    fn paste_in_terminal(
        &mut self,
        id: u64,
        text: String,
        mode: TermMode,
        is_confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_composing = !self.terminals.composing.is_empty();
        let Some(tab) = self.terminals.find(id) else { return };
        let (name, has_marks) = (tab.name.clone(), mode.contains(TermMode::BRACKETED_PASTE));
        let must_ask = !has_marks && !is_confirmed && text.contains('\r');
        let input = if has_marks { format!("\x1b[200~{text}\x1b[201~") } else { text.clone() };
        let problem = if !tab.takes_input() {
            let is_starting = matches!(tab.state, State::Starting) && tab.terminal.end().is_none();
            Some(if is_starting { "Its shell is still starting." } else { "No shell runs there." })
        } else if text.is_empty() {
            Some("It has only control characters.")
        } else if input.len() > MOST_TERMINAL_INPUT {
            Some("It is longer than a megabyte.")
        } else if must_ask && is_composing {
            Some("Finish what you are composing first.") // The question takes the keyboard, and with it what is composed.
        } else {
            None
        };
        if let Some(problem) = problem {
            return self.tell(format!("{name} did not get the text. {problem}"), cx);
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
                workspace.paste(id, text, true, window, cx);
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
