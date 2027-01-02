//! The painted characters of an editor, in lines and columns.

use crate::picture::{Glyph, Studio};
use crate::screen::{COLUMN, LINE, STRIP, document, press_key};
use gpui::{Focusable, Hsla, Rgba, px, size};
use text::Buffer;
use ui::{Choice, Editor, Language};

/// One character on the screen, in lines and columns from the upper left corner of the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Painted {
    pub line: usize,
    pub column: usize,
    pub character: char,
    /// `None` for an emoji, which has its own colours.
    pub colour: Option<Hsla>,
    pub behind: Rgba,
}

/// Shows a document in a window of ten lines, and returns every character that was painted, line by line.
pub fn paint(text: &str, language: Option<Language>, width: f32) -> Vec<Painted> {
    paint_after("", Choice::default(), text, language, width)
}

/// The same after some keys were pressed, in one of the themes.
pub fn paint_after(
    keys: &'static str,
    choice: Choice,
    text: &str,
    language: Option<Language>,
    width: f32,
) -> Vec<Painted> {
    paint_editor(keys, choice, text, language, width, false)
}

/// The same, with long lines in several rows.
pub fn paint_wrapped(keys: &'static str, text: &str, language: Option<Language>, width: f32) -> Vec<Painted> {
    paint_editor(keys, Choice::default(), text, language, width, true)
}

fn paint_editor(
    keys: &'static str,
    choice: Choice,
    text: &str,
    language: Option<Language>,
    width: f32,
    wraps: bool,
) -> Vec<Painted> {
    let mut studio = Studio::new();
    studio.cx.update(ui::bind_keys);
    studio.cx.update(|cx| ui::choose(choice, cx));
    let buffer = Buffer::new(text).unwrap();
    let window = studio.cx.open_window(size(px(width + STRIP), px(10.0 * LINE)), |window, cx| {
        let editor = gpui::AppContext::new(cx, |cx| Editor::new(document(buffer), language, cx));
        editor.update(cx, |editor, _| editor.wraps = wraps);
        window.focus(&editor.focus_handle(cx), cx);
        editor
    });
    let window = window.unwrap().into();
    studio.take_picture(window); // Keys go to what was drawn last.
    for key in keys.split_whitespace() {
        studio.cx.update_window(window, |_, window, cx| press_key(key, window, cx)).unwrap();
    }
    let mut painted: Vec<_> = studio.take_picture(window).glyphs.into_iter().map(in_columns).collect();
    painted.sort_by_key(|painted| (painted.line, painted.column));
    painted
}

fn in_columns(Glyph { character, place, colour, behind, .. }: Glyph) -> Painted {
    let column = (f32::from(place.x) / COLUMN).round() as usize;
    Painted { line: (f32::from(place.y) / LINE) as usize, column, character, colour, behind }
}

/// What a user reads, with a space where nothing was painted.
pub fn rows(painted: &[Painted]) -> Vec<String> {
    let mut rows = vec![String::new(); painted.iter().map(|painted| painted.line + 1).max().unwrap_or(0)];
    for Painted { line, column, character, .. } in painted {
        let gap = column - rows[*line].chars().count().min(*column);
        rows[*line].extend(std::iter::repeat_n(' ', gap));
        rows[*line].push(*character);
    }
    rows
}
