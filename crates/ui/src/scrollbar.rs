//! The scrollbar of a document, of what a program has printed and of a terminal, and the marks on it: changed lines at its left edge,
//! problems at its right one, and what the user looks for in the middle.
//!
//! A [`Scrollbar`] only knows which part of the whole is in view. Whoever owns the text says that, and scrolls.
//!
//! In an [`Editor`] it counts lines and not rows, because nobody knows all rows of wrapped lines, see `wrap`. So a line of a thousand rows
//! has as much room here as any other.

use crate::changed_lines::colour_of;
use crate::editor::Editor;
use crate::theme::{Theme, theme};
use gpui::{Bounds, Context, Pixels, Point, Window, fill, point, px, rgb, size};
use protocol::Severity;
use text::Buffer;

/// How wide the part is that moves.
const THUMB: Pixels = px(6.0);
const LEAST_THUMB: Pixels = px(24.0);

/// The room for it beside the text of an editor.
pub(crate) const STRIP: Pixels = px(20.0);

/// Between the text and the marks.
const GAP: Pixels = px(2.0);

/// How high a mark is at least. Lines that are closer together have one mark for all of them.
const MARK: Pixels = px(3.0);
/// How wide the marks are. An error is wider than a warning, so that nobody depends on the colours.
const CHANGE: Pixels = px(3.0);
const ERROR: Pixels = px(5.0);
const WARNING: Pixels = px(3.0);
/// The thumb can still be seen behind a thousand of these.
const FOUND: Pixels = px(2.0);

#[derive(Clone, Copy, Default)]
pub(crate) struct Scrollbar {
    /// The thumb moves up and down in the middle of it.
    pub strip: Bounds<Pixels>,
    /// How much of the whole is above the view, and how much is in view. All of it is 1.
    pub above: f64,
    pub shown: f64,
    /// How much can be above the view at most.
    pub most: f64,
}

/// What the mouse holds while its button is down.
pub(crate) struct HeldThumb {
    /// As it was then. If lines are wrapped, another number of them is in view at each place. With the newest one, the text would jump to
    /// and fro.
    scrollbar: Scrollbar,
    /// The same with the thumb where the mouse is. At the place that is now in view it can have another length, and would slip away.
    drawn: Scrollbar,
    /// How far below the upper end of the thumb.
    held: Pixels,
    /// Of the text. In another one, the thumb is elsewhere.
    version: u64,
}

impl Scrollbar {
    /// The part that stands for what is in view, if there is more.
    pub fn thumb(&self) -> Option<Bounds<Pixels>> {
        let height = self.strip.size.height;
        if self.shown >= 1.0 || self.strip.is_empty() {
            return None;
        }
        let length = (height * self.shown as f32).max(LEAST_THUMB.min(height / 2.0));
        let top = (height - length) * (self.above / (1.0 - self.shown)) as f32;
        let corner = self.strip.origin + point((self.strip.size.width - THUMB) / 2.0, top);
        Some(Bounds::new(corner, size(THUMB, length)))
    }

    /// Whether the mouse is on it, also if it is beside the thumb. The edge of the screen is easier to hit.
    pub fn has(&self, pointer: Point<Pixels>) -> bool {
        self.thumb().is_some() && pointer.x >= self.strip.left()
    }

    /// Returns how far below its upper end the mouse holds the thumb after a press. Elsewhere, the middle of the thumb comes to the mouse.
    pub fn press(&self, pointer: Point<Pixels>) -> Option<Pixels> {
        let thumb = self.thumb().filter(|_| self.has(pointer))?;
        let is_held = (thumb.top()..thumb.bottom()).contains(&pointer.y);
        Some(if is_held { pointer.y - thumb.top() } else { thumb.size.height / 2.0 })
    }

    /// Returns how far down the mouse has taken the thumb. All the way is 1, and it can be more. One that fills its strip stays where it is.
    fn pulled(&self, pointer: Point<Pixels>, held: Pixels) -> Option<f64> {
        let travel = self.strip.size.height - self.thumb()?.size.height;
        let down = (pointer.y - held - self.strip.top()) / travel;
        (travel > px(0.0)).then_some(f64::from(down.max(0.0)))
    }

