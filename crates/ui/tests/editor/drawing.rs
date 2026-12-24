//! What is painted: lines, their numbers, carets and selections.

use crate::painted::{Painted, paint, rows};
use crate::picture::contrast;
use crate::screen::{LINE, Screen};
use gpui::{px, size};
use ui::Language;
#[cfg(target_os = "linux")]
use {
    crate::screen::{CARET, document},
    gpui::{
        Focusable, HeadlessAppContext, InputEvent, MouseButton, MouseDownEvent, PlatformTextSystem, point, prelude::*,
    },
    proptest::prelude::*,
    std::sync::Arc,
    text::{Buffer, Selection},
    ui::Editor,
};

const WIDTH: f32 = 800.0;

#[test]
fn lines_are_painted_beside_their_numbers() {
    assert_eq!(rows(&paint("one\n\n  three", None, WIDTH)), [" 1  one", " 2", " 3    three"]);
    let lines = "x\n".repeat(99);
    let painted = rows(&paint(&lines, None, WIDTH));
    assert_eq!(painted.len(), 10, "only lines in view are painted");
    assert_eq!((painted[0].as_str(), painted[9].as_str()), ("   1  x", "  10  x"));
}

#[test]
fn a_tab_reaches_to_the_next_tab_stop() {
    let text = "\ta\na\tb\nabc\td\nabcd\te\n\t\tf";
    let expected = [" 1      a", " 2  a   b", " 3  abc d", " 4  abcd    e", " 5          f"];
    assert_eq!(rows(&paint(text, None, WIDTH)), expected);

    let mut screen = Screen::open("\t|a\tb");
    assert_eq!(screen.carets(), [(0, 4)]);
    screen.press("end");
    assert_eq!(screen.carets(), [(0, 9)]);
    // A tab is one character, so there is a place for the caret only at its ends.
    for (column, expected) in [(1.9, "|\ta\tb"), (2.1, "\t|a\tb"), (6.0, "\ta|\tb"), (7.0, "\ta\t|b")] {
        let place = screen.place(0, column);
        screen.click(place, Default::default()).shows(expected);
    }
    let mut screen = Screen::open("\tabcdef|");
    let place = screen.place(0, 6.1);
    screen.click(place, Default::default()).shows("\tab|cdef");
}

#[test]
fn a_very_long_line_is_marked_as_cut_off() {
    let mark = |text: &str| {
        let characters = paint(text, None, 200_000.0);
        let first = characters.iter().filter(|painted| painted.line == 0);
        first.filter(|painted| painted.character == 'é').count()
    };
    let end = |text: &str| rows(&paint(text, None, 200_000.0))[0].chars().rev().take(4).collect::<String>();
    let line = "é".repeat(10_000);
    assert_eq!((mark(&line), end(&line).as_str()), (10_000, "éééé"));
    let line = "é".repeat(10_001);
    assert_eq!((mark(&line), end(&line).as_str()), (10_000, "lluf"));
}

#[test]
fn a_cut_never_goes_through_a_character() {
    // Some of these have a cut in the middle of an emoji, wherever the drawing stops copying.
    for start in ["", "a", "aa", "aaa"] {
        let characters = paint(&format!("{start}{}", "😀".repeat(20_000)), None, 400_000.0);
        assert_eq!(characters.iter().filter(|painted| painted.colour.is_none()).count(), 10_000 - start.len());
    }
}

#[test]
fn many_long_lines_have_their_colours() {
    let line = format!("{}\"é\"\n", "a ".repeat(3000));
    let painted = paint(&line.repeat(9), Some(Language::Rust), 200_000.0);
    let of = |character| painted.iter().filter(move |painted| painted.character == character);
    let (names, strings): (Vec<_>, Vec<_>) = (of('a').collect(), of('é').collect());
    assert_eq!((names.len(), strings.len()), (27_000, 9));
    assert!(names.iter().all(|name| name.colour == names[0].colour));
    assert!(strings.iter().all(|string| string.colour == strings[0].colour && string.colour != names[0].colour));
}

#[test]
fn text_behind_the_cut_can_still_be_edited() {
    let line = "x".repeat(20_000);
    let mut screen = Screen::open(&format!("{line}|\nb"));
    screen.type_text("a").shows(&format!("{line}a|\nb"));
    let place = screen.carets();
    assert_eq!(place.len(), 1, "the caret is shown at the cut");
    screen.type_text("b").shows(&format!("{line}ab|\nb"));
    assert_eq!(screen.carets(), place);
}

