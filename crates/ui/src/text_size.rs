//! The size of the letters in code, differences, output and terminals. The panels, the tabs and all fields stay as they are.
//!
//! The whole program has one size, which `place` keeps for the next start. What shows text asks for it in each drawing. There it also finds
//! out that the size is another one than the last time, and keeps what the user looks at where it is.

use crate::keys::{LargerText, NormalText, SmallerText};
use gpui::{
    App, Bounds, Div, Global, InteractiveElement, Modifiers, OperatingSystem, Pixels, Point, ScrollDelta, ScrollEvent,
    ScrollHandle, Styled, Task, div, point, px,
};
use serde::{Deserialize, Deserializer};
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

pub(crate) const NORMAL: i32 = 13;
const POSSIBLE: RangeInclusive<i32> = 8..=32;

/// So far two fingers move on a touchpad for one step.
const STEP: Pixels = px(66.0);

/// So many lines a wheel scrolls with one notch on Linux, and on Windows unless the user has chosen another number.
const NOTCH: f32 = 3.0;

/// After this time without a movement, two fingers on a touchpad begin a new swipe.
const PAUSE: Duration = Duration::from_millis(150);

/// After this time without another step, the programs in terminals hear how much there is room for now.
const SETTLED: Duration = Duration::from_millis(200);

/// So much longer the status bar shows the size.
const SHOWN: Duration = Duration::from_millis(1800);

struct TextSize {
    size: i32,
    /// Where the mouse was if the last step came from its wheel.
    pointer: Option<Point<Pixels>>,
    /// The part of a step that the wheel has turned.
    turned: f32,
    /// Whether the last swipe changes the size, and when it was last heard of.
    swipe: Option<(bool, Instant)>,
    is_settling: bool,
    is_shown: bool,
    /// Ends both.
    waiting: Task<()>,
}

impl Global for TextSize {}

impl Default for TextSize {
    fn default() -> Self {
        let waiting = Task::ready(());
        Self { size: NORMAL, pointer: None, turned: 0.0, swipe: None, is_settling: false, is_shown: false, waiting }
    }
}

/// The size as a number, as the user knows it.
pub(crate) fn text_size(cx: &App) -> i32 {
    cx.try_global::<TextSize>().map_or(NORMAL, |text| text.size)
}

/// Starts with the size that the last window has left.
pub(crate) fn set_text_size(size: i32, cx: &mut App) {
    cx.default_global::<TextSize>().size = size;
}

/// How long something is now that has this length beside letters of the normal size.
pub(crate) fn sized(length: Pixels, cx: &App) -> Pixels {
    (length * (text_size(cx) as f32 / NORMAL as f32)).round()
}

/// Whether the user may still be on the way to another size.
pub(crate) fn is_settling(cx: &App) -> bool {
    cx.try_global::<TextSize>().is_some_and(|text| text.is_settling)
}

/// What the status bar says for a moment.
pub(crate) fn size_news(cx: &App) -> Option<String> {
    cx.try_global::<TextSize>().filter(|text| text.is_shown).map(|text| format!("Text size {}", text.size))
}

/// Reads the size from a file. Whatever is no possible size counts as the normal one, so that it does not cost the rest of the file.
pub(crate) fn possible_size<'file, D: Deserializer<'file>>(file: D) -> Result<i32, D::Error> {
    let size = serde_json::Value::deserialize(file)?.as_i64().and_then(|size| size.try_into().ok());
    Ok(size.filter(|size| POSSIBLE.contains(size)).unwrap_or(NORMAL))
}

/// Listens for the keys, wherever in the program they are pressed.
pub(crate) fn listen_for_keys(cx: &mut App) {
    cx.on_action(|_: &LargerText, cx| change(None, |size| size + 1, cx));
    cx.on_action(|_: &SmallerText, cx| change(None, |size| size - 1, cx));
    cx.on_action(|_: &NormalText, cx| change(None, |_| NORMAL, cx));
}

fn change(pointer: Option<Point<Pixels>>, next: impl FnOnce(i32) -> i32, cx: &mut App) {
    let waiting = cx.spawn(async move |cx| {
        cx.background_executor().timer(SETTLED).await;
        cx.update(|cx| {
            cx.global_mut::<TextSize>().is_settling = false;
            cx.refresh_windows();
        });
        cx.background_executor().timer(SHOWN).await;
        cx.update(|cx| {
            cx.global_mut::<TextSize>().is_shown = false;
            cx.refresh_windows();
        });
    });
    let text = cx.default_global::<TextSize>();
    text.size = next(text.size).clamp(*POSSIBLE.start(), *POSSIBLE.end());
    text.pointer = pointer;
    (text.is_settling, text.is_shown, text.waiting) = (true, true, waiting);
    cx.refresh_windows();
}

/// Lies over a text, and takes the wheel while Ctrl is held. It must be the last child, which hears of the wheel first.
pub(crate) fn size_wheel() -> Div {
    div().absolute().inset_0().on_scroll(|event, _, cx| {
        if is_for_size(event, cx) {
            cx.stop_propagation();
            turn(event, cx);
        }
    })
}

/// A swipe stays what it began as. macOS and Windows let it roll on after the fingers are gone, and Ctrl can be pressed for
/// something else or let go by then.
fn is_for_size(event: &ScrollEvent, cx: &mut App) -> bool {
    let has_ctrl = event.modifiers == Modifiers::control();
    if !event.delta.precise() {
        return has_ctrl;
    }
    let now = cx.background_executor().now();
    let swipe = &mut cx.default_global::<TextSize>().swipe;
    let is_for_size = swipe.filter(|(_, last)| now - *last < PAUSE).map_or(has_ctrl, |(is_for_size, _)| is_for_size);
    *swipe = Some((is_for_size, now));
    is_for_size
}

fn turn(event: &ScrollEvent, cx: &mut App) {
    let steps = match (event.delta, cx.platform_info().os) {
        (ScrollDelta::Pixels(delta), _) => delta.y / STEP,
        // One notch is between 0.1 and more than 10 lines there, depending on how fast the wheel turns.
        (ScrollDelta::Lines(lines), OperatingSystem::Mac) if lines.y != 0.0 => lines.y.signum(),
        // The user can have chosen a whole page for each notch.
        (ScrollDelta::Lines(lines), OperatingSystem::Windows) => (lines.y / NOTCH).clamp(-1.0, 1.0),
        (ScrollDelta::Lines(lines), _) => lines.y / NOTCH,
    };
    let text = cx.default_global::<TextSize>();
    // What is left from the other direction would swallow a part of this one.
    let turned = if text.turned * steps < 0.0 { steps } else { text.turned + steps };
    // The parts of a notch can add up to a little less than a whole one.
    let whole = (turned * 1.001).trunc();
    text.turned = turned - whole;
    if whole != 0.0 {
        change(Some(event.position), |size| size.saturating_add(whole as i32), cx);
    }
}

/// How far below the upper end of a text the place is that must not move when the size changes: the mouse, or else the upper end itself.
pub(crate) fn fixed_place(area: Bounds<Pixels>, cx: &App) -> Pixels {
    let pointer = cx.try_global::<TextSize>().and_then(|text| text.pointer).filter(|pointer| area.contains(pointer));
    pointer.map_or(px(0.0), |pointer| pointer.y - area.top())
}

/// Scrolls a list whose rows are higher or lower now, so that this place in it does not move.
pub(crate) fn keep_place(list: &ScrollHandle, growth: f32, cx: &App) {
    let (fixed, offset) = (fixed_place(list.bounds(), cx), list.offset());
    list.set_offset(point(offset.x, fixed - (fixed - offset.y) * growth));
}
