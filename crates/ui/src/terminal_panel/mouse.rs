//! Scrolling back in a terminal, selecting its text and copying it.
//!
//! The terminal thread owns the rows and the selection. The window tells it which cell the mouse is over and which picture it drew.

use super::Tab;
use crate::keys::Copy;
use crate::mouse::{SCROLL_INTERVAL, beyond};
use crate::terminal::{Picture, Screen, Scroll, TermMode};
use crate::workspace::Workspace;
use gpui::{
    App, ClipboardItem, Context, Entity, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollEvent, Task, Window, px,
};
use std::mem::replace;
use std::sync::Arc;

#[cfg(target_os = "linux")]
#[derive(Default)]
struct PendingPrimary(Option<Task<()>>);
#[cfg(target_os = "linux")]
impl gpui::Global for PendingPrimary {}

/// The left button is down.
pub(crate) struct Drag {
    held: Held,
    pointer: Point<Pixels>,
    /// Scrolls while the mouse is beyond the edge, where no events come if it stays still. It ends with the drag.
    _scrolling: Task<()>,
}

#[derive(Clone, Copy)]
enum Held {
    Text,
    /// The scrollbar, so far below its upper end.
    Thumb(Pixels),
}

impl Workspace {
    /// There is none if the last one was closed after the window was drawn, and then comes a click.
    pub(super) fn front(&self) -> Option<&Tab> {
        self.terminals.tabs.get(self.terminals.active)
    }

    /// Has the terminal in front scroll or select something.
    pub(super) fn change_front(&self, change: impl FnOnce(&mut Screen) + Send + 'static) {
        if let Some(tab) = self.front() {
            tab.terminal.change(change);
        }
    }

    pub(super) fn press_mouse_in_terminal(
        &mut self,
        id: u64,
        picture: &Arc<Picture>,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let (grid, pointer) = (self.terminals.grid, event.position);
        let Some(tab) = self.front().filter(|tab| tab.id == id) else { return };
        let thumb = grid.thumb(picture);
        let held = match thumb.filter(|thumb| pointer.x >= thumb.left()) {
            Some(thumb) if thumb.contains(&pointer) => Held::Thumb(pointer.y - thumb.top()),
            Some(thumb) => Held::Thumb(thumb.size.height / 2.0),
            None => {
                let (place, clicks, extends) = (grid.place_at(pointer), event.click_count, event.modifiers.shift);
                let picture = picture.clone();
                tab.terminal.change(move |screen| screen.press(&picture, clicks, place, extends));
                Held::Text
            }
        };
        let scrolling = cx.spawn(async move |workspace, cx| {
            loop {
                cx.background_executor().timer(SCROLL_INTERVAL).await;
                if workspace.update(cx, |workspace, _| workspace.scroll_while_selecting()).is_err() {
                    return; // The window was closed.
                }
            }
        });
        self.terminals.drag = Some(Drag { held, pointer, _scrolling: scrolling });
        self.drag_in_terminal(pointer, picture);
    }

    /// Makes the selection or the scrollbar reach to the mouse.
    fn drag_in_terminal(&mut self, pointer: Point<Pixels>, picture: &Arc<Picture>) {
        let Some(drag) = &mut self.terminals.drag else { return };
        let last = replace(&mut drag.pointer, pointer);
        let (held, grid) = (drag.held, self.terminals.grid);
        match held {
            // While the mouse is still at the same place, only the text may have moved, and nobody has selected that.
            Held::Text if grid.place_at(last) == grid.place_at(pointer) => {}
            Held::Text => {
                let (place, picture) = (grid.place_at(pointer), picture.clone());
                self.change_front(move |screen| screen.drag(&picture, place));
            }
            Held::Thumb(grabbed) => {
                let Some(thumb) = grid.thumb(picture) else { return };
                let travel = grid.area.size.height - thumb.size.height;
                if travel <= px(0.0) {
                    return;
                }
                let down = (pointer.y - grabbed - grid.area.top()) / travel;
                let back = (picture.history as f32 * (1.0 - down.clamp(0.0, 1.0))).round() as usize;
                self.change_front(move |screen| screen.scroll_to(back));
            }
        }
    }

    fn scroll_while_selecting(&mut self) {
        let Some(Drag { held: Held::Text, pointer, .. }) = self.terminals.drag else { return };
        let beyond = beyond(pointer, self.terminals.grid.area).y;
        if beyond != px(0.0) {
            self.scroll_terminal(-(beyond / self.terminals.grid.cell.height));
            // Follow the scroll we just queued, even before the window has shown it.
            let place = self.terminals.grid.place_at(pointer);
            self.change_front(move |screen| {
                screen.extend_selection(place);
            });
        }
    }