#[test]
fn a_selection_covers_its_text_and_the_line_endings_in_it() {
    let mut screen = Screen::open("a[bc\n\nde|f");
    assert_eq!(screen.selections(), [(0, 1, 3), (1, 0, 1), (2, 0, 2)]);
    assert_eq!(screen.carets(), [(2, 2)]);
    screen.press("shift-left shift-left");
    assert_eq!(screen.selections(), [(0, 1, 3), (1, 0, 1)]);
    screen.press("right");
    assert_eq!(screen.selections(), []);
    let mut screen = Screen::open("a\nb[\n|c");
    assert_eq!(screen.selections(), [(1, 1, 1)], "only a line ending");
    screen.press("down");
    assert_eq!(screen.selections(), []);
}

#[test]
fn an_editor_without_the_focus_shows_no_caret() {
    let mut screen = Screen::open("a|");
    assert_eq!(screen.carets().len(), 1);
    screen.cx.update(|window, cx| window.blur(cx));
    screen.cx.run_until_parked();
    assert_eq!(screen.carets().len(), 0);
}

#[test]
fn the_view_follows_the_caret() {
    let text: String = (0..100).map(|number| format!("{number}{}\n", "x".repeat(200))).collect();
    let mut screen = Screen::with(&format!("|{text}"), None, size(px(400.0), px(5.0 * LINE)));
    screen.press("ctrl-end");
    assert_eq!(screen.carets(), [(4, 0)], "the last line is at the bottom");
    screen.press("up up up up");
    assert_eq!(screen.carets(), [(0, 0)]);
    screen.press("up");
    assert_eq!(screen.carets(), [(0, 0)], "scrolled up by one line");
    screen.press("end");
    // 400 pixels are 47.6 columns. Six are for the line numbers, and one stays free beside the caret.
    assert_eq!(screen.carets(), [(0, 41)]);
    screen.press("left");
    assert_eq!(screen.carets(), [(0, 40)]);
    screen.press("home");
    assert_eq!(screen.carets(), [(0, 0)]);
    let edge = screen.place(0, 41.0);
    screen.click(edge, Default::default()).press("right right");
    assert_eq!(screen.carets(), [(0, 41)], "scrolled no further than needed");
}

#[test]
fn a_line_at_the_edge_can_be_partly_in_view() {
    let mut screen = Screen::with("|a\nb\nc\nd", None, size(px(400.0), px(2.5 * LINE)));
    screen.press("ctrl-end");
    assert_eq!(screen.carets(), [(2, 1)], "from 30 to 50 pixels");
    screen.press("up up");
    assert_eq!(screen.carets(), [(0, 1)]);
}

#[test]
fn colours_reach_the_screen() {
    let painted = paint("let a = \"é\"; // 😀", Some(Language::Rust), WIDTH);
    let colour_at = |column: usize| {
        let at = |painted: &&Painted| painted.column == column + 4;
        painted.iter().find(at).unwrap().colour
    };
    let (keyword, name, string, comment) = (colour_at(0), colour_at(4), colour_at(9), colour_at(13));
    assert_eq!(colour_at(2), keyword);
    assert_eq!((colour_at(8), colour_at(10)), (string, string));
    assert_eq!(colour_at(16), None, "the emoji keeps its own colours");
    for (one, other) in [(keyword, name), (keyword, string), (name, string), (string, comment), (comment, name)] {
        assert_ne!(one, other);
    }
}

#[test]
fn each_line_has_its_own_colours() {
    let painted = paint("// note\nlet a = 1;", Some(Language::Rust), WIDTH);
    let colour_of = |character| painted.iter().find(|painted| painted.character == character).unwrap().colour;
    assert_eq!(colour_of('/'), colour_of('n'));
    let keyword = paint("let", Some(Language::Rust), WIDTH).last().unwrap().colour;
    assert_eq!(colour_of('l'), keyword, "not the colour of the comment");
}

#[test]
fn the_number_of_the_line_with_the_caret_stands_out() {
    let painted = paint("a\nb\nc", None, WIDTH);
    let colours: Vec<_> =
        painted.iter().filter(|painted| painted.column == 1).map(|painted| painted.colour.unwrap()).collect();
    let behind = painted[0].behind;
    assert_eq!(colours[1], colours[2]);
    assert!(contrast(colours[0], behind) > contrast(colours[1], behind));
}

