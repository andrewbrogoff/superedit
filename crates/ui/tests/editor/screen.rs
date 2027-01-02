//! A window with one editor, and a short way to write down a text with its carets.
//!
//! In such a text, `|` is a caret, and a selection goes from its `[` or `]` to its caret: `one [two|` was selected from left to right,
//! and `one |two]` from right to left. The brackets of the text itself are written `‹` and `›`.
//!
//! In the test window every character is 7.8 pixels wide, an emoji twice that, and a line is 22 pixels high.

use gpui::{
    App, Bounds, Context, Entity, Focusable, InputEvent, Keystroke, Modifiers, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, OperatingSystem, Pixels, PlatformInfo, PlatformTarget, Point, Size,
    TestAppContext, VisualTestContext, Window, point, px, size,
};
use std::{fs, path::PathBuf, rc::Rc, sync::OnceLock, time::Duration};
use text::{Buffer, Selection};
use ui::{Document, Editor, Language, Store};

pub const COLUMN: f32 = 7.8;
pub const LINE: f32 = 22.0;
/// The width of a caret.
pub const CARET: f32 = 2.0;
/// The width of the scrollbar.
pub const STRIP: f32 = 20.0;

/// Makes a document. Its journal is real, as in the program, but nobody will look for it.
pub fn document(buffer: Buffer) -> Document {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    let folder = FOLDER.get_or_init(|| {
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ui-editor");
        let _ = fs::remove_dir_all(&folder); // Left by an earlier run, if there was one.
        folder
    });
    Document::untitled(buffer, Rc::new(Store::new(folder, String::new())))
}

pub struct Screen {
    pub cx: VisualTestContext,
    pub editor: Entity<Editor>,
}

impl Screen {
    /// Opens a window with room for ten lines on Linux. The scrollbar is beside the 800 pixels for the text.
    pub fn open(marked: &str) -> Self {
        Self::with(marked, None, size(px(800.0), px(10.0 * LINE)))
    }

    pub fn with(marked: &str, language: Option<Language>, size: Size<Pixels>) -> Self {
        Self::on(OperatingSystem::Linux, marked, language, size)
    }

    pub fn on(os: OperatingSystem, marked: &str, language: Option<Language>, size: Size<Pixels>) -> Self {
        let (text, selections) = without_marks(marked);
        let mut buffer = Buffer::new(&text).unwrap();
        buffer.set_selections(selections).unwrap();
        Self::show(os, buffer, language, size)
    }

    pub fn show(os: OperatingSystem, buffer: Buffer, language: Option<Language>, size: Size<Pixels>) -> Self {
        let mut cx = TestAppContext::single();
        cx.set_platform_info(PlatformInfo { os, target: PlatformTarget::Native });
        cx.update(ui::bind_keys);
        let window = cx.open_window(size + gpui::size(px(STRIP), px(0.0)), |window, cx| {
            let editor = Editor::new(document(buffer), language, cx);
            window.focus(&editor.focus_handle(cx), cx);
            editor
        });
        let editor = window.root(&mut cx).unwrap();
        let screen = Self { cx: VisualTestContext::from_window(window.into(), &cx), editor };
        screen.cx.run_until_parked();
        screen
    }

    /// Presses keys, such as `ctrl-z`. Several are separated by spaces.
    pub fn press(&mut self, keys: &str) -> &mut Self {
        self.cx.simulate_keystrokes(keys);
        self
    }

    /// Holds exactly these of Ctrl, Shift, Option and so on from now on.
    pub fn holds(&mut self, modifiers: Modifiers) -> &mut Self {
        self.send(ModifiersChangedEvent { modifiers, ..Default::default() })
    }

    /// Presses Ctrl twice and holds it, so that Up and Down add carets.
    pub fn hold_ctrl(&mut self) -> &mut Self {
        self.holds(Modifiers::control()).holds(Modifiers::none()).holds(Modifiers::control())
    }

    pub fn let_go(&mut self) -> &mut Self {
        self.holds(Modifiers::none())
    }

    pub fn type_text(&mut self, text: &str) -> &mut Self {
        self.cx.simulate_input(text);
        self
    }

