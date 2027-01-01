//! What the keyboard sends to the program in a terminal.
//!
//! Keys with a name become the bytes that a program knows from xterm. Text comes from the system, as in the editor (see `input.rs`), so dead
//! keys and input methods work. A program keeps its text to itself, so the system can only add to it, and never replace a part.

use crate::terminal::TermMode;
use crate::workspace::Workspace;
use gpui::{
    Bounds, Context, EntityInputHandler, KeyDownEvent, Keystroke, Modifiers, Pixels, Point, UTF16Selection, Window,
};
use protocol::TerminalAction;
use std::ops::Range;

/// Returns `None` if the key types text, or means nothing to a program.
fn bytes_of(key: &Keystroke, mode: TermMode) -> Option<String> {
    let Modifiers { control, alt, shift, platform, .. } = key.modifiers;
    // On a Mac, Cmd belongs to the window. On Windows, Alt and the number pad write a character, see `keys.rs`.
    if platform || alt {
        return None;
    }
    // As xterm counts them: a program gets this number if any is held.
    let held = 1 + u8::from(shift) + 4 * u8::from(control);
    let named =
        |start, letter| if held == 1 { format!("\x1b{start}{letter}") } else { format!("\x1b[1;{held}{letter}") };
    let numbered = |number| if held == 1 { format!("\x1b[{number}~") } else { format!("\x1b[{number};{held}~") };
    let arrow = if mode.contains(TermMode::APP_CURSOR) { 'O' } else { '[' };
    Some(match key.key.as_str() {
        "enter" => "\r".into(),
        "tab" if shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "backspace" => "\x7f".into(),
        "escape" => "\x1b".into(),
        "up" => named(arrow, 'A'),
        "down" => named(arrow, 'B'),
        "right" => named(arrow, 'C'),
        "left" => named(arrow, 'D'),
        "home" => named(arrow, 'H'),
        "end" => named(arrow, 'F'),
        "f1" => named('O', 'P'),
        "f2" => named('O', 'Q'),
        "f3" => named('O', 'R'),
        "f4" => named('O', 'S'),
        "insert" => numbered(2),
        "delete" => numbered(3),
        "pageup" => numbered(5),
        "pagedown" => numbered(6),
        "f5" => numbered(15),
        "f6" => numbered(17),
        "f7" => numbered(18),
        "f8" => numbered(19),
        "f9" => numbered(20),
        "f10" => numbered(21),
        "f11" => numbered(23),
        "f12" => numbered(24),
        // With Shift, a letter is no key of a program: whoever wants to copy with Ctrl+Shift+C must not end it. If a sign such as `^` needs
        // Shift or AltGr on this keyboard, GPUI names the sign and leaves that out.
        "space" if key.modifiers == Modifiers::control() => "\0".into(),
        sign if key.modifiers == Modifiers::control() => match sign.as_bytes() {
            [sign @ (b'a'..=b'z' | b'@'..=b'_')] => char::from(sign & 0x1f).into(),
            b"/" => "\x1f".into(),
            _ => return None,
        },
        _ => return None,
    })
}

impl Workspace {
    pub(super) fn press_in_terminal(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.terminals.takes_keys(window) {
            return;
        }
        let terminal = &self.terminals.tabs[self.terminals.active].terminal;
        if let Some(bytes) = bytes_of(&event.keystroke, terminal.mode()) {
            self.type_in_terminal(bytes);
            cx.stop_propagation(); // Or the system would type the character of the key too.
        }
    }

    fn type_in_terminal(&mut self, text: String) {
        let tab = &self.terminals.tabs[self.terminals.active];
        self.tell_terminal(tab.id, TerminalAction::Input(text.into()));
    }
}

/// `drawing` offers this to the system only while the program in front takes keys.
impl EntityInputHandler for Workspace {
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.user_acted(); // Input methods write without a key.
        self.terminals.composing = 0;
        // The shell can have ended since the window was drawn.
        if !text.is_empty() && self.terminals.takes_keys(window) {
            self.type_in_terminal(text.into());
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.user_acted();
        self.terminals.composing = text.encode_utf16().count();
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.terminals.composing = 0;
    }

    /// A Mac sends Enter and the arrows to the input method only if this says that it is composing.
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (self.terminals.composing > 0).then_some(0..self.terminals.composing)
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.terminals.composing;
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    /// The list of choices goes to the cursor, which is all that `drawing` calls the input.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        cursor: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(cursor)
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