#[cfg(target_os = "linux")]
proptest! {
    #![proptest_config(ProptestConfig::with_cases(50))]

    /// The fonts for tests accept everything. The real ones treat some characters in a special way.
    #[test]
    fn real_fonts_can_draw_any_text(pieces in prop::collection::vec(prop::sample::select(ODD), 0..30), x in 0.0..400.0f32) {
        let mut cx = REAL_FONTS.with(|fonts| HeadlessAppContext::with_platform(fonts.clone(), Arc::new(()), || Ok(None)));
        let text = pieces.concat();
        let buffer = Buffer::new(&text).unwrap();
        let window = cx.open_window(size(px(400.0), px(5.0 * LINE)), |_, cx| cx.new(|cx| Editor::new(document(buffer), None, cx)));
        let window = window.unwrap();
        cx.run_until_parked();
        for line in 0..5 {
            let position = point(px(x), px((line as f32 + 0.5) * LINE));
            let click = MouseDownEvent { position, click_count: 2, button: MouseButton::Left, ..Default::default() };
            cx.update_window(window.into(), |_, window, cx| {
                window.dispatch_event(click.to_platform_input(), cx);
                window.draw(cx).clear(cx);
            }).unwrap();
        }
        let editor = window.root(&mut cx).unwrap();
        prop_assert_eq!(cx.update(|cx| editor.read(cx).buffer().text()), text);
    }
}

/// The width of real letters is not a round number, so many of them can end just before the place where they should.
#[cfg(target_os = "linux")]
#[test]
fn a_tab_has_a_width_and_ends_at_a_tab_stop_with_real_fonts() {
    for length in 1..=80 {
        let mut buffer = Buffer::new(&format!("{}\ty", "x".repeat(length))).unwrap();
        let carets = [0, length, length + 1].map(|place| Selection { anchor: place, head: place });
        buffer.set_selections(carets.to_vec()).unwrap();

        let mut cx =
            REAL_FONTS.with(|fonts| HeadlessAppContext::with_platform(fonts.clone(), Arc::new(()), || Ok(None)));
        let window = cx.open_window(size(px(1000.0), px(LINE)), |window, cx| {
            let editor = cx.new(|cx| Editor::new(document(buffer), None, cx));
            window.focus(&editor.focus_handle(cx), cx);
            editor
        });
        cx.run_until_parked();
        let quads = cx.update_window(window.unwrap().into(), |_, window, _| window.painted_quads()).unwrap();
        let carets = quads.iter().filter(|quad| quad.bounds.size.width.as_f32() == 2.0 * CARET);
        let mut carets: Vec<f32> = carets.map(|quad| quad.bounds.origin.x.as_f32()).collect();
        carets.sort_by(f32::total_cmp);
        let [start, tab, end] = carets[..] else { panic!("{carets:?}") };
        let column = (tab - start) / length as f32;
        let expected = (length / 4 + 1) * 4;
        assert!(((end - start) / column - expected as f32).abs() < 0.25, "a tab after {length} letters: {carets:?}");
    }
}

#[cfg(target_os = "linux")]
thread_local! {
    static REAL_FONTS: Arc<dyn PlatformTextSystem> = gpui_platform::current_platform(true).text_system();
}

/// Characters that are invisible, combine with others, run from right to left or end a line in some programs.
#[cfg(target_os = "linux")]
const ODD: &[&str] = &[
    "a",
    " ",
    "\t",
    "\n",
    "\r",
    "\0",
    "\u{7}",
    "\u{b}",
    "\u{c}",
    "\u{1b}",
    "\u{7f}",
    "\u{85}",
    "\u{ad}",
    "\u{301}",
    "e\u{301}",
    "\u{200b}",
    "\u{200d}",
    "\u{202e}",
    "\u{2028}",
    "\u{2029}",
    "\u{2066}",
    "\u{fe0f}",
    "\u{feff}",
    "\u{fffc}",
    "\u{e000}",
    "\u{10ffff}",
    "👩‍👩‍👧‍👦",
    "🇫🇷",
    "🇫",
    "한",
    "ש",
    "ع",
    "क्षि",
];