    /// Returns how much is above the view when the thumb has followed the mouse. At its lower end that is everything, and whoever scrolls
    /// stops at the end.
    ///
    /// Where wrapped lines are longer than here, fewer of them are in view. So the way down can be longer than the thumb says, and is spread
    /// over what is left of the strip. Otherwise the last of them would be skipped.
    pub fn drag(&self, pointer: Point<Pixels>, held: Pixels) -> Option<f64> {
        let (down, rest) = (self.pulled(pointer, held)?, 1.0 - self.shown);
        let start = self.above / rest;
        Some(match down {
            1.0.. => 1.0,
            _ if down <= start => down * rest,
            _ => self.above + (down - start) / (1.0 - start) * (self.most.max(rest) - self.above),
        })
    }

    pub fn paint(&self, theme: &Theme, window: &mut Window) {
        if let Some(thumb) = self.thumb() {
            window.paint_quad(fill(thumb, rgb(theme.line_number)).corner_radii(THUMB / 2.0));
        }
    }
}

/// Something in the text that the user may want to go to.
struct Mark {
    place: Bounds<Pixels>,
    colour: u32,
    /// Where it is in the text.
    goal: usize,
    /// Whether the user looks for it, and goes on typing in the bar for that.
    is_found: bool,
}

impl Editor {
    pub(crate) fn paint_scrollbar(&self, theme: &Theme, window: &mut Window) {
        let held = self.held_thumb.as_ref().filter(|thumb| thumb.version == self.document.version());
        held.map_or(self.screen.scrollbar, |thumb| thumb.drawn).paint(theme, window);
        for Mark { place, colour, .. } in self.scrollbar_marks(theme) {
            window.paint_quad(fill(place, rgb(colour)));
        }
    }

    /// If the user has pressed a mark, the caret goes to its line. Otherwise the scrollbar follows the mouse from now on, and the keyboard
    /// stays where it is, as with the wheel.
    pub(crate) fn press_scrollbar(&mut self, pointer: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let is_on_thumb = self.screen.scrollbar.thumb().is_some_and(|thumb| thumb.contains(&pointer));
        let marks = if is_on_thumb { Vec::new() } else { self.scrollbar_marks(theme(cx)) };
        // They are small, so a pixel beside one is enough.
        let under = |more| marks.iter().find(|mark| mark.place.dilate(more).contains(&pointer));
        let mark = under(px(0.0)).or_else(|| under(px(1.0)));
        if mark.is_none_or(|mark| mark.is_found) {
            window.prevent_default();
        }
        let scrollbar = self.screen.scrollbar;
        if let Some(mark) = mark {
            // A mark can be as high as the whole strip.
            let place = pointer.y.min(mark.place.bottom() - px(1.0));
            return self.go_to(mark.goal.max(Groups::new(scrollbar.strip, &self.document).start_at(place)), cx);
        }
        let version = self.document.version();
        self.held_thumb = scrollbar.press(pointer).map(|held| HeldThumb { scrollbar, drawn: scrollbar, held, version });
        self.drag_thumb(pointer, cx);
    }

    pub(crate) fn drag_thumb(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let version = self.document.version();
        let Some(thumb) = self.held_thumb.as_mut().filter(|thumb| thumb.version == version) else { return };
        let HeldThumb { scrollbar, held, .. } = *thumb;
        if let (Some(down), Some(above)) = (scrollbar.pulled(pointer, held), scrollbar.drag(pointer, held)) {
            thumb.drawn.above = down.min(1.0) * (1.0 - scrollbar.shown);
            self.top = above * self.document.line_count() as f64;
            cx.notify();
        }
    }

    /// The marks, unless the whole text is in view.
    fn scrollbar_marks(&self, theme: &Theme) -> Vec<Mark> {
        let has_marks = !(self.current_changes().is_empty() && self.marks.is_empty() && self.found.is_empty());
        if !has_marks || self.screen.scrollbar.thumb().is_none() {
            return Vec::new();
        }
        let groups = Groups::new(self.screen.scrollbar.strip, &self.document);
        let mut marks = self.marks_of_changes(&groups, theme);
        marks.extend(self.marks_of_problems(&groups, theme));
        marks.extend(self.marks_of_finds(&groups, theme));
        marks
    }