    pub fn wait(&mut self, time: Duration) -> &mut Self {
        self.cx.executor().advance_clock(time);
        self.cx.run_until_parked();
        self
    }

    pub fn text(&self) -> String {
        self.cx.read(|cx| self.editor.read(cx).buffer().text())
    }

    /// The text with its carets.
    pub fn marked(&self) -> String {
        self.cx.read(|cx| {
            let buffer = self.editor.read(cx).buffer();
            with_marks(&buffer.text(), buffer.selections())
        })
    }

    #[track_caller]
    pub fn shows(&mut self, marked: &str) -> &mut Self {
        assert_eq!(self.marked(), marked);
        self
    }
}

/// Presses a key. After `ctrl+`, Ctrl was pressed twice and is held, as in `ctrl+ctrl-down`.
pub fn press_key(keys: &'static str, window: &mut Window, cx: &mut App) {
    let key = keys.trim_start_matches("ctrl+");
    if key != keys {
        for modifiers in [Modifiers::control(), Modifiers::none(), Modifiers::control()] {
            let event = ModifiersChangedEvent { modifiers, ..Default::default() };
            window.dispatch_event(event.to_platform_input(), cx);
        }
    }
    window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
}

/// Lets several things happen before the window is drawn again, as in a real program. The test window draws after each update.
pub struct Now<'a> {
    window: &'a mut Window,
    cx: &'a mut App,
}

impl Screen {
    pub fn at_once(&mut self, happen: impl FnOnce(&Self, &mut Now)) {
        self.before_a_step(happen);
        self.cx.run_until_parked();
    }

    /// Like `at_once`, but then the other threads and the window get only one of their many steps done.
    pub fn before_a_step(&mut self, happen: impl FnOnce(&Self, &mut Now)) {
        let mut cx = self.cx.clone();
        cx.update(|window, cx| happen(self, &mut Now { window, cx }));
        self.cx.executor().tick();
    }
}

impl Now<'_> {
    pub fn key(&mut self, _: &Screen, key: &'static str) {
        press_key(key, self.window, self.cx);
    }

    pub fn send(&mut self, _: &Screen, event: impl InputEvent) {
        self.window.dispatch_event(event.to_platform_input(), self.cx);
    }

    /// Calls the editor directly, as GPUI does for the input method.
    pub fn editor<R>(
        &mut self,
        screen: &Screen,
        call: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) -> R,
    ) -> R {
        screen.editor.update(self.cx, |editor, cx| call(editor, self.window, cx))
    }
}

/// The mouse.
impl Screen {
    /// The middle of the left edge of a character that is in view.
    pub fn place(&self, line: i32, column: f32) -> Point<Pixels> {
        let lines = self.cx.read(|cx| self.editor.read(cx).buffer().line_count());
        let gutter = lines.to_string().len() as f32 + 3.0;
        point(px((gutter + column) * COLUMN), px((line as f32 + 0.5) * LINE))
    }

    pub fn send(&mut self, event: impl InputEvent) -> &mut Self {
        self.cx.simulate_event(event);
        self
    }

    pub fn mouse_down(&mut self, position: Point<Pixels>, click_count: usize, modifiers: Modifiers) -> &mut Self {
        self.send(MouseDownEvent { position, click_count, modifiers, button: MouseButton::Left, first_mouse: false })
    }

    pub fn mouse_up(&mut self, position: Point<Pixels>) -> &mut Self {
        self.send(MouseUpEvent { position, button: MouseButton::Left, modifiers: Modifiers::none(), click_count: 1 })
    }

    pub fn drag(&mut self, position: Point<Pixels>) -> &mut Self {
        self.send(MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers: Modifiers::none() })
    }

    pub fn click(&mut self, position: Point<Pixels>, modifiers: Modifiers) -> &mut Self {
        self.mouse_down(position, 1, modifiers).mouse_up(position)
    }

    /// Clicks several times in the same place, as fast as a user does.
    pub fn clicks(&mut self, position: Point<Pixels>, count: usize) -> &mut Self {
        for click in 1..=count {
            self.mouse_down(position, click, Modifiers::none()).mouse_up(position);
        }
        self
    }
}

