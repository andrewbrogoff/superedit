//! The size of the letters in code, differences, output and terminals. The panels, the tabs and all fields stay as they are.
//!
//! The whole program has one size, which `place` keeps for the next start. What shows text asks for it in each drawing. There it also finds
//! out that the size is another one than the last time, and keeps what the user looks at where it is.

use crate::keys::{LargerText, NormalText, SmallerText};
use gpui::{
    App, Div, FocusHandle, Global, InteractiveElement, Modifiers, OperatingSystem, Pixels, ScrollDelta, ScrollEvent,
    ScrollHandle, Styled, Task, TouchPhase, div, point, px,
};
use std::ops::RangeInclusive;
use std::time::{Duration, Instant, SystemTime};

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
    /// When the user changed it for the last time, in whichever window.
    changed: Option<SystemTime>,
    /// If the last step came from the wheel, the view that the mouse was over, and how far down in the window it was.
    pointer: Option<(FocusHandle, Pixels)>,
    /// The part of a step that the wheel has turned.
    turned: f32,
    swipe: Option<Swipe>,
    is_settling: bool,
    is_shown: bool,
    /// Ends both.
    waiting: Task<()>,
}

/// The last movement of two fingers on a touchpad. It stays what it began as. macOS and Windows let it roll on after the fingers are
/// gone, and Ctrl can be pressed for something else or let go by then.
#[derive(Clone, Copy)]
struct Swipe {
    is_for_size: bool,
    /// Only macOS says it at once. On Windows, a swipe ends when it has come to rest.
    are_fingers_gone: bool,
    last: Instant,
}

impl Global for TextSize {}

impl Default for TextSize {
    fn default() -> Self {
        Self {
            size: NORMAL,
            changed: None,
            pointer: None,
            turned: 0.0,
            swipe: None,
            is_settling: false,
            is_shown: false,
            waiting: Task::ready(()),
        }
    }
}

/// The size as a number, as the user knows it.
pub(crate) fn text_size(cx: &App) -> i32 {
    cx.try_global::<TextSize>().map_or(NORMAL, |text| text.size)
}

/// The size, and when the user changed it for the last time.
pub(crate) fn chosen_size(cx: &App) -> (i32, Option<SystemTime>) {
    (text_size(cx), cx.try_global::<TextSize>().and_then(|text| text.changed))
}

/// Starts with what the last window has left.
pub(crate) fn set_text_size((size, changed): (i32, Option<SystemTime>), cx: &mut App) {
    let text = cx.default_global::<TextSize>();
    // A time that is still to come is from a wrong clock, and would count as newer than every later change.
    (text.size, text.changed) = (possible(size), changed.filter(|changed| *changed <= SystemTime::now()));
}

fn possible(size: i32) -> i32 {
    size.clamp(*POSSIBLE.start(), *POSSIBLE.end())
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

/// Listens for the keys, wherever in the program they are pressed.
pub(crate) fn listen_for_keys(cx: &mut App) {
    cx.on_action(|_: &LargerText, cx| change(None, |size| size + 1, cx));
    cx.on_action(|_: &SmallerText, cx| change(None, |size| size - 1, cx));
    cx.on_action(|_: &NormalText, cx| change(None, |_| NORMAL, cx));
}

fn change(pointer: Option<(FocusHandle, Pixels)>, next: impl FnOnce(i32) -> i32, cx: &mut App) {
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
    (text.size, text.changed) = (possible(next(text.size)), Some(SystemTime::now()));
    text.pointer = pointer;
    (text.is_settling, text.is_shown, text.waiting) = (true, true, waiting);
    cx.refresh_windows();
}

/// Lies over the text of a view, and takes the wheel while Ctrl is held. It must be the last child, which hears of the wheel first.
pub(crate) fn size_wheel(view: FocusHandle) -> Div {
    div().absolute().inset_0().on_scroll(move |event, _, cx| {
        let has_ctrl = event.modifiers == Modifiers::control();
        let (is_for_size, rolls_on) = if event.delta.precise() {
            let swipe = go_on(event, has_ctrl, cx);
            (swipe.is_for_size, swipe.are_fingers_gone)
        } else {
            (has_ctrl, false)
        };
        if is_for_size {
            cx.stop_propagation();
            if !rolls_on {
                turn(event, &view, cx);
            }
        }
    })
}

/// Finds out whether a movement belongs to the last swipe or begins a new one. Linux never says that one begins.
fn go_on(event: &ScrollEvent, has_ctrl: bool, cx: &mut App) -> Swipe {
    let (now, phase) = (cx.background_executor().now(), event.touch_phase);
    let last = cx.default_global::<TextSize>().swipe;
    let last = last.filter(|swipe| phase != TouchPhase::Started && now - swipe.last < PAUSE);
    let mut swipe = last.unwrap_or(Swipe { is_for_size: has_ctrl, are_fingers_gone: false, last: now });
    swipe.last = now;
    swipe.are_fingers_gone |= phase == TouchPhase::Ended;
    cx.default_global::<TextSize>().swipe = Some(swipe);
    swipe
}

fn turn(event: &ScrollEvent, view: &FocusHandle, cx: &mut App) {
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
        change(Some((view.clone(), event.position.y)), |size| size.saturating_add(whole as i32), cx);
    }
}

/// How far below its upper end a view has the place that must not move when the size changes. That is where the mouse turned the wheel, or
/// else the upper end itself, also if the mouse was over another view.
pub(crate) fn fixed_place(view: &FocusHandle, top: Pixels, cx: &App) -> Pixels {
    let pointer = cx.try_global::<TextSize>().and_then(|text| text.pointer.as_ref());
    pointer.filter(|(over, _)| over == view).map_or(px(0.0), |(_, y)| *y - top)
}

/// Scrolls a list whose rows are higher or lower now, so that this place in it does not move.
pub(crate) fn keep_place(list: &ScrollHandle, view: &FocusHandle, growth: f32, cx: &App) {
    let (fixed, offset) = (fixed_place(view, list.bounds().top(), cx), list.offset());
    list.set_offset(point(offset.x, fixed - (fixed - offset.y) * growth));
}