    /// On the left. Each is as high as its lines.
    fn marks_of_changes(&self, groups: &Groups, theme: &Theme) -> Vec<Mark> {
        let (mut marks, mut free) = (Vec::new(), 0);
        for change in self.current_changes() {
            let first = groups.of_line(change.start).max(free);
            let end = groups.of_line(change.start + change.added.max(1) - 1) + 1;
            if first < end {
                let goal = self.document.line_start(change.start as usize).unwrap_or(self.document.len());
                let mut mark = groups.mark(first, GAP, CHANGE, colour_of(change, theme), goal);
                mark.place.size.height = groups.top(end) - groups.top(first);
                marks.push(mark);
                free = end;
            }
        }
        marks
    }

    /// At the right edge, the worst one of each group. What is only good to know has none.
    fn marks_of_problems(&self, groups: &Groups, theme: &Theme) -> impl Iterator<Item = Mark> {
        let mut worst = vec![None; groups.starts.len()];
        for problem in &self.marks {
            let width = match problem.found.severity {
                Severity::Error => ERROR,
                Severity::Warning => WARNING,
                Severity::Info | Severity::Hint => continue,
            };
            let (group, goal) = (groups.of(problem.range.start), problem.range.start);
            if worst[group].is_none_or(|(other, first, _)| width > other || width == other && goal < first) {
                worst[group] = Some((width, goal, theme.severity(problem.found.severity)));
            }
        }
        worst.into_iter().enumerate().filter_map(|(group, worst)| {
            let (width, goal, colour) = worst?;
            Some(groups.mark(group, groups.strip.size.width - width, width, colour, goal))
        })
    }

    /// In the middle, the first one of each group.
    fn marks_of_finds(&self, groups: &Groups, theme: &Theme) -> impl Iterator<Item = Mark> {
        groups.starts.iter().enumerate().filter_map(|(group, start)| {
            let goal = self.found.get(self.found.partition_point(|found| found.start < *start))?.start;
            let left = (groups.strip.size.width - FOUND) / 2.0;
            let mark = || Mark { is_found: true, ..groups.mark(group, left, FOUND, theme.caret, goal) };
            (groups.of(goal) == group).then(mark)
        })
    }
}

/// The lines of a text, in so many groups that there is room for a mark of each. In a short text, each line is a group.
///
/// Only where the groups start is looked up in the text. To look up where each of ten thousand marks is would take longer than a frame.
struct Groups {
    strip: Bounds<Pixels>,
    lines: usize,
    starts: Vec<usize>,
}

impl Groups {
    fn new(strip: Bounds<Pixels>, text: &Buffer) -> Self {
        let lines = text.line_count();
        let count = ((strip.size.height / MARK) as usize).clamp(1, lines);
        let start_of = |group: usize| text.line_start((group * lines).div_ceil(count)).expect("each has a line");
        Self { strip, lines, starts: (0..count).map(start_of).collect() }
    }

    fn of(&self, offset: usize) -> usize {
        self.starts.partition_point(|start| *start <= offset) - 1
    }

    /// Also for the place below the last line, where lines can be gone.
    fn of_line(&self, line: u32) -> usize {
        (line as usize).min(self.lines - 1) * self.starts.len() / self.lines
    }

    /// Where the group begins that is at this height in the window.
    fn start_at(&self, place: Pixels) -> usize {
        let is_above = |group: &usize| self.strip.top() + self.top(*group) <= place;
        self.starts[(0..self.starts.len()).rev().find(is_above).unwrap_or(0)]
    }

    fn top(&self, group: usize) -> Pixels {
        (self.strip.size.height * (group as f32 / self.starts.len() as f32)).round()
    }

    fn mark(&self, group: usize, left: Pixels, width: Pixels, colour: u32, goal: usize) -> Mark {
        let place = Bounds::new(self.strip.origin + point(left, self.top(group)), size(width, MARK));
        Mark { place, colour, goal, is_found: false }
    }
}