/// What was painted, in lines and columns from the upper left corner of the text area.
impl Screen {
    /// The line and column of each caret.
    pub fn carets(&mut self) -> Vec<(i32, i32)> {
        let carets = self.boxes(|quad, _| quad.size.width == px(CARET));
        carets.into_iter().map(|(line, column, _)| (line, column)).collect()
    }

    /// The line, column and width of each stretch of selected text.
    pub fn selections(&mut self) -> Vec<(i32, i32, i32)> {
        self.boxes(|quad, side| quad.left() != px(0.0) && quad.size.width != px(CARET) && side != px(1.0))
    }

    /// The line and column of each box around a bracket.
    pub fn bracket_boxes(&mut self) -> Vec<(i32, i32)> {
        let mut sides = self.boxes(|_, side| side == px(1.0));
        sides.dedup();
        let place = |(line, column, width)| {
            assert_eq!(width, 1, "a box is as wide as its bracket");
            (line, column)
        };
        sides.into_iter().map(place).collect()
    }

    /// The lines with a background of their own, from the left side of the window to the right.
    pub fn caret_lines(&mut self) -> Vec<i32> {
        let whole = self.cx.update(|window, _| window.viewport_size().width);
        self.boxes(|quad, _| quad.left() == px(0.0) && quad.size.width == whole)
            .into_iter()
            .map(|(line, ..)| line)
            .collect()
    }

    /// The line, column and width of those wanted among the boxes on the window, without the one behind everything and the scrollbar.
    ///
    /// GPUI paints an empty box as its four sides. Each has the size of the whole box, but can only be seen in one narrow part. So `wanted`
    /// also gets the shorter side of what can be seen.
    fn boxes(&mut self, wanted: impl Fn(&Bounds<Pixels>, Pixels) -> bool) -> Vec<(i32, i32, i32)> {
        let left = self.place(0, 0.0).x;
        let (quads, scale, end) = self.cx.update(|window, _| {
            (window.painted_quads(), window.scale_factor(), window.viewport_size().width - px(STRIP))
        });
        let mut boxes = Vec::new();
        for quad in &quads[1..] {
            let bounds = quad.bounds.map(|side| px(side.as_f32() / scale));
            let seen = quad.bounds.intersect(&quad.content_mask.bounds).size;
            if bounds.left() < end && wanted(&bounds, px(seen.width.as_f32().min(seen.height.as_f32()) / scale)) {
                let columns = |pixels: Pixels| (pixels / px(COLUMN)).round() as i32;
                let line = (bounds.top() / px(LINE)).round() as i32;
                boxes.push((line, columns(bounds.left() - left), columns(bounds.size.width)));
            }
        }
        boxes.sort();
        boxes
    }
}

/// Takes the marks out of a text.
fn without_marks(marked: &str) -> (String, Vec<Selection>) {
    let mut text = String::new();
    let mut selections: Vec<Selection> = Vec::new();
    let mut anchor = None;
    for character in marked.chars() {
        let here = text.len();
        match character {
            '[' => anchor = Some(here),
            ']' => selections.last_mut().unwrap().anchor = here,
            '‹' => text.push('['),
            '›' => text.push(']'),
            '|' => selections.push(Selection { anchor: anchor.take().unwrap_or(here), head: here }),
            other => text.push(other),
        }
    }
    (text, selections)
}

fn with_marks(text: &str, selections: &[Selection]) -> String {
    let mut marked = text.to_owned();
    let [open, caret, close] = ['\u{1}', '\u{2}', '\u{3}']; // Until the brackets of the text are written as they should be.
    // From the last to the first, so that the offsets of the marks still to do stay right.
    for &Selection { anchor, head } in selections.iter().rev() {
        if anchor > head {
            marked.insert(anchor, close);
        }
        marked.insert(head, caret);
        if anchor < head {
            marked.insert(anchor, open);
        }
    }
    marked.replace('[', "‹").replace(']', "›").replace(open, "[").replace(caret, "|").replace(close, "]")
}