    /// Scrolls back so many rows, or on if it is less than nothing. Parts of a row wait for the next time.
    fn scroll_terminal(&mut self, rows: f32) {
        let whole = self.whole_rows(rows);
        self.change_front(move |screen| screen.scroll(Scroll::Delta(whole)));
    }

    fn whole_rows(&mut self, rows: f32) -> i32 {
        let rows = self.terminals.unscrolled + rows;
        self.terminals.unscrolled = rows.fract();
        rows as i32
    }

    pub(super) fn turn_wheel_in_terminal(&mut self, event: &ScrollEvent, _: &mut Window, _: &mut Context<Self>) {
        let row = self.terminals.grid.cell.height;
        let rows = event.delta.pixel_delta(row).y / row;
        let Some(tab) = self.front() else { return };
        let (id, mode) = (tab.id, tab.terminal.mode());
        // On the second screen there are no older rows, so programs such as less scroll by themselves. But if one asks for the mouse, arrows are keys to it.
        let wants_arrows = mode.contains(TermMode::ALT_SCREEN)
            && mode.contains(TermMode::ALTERNATE_SCROLL)
            && !mode.intersects(TermMode::MOUSE_MODE)
            && tab.takes_input();
        if !wants_arrows {
            return self.scroll_terminal(rows);
        }
        let whole = self.whole_rows(rows);
        if whole != 0 {
            let start = if mode.contains(TermMode::APP_CURSOR) { 'O' } else { '[' };
            let letter = if whole.is_positive() { 'A' } else { 'B' };
            self.send_terminal_input(id, format!("\x1b{start}{letter}").repeat(whole.unsigned_abs() as usize));
        }
    }

    /// Scrolls with a key, and returns whether it is one of those. On the second screen they are for the program.
    pub(super) fn scroll_with_key(&self, key: &Keystroke) -> bool {
        let by = match key.key.as_str() {
            "pageup" => Scroll::PageUp,
            "pagedown" => Scroll::PageDown,
            "home" => Scroll::Top,
            "end" => Scroll::Bottom,
            _ => return false,
        };
        let is_second = |tab: &Tab| tab.terminal.mode().contains(TermMode::ALT_SCREEN);
        let is_ours = key.modifiers == Modifiers::shift() && !self.front().is_some_and(is_second);
        if is_ours {
            self.change_front(move |screen| screen.scroll(by));
        }
        is_ours
    }

    pub(super) fn copy_from_terminal(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let task = self.take_selected_text(cx, App::write_to_clipboard);
        cx.set_global(crate::PendingCopy(task));
    }

    /// Only the latest request can write. An empty selection leaves the clipboard as it was when the user asked.
    fn take_selected_text(&self, cx: &Context<Self>, write: fn(&App, ClipboardItem)) -> Option<Task<()>> {
        let text = self.front()?.terminal.selected_text();
        Some(cx.spawn(async move |_, cx| {
            if let Ok(Some(text)) = text.await {
                cx.update(|cx| write(cx, ClipboardItem::new_string(text)));
            }
        }))
    }

    #[cfg_attr(
        not(target_os = "linux"),
        expect(unused_variables, reason = "only Linux has a place for what is selected")
    )]
    fn release_mouse_in_terminal(&mut self, cx: &mut Context<Self>) {
        if let Some(Drag { held: Held::Text, .. }) = self.terminals.drag.take() {
            #[cfg(target_os = "linux")]
            {
                cx.default_global::<PendingPrimary>().0 = self.take_selected_text(cx, App::write_to_primary);
            }
        }
    }

    /// Pastes what was selected last in any window, as everywhere on Linux.
    #[cfg(target_os = "linux")]
    pub(super) fn paste_selected(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_item(cx.read_from_primary(), window, cx);
    }
}

/// Listens in the whole window, because a drag can leave the terminal and end elsewhere.
pub(super) fn follow_mouse(workspace: &Entity<Workspace>, picture: Arc<Picture>, window: &mut Window) {
    let on_move = workspace.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase.bubble() && matches!(event.pressed_button, None | Some(MouseButton::Left)) {
            on_move.update(cx, |workspace, _| {
                if !event.dragging() {
                    workspace.terminals.drag = None; // The button may have been released where this window could not see it.
                }
                workspace.drag_in_terminal(event.position, &picture);
            });
        }
    });
    let on_release = workspace.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase.bubble() && event.button == MouseButton::Left {
            on_release.update(cx, |workspace, cx| workspace.release_mouse_in_terminal(cx));
        }
    });
}
