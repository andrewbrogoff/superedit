//! Input methods and dead keys, called in the way that GPUI does for each system.

use crate::screen::{LINE, Screen};
use gpui::{ElementInputHandler, PlatformInputHandler, px, size};
use std::ops::Range;

impl Screen {
    /// Calls the editor as the system does.
    fn system<R>(&mut self, call: impl FnOnce(&mut PlatformInputHandler) -> R) -> R {
        let editor = self.editor.clone();
        let mut handler = self.cx.update(|window, cx| {
            let input = ElementInputHandler::new(window.bounds(), editor);
            PlatformInputHandler::new(window.to_async(cx), Box::new(input))
        });
        let result = call(&mut handler);
        self.cx.run_until_parked();
        result
    }

    fn compose(&mut self, text: &str, selected: Option<Range<usize>>) -> &mut Self {
        self.system(|system| system.replace_and_mark_text_in_range(None, text, selected));
        self
    }

    fn commit(&mut self, text: &str) -> &mut Self {
        self.system(|system| system.replace_text_in_range(None, text));
        self
    }

    fn underlined(&mut self) -> usize {
        self.cx.update(|window, _| window.painted_underlines().len())
    }
}

#[test]
fn a_composition_replaces_itself_and_is_one_undo_step() {
    let mut screen = Screen::open("|");
    screen.type_text("a").compose("n", None).compose("ni", None).shows("ani|");
    assert_eq!(screen.underlined(), 1);
    assert_eq!(screen.system(|system| system.marked_text_range()), Some(1..3));
    screen.commit("你").shows("a你|");
    assert_eq!(screen.underlined(), 0);
    assert_eq!(screen.system(|system| system.marked_text_range()), None);
    screen.type_text("b").press("ctrl-z").shows("a你|").press("ctrl-z").shows("a|").press("ctrl-z").shows("|");
}

#[test]
fn two_compositions_are_two_undo_steps() {
    let mut screen = Screen::open("|");
    screen.compose("ni", None).commit("你").compose("hao", None).commit("好").shows("你好|");
    screen.press("ctrl-z").shows("你|").press("ctrl-z").shows("|").press("ctrl-y ctrl-y").shows("你好|");
}

#[test]
fn a_composition_happens_at_every_caret() {
    let mut screen = Screen::open("😀|.\n[old|.");
    screen.compose("に", None).shows("😀に|.\nに|.");
    assert_eq!(screen.underlined(), 2);
    screen.compose("日本", Some(0..1)).shows("😀[日|本.\n[日|本.");
    let marked = screen.system(|system| system.marked_text_range());
    assert_eq!(marked, Some(2..4));
    screen.system(|system| system.replace_and_mark_text_in_range(marked, "日", None));
    screen.shows("😀日|.\n日|.");
    screen.commit("日本語").shows("😀日本語|.\n日本語|.").press("ctrl-z").shows("😀|.\n[old|.");
}

/// A dead key shows its accent until the next key decides which letter it is on.
#[test]
fn a_dead_key_and_a_letter_make_one_letter() {
    let mut screen = Screen::open("caf|");
    screen.compose("´", None).shows("caf´|").commit("é").shows("café|").press("ctrl-z").shows("caf|");
}

/// Systems cancel in different ways: with an empty composition, with an empty text, or with an empty text in the marked place.
#[test]
fn a_cancelled_composition_leaves_no_trace() {
    for way in 0..3 {
        let mut screen = Screen::open("|");
        screen.type_text("a").press("shift-left");
        screen.compose("n", None).compose("ni", None).shows("ni|");
        screen.system(|system| match way {
            0 => system.replace_and_mark_text_in_range(None, "", None),
            1 => system.replace_text_in_range(None, ""),
            _ => {
                let marked = system.marked_text_range();
                system.replace_text_in_range(marked, "");
            }
        });
        screen.shows("|a]");
        assert_eq!(screen.underlined(), 0);
        screen.press("ctrl-z").shows("|");
    }
}

/// Windows sends this now and then without any composition.
#[test]
fn an_empty_text_outside_a_composition_changes_nothing() {
    let mut screen = Screen::open("[a|");
    screen.commit("").shows("[a|").compose("", None).shows("[a|");
}

#[test]
fn a_composition_that_the_system_ends_stays_as_it_is() {
    let mut screen = Screen::open("|");
    screen.compose("ni", None).system(|system| system.unmark_text());
    assert_eq!(screen.underlined(), 0);
    screen.compose("hao", None).shows("nihao|");
}

#[test]
fn moving_the_caret_ends_a_composition() {
    let mut screen = Screen::open("|");
    screen.compose("ni", None).press("home").compose("x", None).shows("x|ni");
    let end = screen.place(0, 3.0);
    screen.click(end, Default::default()).compose("y", None).shows("xniy|");
}

/// Holding a key on a Mac offers accents, and the chosen letter must replace the one that was typed.
#[test]
fn the_system_can_name_the_text_to_replace() {
    let mut screen = Screen::open("|");
    screen.type_text("😀e").system(|system| system.replace_text_in_range(Some(2..3), "é"));
    screen.shows("😀é|");
    screen.system(|system| system.replace_and_mark_text_in_range(Some(0..2), "x", None));
    screen.shows("x|é").commit("y").shows("y|é");
}

#[test]
fn the_system_can_ask_what_is_where() {
    let mut screen = Screen::open("a😀\nb|c]d");
    let selected = screen.system(|system| system.selected_text_range(false)).unwrap();
    assert_eq!((selected.range, selected.reversed), (5..6, true));
    assert_eq!(screen.system(|system| system.text_for_range(1..5, &mut None)).unwrap(), "😀\nb");
    screen.press("right");
    let caret = screen.system(|system| system.selected_text_range(false)).unwrap();
    assert_eq!((caret.range, caret.reversed), (6..6, false));
    // The middle of the emoji is no place.
    assert_eq!(screen.system(|system| system.text_for_range(2..5, &mut None)), None);

    let place = screen.place(1, 2.1);
    assert_eq!(screen.system(|system| system.character_index_for_point(place)), Some(6));
    let bounds = screen.system(|system| system.bounds_for_range(5..7)).unwrap();
    assert_eq!(bounds.origin, screen.place(1, 1.0) - gpui::point(px(0.0), px(LINE / 2.0)));
    assert_eq!(bounds.size.height, px(LINE));
    assert!((f32::from(bounds.size.width) - 2.0 * crate::screen::COLUMN).abs() < 0.01);
}

#[test]
fn a_place_out_of_view_has_no_bounds() {
    let mut screen = Screen::with("|a\nb\nc\nd", None, size(px(800.0), px(2.0 * LINE)));
    assert!(screen.system(|system| system.bounds_for_range(2..2)).is_some());
    assert!(screen.system(|system| system.bounds_for_range(6..6)).is_none());
}

#[test]
fn a_composition_in_a_full_document_is_refused() {
    let mut screen = Screen::open(&format!("{}|", "x".repeat(text::MAX_BYTES)));
    screen.compose("n", None);
    assert!(screen.cx.has_pending_prompt());
    assert_eq!(screen.text().len(), text::MAX_BYTES);
    assert_eq!(screen.system(|system| system.marked_text_range()), None);
}
