//! What the keyboard sends to the program in a terminal.
//!
//! Keys with a name become the bytes that a program knows from xterm. Text comes from the system, as in the editor (see `input.rs`), so dead
//! keys and input methods work. A program keeps its text to itself, so the system can only add to it, and never replace a part.

use super::Tab;
use crate::editor::LastEdit;
use crate::keys::is_in_alt_code;
use crate::terminal::{Scroll, TermMode};
use crate::workspace::Workspace;
use gpui::{
    Bounds, Context, EntityInputHandler, KeyDownEvent, Keystroke, Modifiers, OperatingSystem, Pixels, Point,
    UTF16Selection, Window,
};
use protocol::TerminalAction;
use std::mem::take;
use std::ops::Range;

/// Returns `None` if the system types text with the key, or if it means nothing to a program.
fn bytes_of(key: &Keystroke, mode: TermMode, os: OperatingSystem) -> Option<String> {
    let Modifiers { control, alt, shift, platform, .. } = key.modifiers;
    let (is_mac, has_only_alt) = (os == OperatingSystem::Mac, key.modifiers == Modifiers::alt());
    // On a Mac, Cmd belongs to the window.
    if platform {
        return None;
    }
    // As xterm counts them: a program gets this number if any is held.
    let held = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let named =
        |start, letter| if held == 1 { format!("\x1b{start}{letter}") } else { format!("\x1b[1;{held}{letter}") };
    let numbered = |number| if held == 1 { format!("\x1b[{number}~") } else { format!("\x1b[{number};{held}~") };
    let plain = |bytes: &str| if alt { format!("\x1b{bytes}") } else { bytes.into() };
    let arrow = if mode.contains(TermMode::APP_CURSOR) { 'O' } else { '[' };
    Some(match key.key.as_str() {
        // These are for Windows itself: they close the window and open its menu.
        "f4" | "space" if os == OperatingSystem::Windows && has_only_alt => return None,
        "enter" => plain("\r"),
        "tab" if shift => plain("\x1b[Z"),
        "tab" => plain("\t"),
        "backspace" if control => plain("\x08"),
        "backspace" => plain("\x7f"),
        "escape" => plain("\x1b"),
        // The shells of a Mac move by a word with these, and not with what xterm sends.
        "left" if is_mac && has_only_alt => plain("b"),
        "right" if is_mac && has_only_alt => plain("f"),
        "up" => named(arrow, 'A'),
        "down" => named(arrow, 'B'),
        "right" => named(arrow, 'C'),
        "left" => named(arrow, 'D'),
        "home" => named(arrow, 'H'),
        "end" => named(arrow, 'F'),
        "begin" => named(arrow, 'E'), // The middle key of the number pad without NumLock.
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
        // Option makes another sign of the key, which the system types. With Ctrl, GPUI does not say which.
        _ if is_mac && alt => return None,
        // With Shift, a letter is no key of a program: whoever wants to copy with Ctrl+Shift+C must not end it. If a sign such as `^` needs
        // Shift or AltGr on this keyboard, GPUI names the sign and leaves that out.
        sign if control && !shift => plain(&with_control(sign)?.to_string()),
        _ if alt && !control => plain(key.key_char.as_ref()?),
        _ => return None,
    })
}

/// What a sign becomes with Ctrl, as in xterm.
fn with_control(sign: &str) -> Option<char> {
    Some(char::from(match sign.as_bytes() {
        b"space" | b"2" => 0,
        [sign @ b'@'..=b'~'] => sign & 0x1f,
        [digit @ b'3'..=b'7'] => digit - b'3' + 0x1b,
        b"/" => 0x1f,
        b"8" | b"?" => 0x7f,
        _ => return None,
    }))
}

impl Workspace {
    pub(super) fn press_in_terminal(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.scroll_with_key(&event.keystroke) {
            return cx.stop_propagation();
        }
        // With AltGr or a number on the pad, Windows makes a character.
        let is_text = event.prefer_character_input || is_in_alt_code(cx);
        if is_text || !self.terminals.takes_keys(window) {
            return;
        }
        let Tab { id, ref terminal, .. } = self.terminals.tabs[self.terminals.active];
        let os = cx.platform_info().os;
        // GPUI knows a dead key only by the place that it has in America, so `^` with Ctrl would be another sign. What is composed tells that this
        // is a dead key, or comes after one.
        let is_dead = event.keystroke.modifiers.control && !self.terminals.composing.is_empty();
        let bytes = if is_dead { None } else { bytes_of(&event.keystroke, terminal.mode(), os) };
        if (is_dead || bytes.is_some()) && os == OperatingSystem::Linux {
            // GPUI does not tell there that such a key ends what the dead key has begun. An input method shows its text again when it changes.
            self.terminals.composing.clear();
            cx.notify();
        }
        if let Some(bytes) = bytes {
            self.type_in_terminal(id, bytes, cx);
            cx.stop_propagation(); // Or the system would type the character of the key too.
        }
    }

    /// Tells every program whether it has the keyboard.
    pub(crate) fn note_terminal_focus(&mut self, window: &Window) {
        let takes_keys = self.terminals.takes_keys(window);
        if !takes_keys {
            // What is composed goes on where the keyboard is now.
            self.terminals.composing.clear();
        }
        for (index, tab) in self.terminals.tabs.iter().enumerate() {
            let is_in_front = index == self.terminals.active;
            tab.terminal.set_focus(is_in_front && takes_keys && window.is_window_active());
        }
    }

    pub(super) fn type_in_terminal(&mut self, id: u64, text: String, cx: &mut Context<Self>) {
        // Enter may start superedit itself. Its request should be allowed to take the keyboard.
        let typing = (text != "\r").then(|| (self.terminals.focus.downgrade(), cx.background_executor().now()));
        cx.set_global(LastEdit(typing));
        self.send_terminal_input(id, text);
    }

    pub(super) fn send_terminal_input(&mut self, id: u64, text: String) {
        self.keep_terminal(id);
        if let Some(tab) = self.terminals.find(id) {
            tab.terminal.change(|screen| screen.scroll(Scroll::Bottom)); // The user wants to see what comes of it.
        }
        self.tell_terminal(id, TerminalAction::Input(text.into()));
    }
}

/// `drawing` offers this to the system only while the program in front takes keys.
impl EntityInputHandler for Workspace {
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.user_acted(cx); // Input methods write without a key.
        self.terminals.composing.clear();
        // The shell can have ended since the window was drawn.
        if !text.is_empty() && self.terminals.takes_keys(window) {
            self.type_in_terminal(self.terminals.tabs[self.terminals.active].id, text.into(), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.user_acted(cx);
        if !text.is_empty() && self.terminals.takes_keys(window) {
            self.keep_terminal(self.terminals.tabs[self.terminals.active].id);
        }
        self.terminals.composing = text.into();
        if !text.is_empty() {
            self.change_front(|screen| screen.scroll(Scroll::Bottom));
        }
        cx.notify();
    }

    /// The input method leaves the text as it is and forgets it, for example after a click.
    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = take(&mut self.terminals.composing);
        self.replace_text_in_range(None, &text, window, cx);
    }

    /// A Mac sends Enter and the arrows to the input method only if this says that it is composing.
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let end = self.terminals.composing.encode_utf16().count();
        (end > 0).then_some(0..end)
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.terminals.composing.encode_utf16().count();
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

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.terminals.input_place)
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
