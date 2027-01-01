//! What is painted: lines, their numbers, carets and selections.

use crate::painted::{Painted, paint, paint_after, paint_wrapped, rows};
use crate::picture::{Glyph, Studio, UNDRAWABLE, contrast};
use crate::screen::{COLUMN, LINE, Screen, document};
use gpui::{
    App, Bounds, Modifiers, OperatingSystem, ScaledPixels, ScrollDelta, ScrollEvent, Window, point, prelude::*, px,
    size,
};
use proptest::prelude::*;
use text::{Buffer, Selection};
use ui::{Choice, Editor, Language};
use unicode_segmentation::UnicodeSegmentation;
#[cfg(target_os = "linux")]
use {
    crate::picture::REAL_FONTS,
    crate::screen::CARET,
    gpui::{Focusable, HeadlessAppContext, InputEvent, MouseButton, MouseDownEvent},
    std::sync::Arc,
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
fn a_very_long_line_in_several_rows_is_marked_as_cut_off() {
    let mark = |text: &str| {
        let characters = paint_wrapped("", text, None, 200_000.0);
        let first = characters.iter().filter(|painted| painted.line == 0);
        first.filter(|painted| painted.character == 'é').count()
    };
    let end = |text: &str| rows(&paint_wrapped("", text, None, 200_000.0))[0].chars().rev().take(4).collect::<String>();
    let line = "é".repeat(10_000);
    assert_eq!((mark(&line), end(&line).as_str()), (10_000, "éééé"));
    let line = "é".repeat(10_001);
    assert_eq!((mark(&line), end(&line).as_str()), (10_000, "lluf"));
}

#[test]
fn a_cut_never_goes_through_a_character() {
    // Some of these have a cut in the middle of an emoji, wherever the drawing stops copying.
    for start in ["", "a", "aa", "aaa"] {
        let characters = paint_wrapped("", &format!("{start}{}", "😀".repeat(20_000)), None, 400_000.0);
        assert_eq!(characters.iter().filter(|painted| painted.colour.is_none()).count(), 10_000 - start.len());
    }
}

/// Pieces of code that take as many columns as they have characters, or not: tabs, wide ones, and some made of several.
fn pieces() -> impl Strategy<Value = String> {
    const PIECES: &[&str] = &["let a = 1; ", "é", "\t", "😀", "e\u{301}", "漢字", "नमस्ते ", "=> != "];
    prop::collection::vec((prop::sample::select(PIECES), 1..3000_usize), 1..8)
        .prop_map(|pieces| pieces.into_iter().map(|(piece, times)| piece.repeat(times)).collect())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    /// Only a part of a long line is drawn, and that changes with each move.
    #[test]
    fn a_caret_anywhere_in_a_long_line_is_where_a_click_puts_it(line in pieces(), at in any::<prop::sample::Index>()) {
        let mut buffer = Buffer::new(&line).unwrap();
        let ends: Vec<_> = line.grapheme_indices(true).map(|(start, whole)| start + whole.len()).collect();
        let at = *at.get(&ends);
        buffer.set_selections(vec![Selection { anchor: at, head: at }]).unwrap();
        let mut screen = Screen::show(OperatingSystem::Linux, buffer, None, size(px(100.0 * COLUMN), px(10.0 * LINE)));
        let marked = screen.marked();
        screen.press("left right").shows(&marked);
        let column = screen.carets()[0].1;
        prop_assert!((0..96).contains(&column), "the caret is in view: {}", column);
        let place = |column| screen.place(0, column as f32);
        let (here, elsewhere) = (place(column), place(if column < 50 { column + 40 } else { column - 40 }));
        screen.click(elsewhere, Modifiers::none()).click(here, Modifiers::none()).shows(&marked);
        prop_assert_eq!(screen.carets(), [(0, column)]);
    }
}

#[test]
fn the_editor_reuses_widths_and_forgets_only_some_when_full() {
    use gpui::EntityInputHandler;

    // The editor measures these characters separately. Painting a whole piece is a different request.
    let (mut studio, count) =
        Studio::counting(|text| text.len() == 3 && text.starts_with(|c| ('\u{4e00}'..='\u{5e00}').contains(&c)));
    let buffer = Buffer::new("").unwrap();
    let window = studio
        .cx
        .open_window(size(px(WIDTH), px(3.0 * LINE)), |_, cx| cx.new(|cx| Editor::new(document(buffer), None, cx)))
        .unwrap();
    let editor = window.root(&mut studio.cx).unwrap();
    let mut replace = |text: &str| {
        studio
            .cx
            .update_window(window.into(), |_, window, cx| {
                editor.update(cx, |editor, cx| {
                    let end = editor.buffer().text().encode_utf16().count();
                    editor.replace_text_in_range(Some(0..end), text, window, cx);
                });
            })
            .unwrap();
        // GPUI itself also caches the preceding frame's layouts.
        studio.take_picture(window.into());
        studio.take_picture(window.into());
        count()
    };
    // The final piece would be a single character too. Give it a suffix to keep painting out of the count.
    let mut line: String = ('\u{4e00}'..'\u{5e00}').chain(['.']).collect();
    assert_eq!(replace(&line), 4096);
    replace("other text");
    assert_eq!(replace(&line), 4096, "all the widths still fit");
    line.push('\u{5e00}');
    let before = replace(&line);
    replace("other text");
    let measured = replace(&line) - before;
    assert!((1..4097).contains(&measured), "measured {measured} of 4097 again");
}

#[test]
fn one_oversized_grapheme_is_drawn_as_one_sign_and_keeps_its_bytes() {
    let ordinary = "x".repeat(4096);
    assert!(rows(&paint(&ordinary, None, WIDTH))[0].starts_with(" 1  xxxxx"));
    let letter = format!("e{}", "\u{301}".repeat(8192));
    let text = format!("a{letter}b");
    assert_eq!(rows(&paint(&text, None, WIDTH)), [" 1  a�b"]);
    let mut screen = Screen::open(&format!("a|{letter}b"));
    screen.press("right").shows(&format!("a{letter}|b"));
    assert_eq!(screen.carets(), [(0, 2)]);
    screen.click(screen.place(0, 1.1), Modifiers::none()).shows(&format!("a|{letter}b"));
    screen.click(screen.place(0, 1.9), Modifiers::none()).shows(&format!("a{letter}|b"));
    assert_eq!(screen.text(), text);
    assert_eq!(rows(&paint(&letter, None, WIDTH)), [" 1  �"]);
    // U+0600 joins the next letter, even if that letter is plain ASCII.
    let prefixed = format!("{}e\u{301}", "\u{600}".repeat(2047));
    assert_eq!(prefixed.graphemes(true).count(), 1);
    assert_eq!(rows(&paint(&prefixed, None, WIDTH)), [" 1  �"]);
}

#[test]
fn the_end_of_a_very_long_line_is_drawn_like_that_of_a_short_one() {
    let end = |start: &str, count: usize| {
        let text = format!("{start}{}\t😀 \"é\" 1", "a = 1; ".repeat(count));
        let painted = paint_after("end", Choice::default(), &text, Some(Language::Rust), WIDTH);
        let end = painted.into_iter().filter(|painted| painted.line == 0 && painted.column > 90);
        end.map(|painted| (painted.column, painted.character, painted.colour)).collect::<Vec<_>>()
    };
    // An é takes two bytes, but one column. So the last piece begins at another place between two tab stops each time.
    for start in ["", "é", "éé", "ééé"] {
        assert_eq!(end(start, 100_000), end(start, 100), "both end as far behind a tab stop");
    }
}

#[test]
fn a_selection_at_the_end_of_a_very_long_line_is_shown() {
    let mut screen = Screen::open(&format!("{}[abc|\nb", "x".repeat(1_000_000)));
    screen.press("shift-left");
    // 800 pixels are 102.6 columns. Four are for the line numbers, and one stays free beside the caret.
    assert_eq!(screen.selections(), [(0, 96, 2)]);
}

#[test]
fn nobody_scrolls_sideways_past_the_end_of_the_longest_line() {
    let mut screen = Screen::open(&format!("{}|{}\nb", "x".repeat(20_000), "x".repeat(20)));
    let [(line, column)] = screen.press("end").press(&"left ".repeat(20)).carets()[..] else { panic!("one caret") };
    let position = screen.place(0, 1.0);
    for (scrolled, moved) in [(10.0, 10), (-1000.0, 0)] {
        let delta = ScrollDelta::Pixels(point(px(COLUMN * scrolled), px(0.0)));
        screen.send(ScrollEvent { position, delta, ..Default::default() });
        assert_eq!(screen.carets(), [(line, column + moved)]);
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
    // 400 pixels are 51.3 columns. Six are for the line numbers, and one stays free beside the caret.
    assert_eq!(screen.carets(), [(0, 44)]);
    screen.press("left");
    assert_eq!(screen.carets(), [(0, 43)]);
    screen.press("home");
    assert_eq!(screen.carets(), [(0, 0)]);
    let edge = screen.place(0, 44.0);
    screen.click(edge, Default::default()).press("right right");
    assert_eq!(screen.carets(), [(0, 44)], "scrolled no further than needed");
}

#[test]
fn a_line_at_the_edge_can_be_partly_in_view() {
    let mut screen = Screen::with("|a\nb\nc\nd", None, size(px(400.0), px(2.5 * LINE)));
    screen.press("ctrl-end");
    assert_eq!(screen.carets(), [(2, 1)], "from 33 to 55 pixels");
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

#[test]
fn the_line_with_the_newest_caret_has_a_background() {
    let mut screen = Screen::with("|a\nb\nc\nd", None, size(px(400.0), px(3.0 * LINE)));
    assert_eq!(screen.caret_lines(), [0]);
    let place = screen.place(1, 0.0);
    screen.click(place, Modifiers { alt: true, shift: true, ..Default::default() });
    assert_eq!((screen.carets().len(), screen.caret_lines()), (2, vec![1]));
    screen.press("escape ctrl-end");
    assert_eq!(screen.caret_lines(), [2], "the last line is at the bottom");
    let delta = ScrollDelta::Pixels(point(px(0.0), px(LINE)));
    screen.send(ScrollEvent { position: place, delta, ..Default::default() });
    assert_eq!(screen.caret_lines(), [0; 0], "out of view");
}

#[cfg(target_os = "linux")]
proptest! {
    #![proptest_config(ProptestConfig::with_cases(50))]

    /// The fonts for tests accept everything. The real ones treat some characters in a special way.
    #[test]
    fn real_fonts_can_draw_any_text(pieces in prop::collection::vec(prop::sample::select(ODD), 0..30), x in 0.0..400.0f32) {
        let mut cx = with_real_fonts();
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

/// Shows a text with carets at some places, and returns how far to the right they are, from left to right.
#[cfg(target_os = "linux")]
fn real_places_of(text: &str, carets: &[usize]) -> Vec<f32> {
    real_places_in(1000.0, text, carets)
}

#[cfg(target_os = "linux")]
fn real_places_in(width: f32, text: &str, carets: &[usize]) -> Vec<f32> {
    let mut buffer = Buffer::new(text).unwrap();
    buffer.set_selections(carets.iter().map(|&place| Selection { anchor: place, head: place }).collect()).unwrap();
    let mut cx = with_real_fonts();
    let window = cx.open_window(size(px(width), px(2.0 * LINE)), |window, cx| {
        let editor = cx.new(|cx| Editor::new(document(buffer), None, cx));
        window.focus(&editor.focus_handle(cx), cx);
        editor
    });
    cx.run_until_parked();
    let quads = cx.update_window(window.unwrap().into(), |_, window, _| window.painted_quads()).unwrap();
    let carets = quads.iter().filter(|quad| quad.bounds.size.width.as_f32() == 2.0 * CARET);
    let mut places: Vec<_> = carets.map(|quad| quad.bounds.origin.x.as_f32()).collect();
    places.sort_by(f32::total_cmp);
    places
}

/// The width of real letters is not a round number, so many of them can end just before the place where they should.
#[cfg(target_os = "linux")]
#[test]
fn a_tab_has_a_width_and_ends_at_a_tab_stop_with_real_fonts() {
    for length in 1..=80 {
        let text = format!("{}\ty", "x".repeat(length));
        let [start, tab, end] = real_places_of(&text, &[0, length, length + 1])[..] else { panic!("three carets") };
        let column = (tab - start) / length as f32;
        let expected = (length / 4 + 1) * 4;
        assert!(((end - start) / column - expected as f32).abs() < 0.25, "a tab after {length} letters: {end}");
    }
}

/// Its pieces are laid out one by one, and each begins where the added widths of all letters and words before it lead to.
#[cfg(target_os = "linux")]
#[test]
fn the_pieces_of_a_long_line_fit_together_with_real_fonts() {
    const WORDS: &[&str] = &[
        "a => b != é漢字 ",
        "é\t漢 ",
        "नमस्ते दुनिया ",
        "a السلام ",
        "λόγος ",
        "Հայերեն ",
        "か\u{3099}き ",
        "1\u{fe0f}\u{20e3}#\u{fe0f}\u{20e3} ",
        "👩\u{200d}💻👍🏽🇩🇪 ",
    ];
    for words in WORDS {
        // Not from the first word on, which is not as far from a tab stop as the others.
        let starts: Vec<_> = (1..12).map(|index| index * 100 * words.len()).collect();
        let places = real_places_in(400_000.0, &words.repeat(1200), &starts);
        let width = (places[10] - places[0]) / 10.0;
        // Carets are painted at whole pixels.
        let is_even = |(index, place): (usize, &f32)| (place - places[0] - width * index as f32).abs() < 1.5;
        assert!(width > 0.0 && places.iter().enumerate().all(is_even), "{places:?}");
    }
}

/// Letters that are joined or closer together are not as wide as each one alone, however many of them there are without a space.
#[cfg(target_os = "linux")]
#[test]
fn what_follows_many_joined_letters_is_right_behind_them_with_real_fonts() {
    const LETTERS: &[&str] = &[
        "ΑΤ.", // The period can pull the preceding Greek tau closer.
        "مرحبا،كيف،حالك؟أهلا،",
        "λόγος·ΑΥΤΑ·",
        "Հայերեն՝",
        "नमस्ते।",
        "มนุษย์ทั้งหลายเกิดมามีอิสระและเสมอภาคกัน",
        "འགྲོ་བ་མིའི་རིགས་རྒྱུད་ཡོངས་ལ་སྐྱེས་ཙམ་ཉིད་ནས་ཆེ་མཐོངས་དང་།",
        "လူတိုင်းသည်တူညီလွတ်လပ်သောဂုဏ်သိက္ခာဖြင့်လည်းကောင်း၊",
        "👩\u{200d}💻👍🏽🇩🇪",
    ];
    for letters in LETTERS {
        // The second piece begins at the second of these places. All are whole pixels.
        let text = format!("let s = {:x<5000}", letters.repeat(1000 / letters.len()));
        let places = real_places_in(400_000.0, &text, &[4094, 4095, 4096]);
        let [before, start, behind] = places[..] else { panic!("{letters}: a caret is out of view: {places:?}") };
        assert!((start - before - (behind - start)).abs() < 4.0, "{letters}: {places:?}");
    }
}

#[test]
fn closer_spacing_before_a_period_leaves_no_gap_at_the_next_piece() {
    let text = "ΑΤ.".repeat(8) + &"x".repeat(4100);
    let painted = paint(&text, None, 50_000.0);
    let mut columns = painted.iter().filter(|letter| letter.character == 'x').map(|letter| letter.column);
    let start = painted.iter().find(|letter| letter.character == 'Α').unwrap().column;
    // In the test font eight periods after Greek tau save two columns.
    let first = start + 8 * 3 - 2;
    for step in 0..4100 {
        assert_eq!(columns.next(), Some(first + step));
    }
}

#[test]
fn a_single_greek_letter_also_sets_the_start_of_the_next_piece() {
    let end = |prefix: &str| {
        let text = format!("{prefix}{}y", "x".repeat(4999));
        let (glyphs, _) = show_line(&text, &mut Studio::new());
        glyphs.iter().find(|glyph| glyph.character == 'y').unwrap().place.x
    };
    // The test font pulls a period a quarter column closer to a Greek tau. A tab still ends on its stop.
    for (alpha, tau) in [("Α.", "Τ."), ("aΑ.", "aΤ.")] {
        assert!((f32::from(end(alpha) - end(tau)) - COLUMN / 4.0).abs() < 0.5, "{tau}");
    }
    assert_eq!(end("aaaΑ\t"), end("aaaa\t"));
}

/// The letter before a comma can be narrower than before another letter, also if the comma is drawn with another font.
#[cfg(target_os = "linux")]
#[test]
fn letters_beside_plain_characters_go_on_evenly_in_the_next_piece_with_real_fonts() {
    const UNITS: &[&str] = &[
        "{\"όνομα\":\"Γιώργος\",\"πόλη\":\"Αθήνα\",\"τιμή\":12.5},",
        "\"ΑΘΗΝΑ\",\"ΠΑΤΡΑ\",\"ΒΟΛΟΣ\",\"ΣΥΡΟΣ\",",
        "Π.Δ. 12/2020, Φ.Ε.Κ. Α' 5, Τ.Κ. 10431, Α.Φ.Μ. ",
        "t('Αποθήκευση'),t('Ακύρωση'),",
        "Τ,Υ,Ρ,Γ,",
        "Τésté,ΥЖ, aΤΥΡΓΤΥ\t",
        "Η Αθήνα είναι η πρωτεύουσα της Ελλάδας. ",
    ];
    for unit in UNITS {
        let text = unit.repeat(13_000 / unit.len());
        // The second piece begins a little before byte 4,096.
        let carets: Vec<_> = (3900..4200).filter(|place| text.is_char_boundary(*place)).collect();
        let places = real_places_in(400_000.0, &text, &carets);
        assert_eq!(places.len(), carets.len(), "{unit}");
        let steps: Vec<_> = places.windows(2).map(|places| places[1] - places[0]).collect();
        let later = &steps[unit.chars().count()..];
        // Carets are painted at whole pixels.
        assert!(later.iter().zip(&steps).all(|(later, step)| (later - step).abs() < 4.0), "{unit}: {steps:?}");
    }
}

/// The font can draw signs such as `!=` as one, narrower or wider than its characters.
#[cfg(target_os = "linux")]
#[test]
fn every_character_of_code_has_its_own_column_with_the_real_font() {
    let digits = real_places_of("0123456789", &[0, 1, 2, 3, 4, 5, 6]);
    for text in ["a -> b", "a != b", "a => b", "a <= b", "a == b", "a :: b", "a // b", "a |> b", "=== ab", "<!-- b"] {
        assert_eq!(real_places_of(text, &[0, 1, 2, 3, 4, 5, 6]), digits, "{text}");
    }
}

/// A program with the fonts that a user sees.
#[cfg(target_os = "linux")]
fn with_real_fonts() -> HeadlessAppContext {
    let fonts = REAL_FONTS.with(Arc::clone);
    let mut cx = HeadlessAppContext::with_platform(fonts.clone(), Arc::new(()), || Ok(None));
    cx.update(|cx| ui::load_fonts(fonts, cx));
    cx
}

/// GPUI leaves a gap for a sign that it cannot draw, and says nothing.
#[cfg(target_os = "linux")]
#[test]
fn signs_and_emoji_are_drawn_with_real_fonts() {
    const SIGNS: &[&str] = &[
        "❄",
        "☀",
        "❄\u{fe0f}",
        "✔",
        "⚠",
        "✂",
        "♥",
        "⤴",
        "😀",
        "👍🏽",
        "👩\u{200d}💻",
        "🇩🇪",
        "🫨",
        "1\u{fe0f}\u{20e3}",
        "#\u{20e3}",
    ];
    for &sign in SIGNS {
        let (glyphs, ours) = real_glyphs(sign);
        // The other one is the number of the line.
        assert_eq!(glyphs.len(), 2, "{sign}");
        assert!(glyphs.iter().any(|glyph| glyph.character == ours && glyph.colour.is_some()), "{sign}");
    }
}

/// A long line is laid out in pieces.
#[cfg(target_os = "linux")]
#[test]
fn no_piece_ends_inside_an_emoji() {
    for sign in ["👩\u{200d}💻", "🇩🇪"] {
        let (_, ours) = real_glyphs(sign);
        for start in ["", "a", "aaa", "aaaa"] {
            let (glyphs, _) = real_glyphs(&format!("{start}{}", sign.repeat(550)));
            assert_eq!(glyphs.iter().filter(|glyph| glyph.character == ours).count(), 550, "{sign} after {start}");
        }
        // Here the emoji begin in the second piece, and go on in the third.
        let text = "a".repeat(4100) + &sign.repeat(550);
        Screen::open(&format!("|{text}")).press("end").shows(&format!("{text}|"));
    }

    // The prefix puts the first proposed cut inside a flag, so the next piece starts a few bytes earlier.
    let (_, flag) = real_glyphs("🇩🇪");
    let (glyphs, _) = real_glyphs(&format!("é{}", "🇩🇪".repeat(2050)));
    assert_eq!(glyphs.iter().filter(|glyph| glyph.character == flag).count(), 2050);
}

/// The font for signs has no shape for letters.
#[cfg(target_os = "linux")]
#[test]
fn letters_beside_a_keycap_are_drawn() {
    // The fourth one is the number of the line.
    assert_eq!(real_glyphs("m1\u{fe0f}\u{20e3}m").0.len(), 4);
}

/// What is drawn for a text of one line, and the glyph that its first character has in the font for signs.
#[cfg(target_os = "linux")]
fn real_glyphs(text: &str) -> (Vec<Glyph>, char) {
    let mut studio = Studio::with_real_fonts();
    let glyphs = show_line(text, &mut studio).0;
    let window = studio.cx.update(|cx| cx.windows()[0]);
    (glyphs, studio.sign(text, window))
}

/// Shows a text of one line. Returns the signs that are drawn, and where the boxes for the others begin and end.
fn show_line(text: &str, studio: &mut Studio) -> (Vec<Glyph>, Vec<(f32, f32)>) {
    let open = |_: &mut Window, cx: &mut App| cx.new(|cx| Editor::new(document(Buffer::new(text).unwrap()), None, cx));
    let window = studio.cx.open_window(size(px(50_000.0), px(LINE)), open).unwrap().into();
    let glyphs = studio.take_picture(window).glyphs;
    let (quads, scale) =
        studio.cx.update_window(window, |_, window, _| (window.painted_quads(), window.scale_factor())).unwrap();
    // Everything behind the text is as high as the line. GPUI paints a border as four quads.
    let boxes = quads.iter().map(|quad| quad.bounds).filter(|place| place.size.height.as_f32() < LINE * scale);
    let in_the_middle = |place: &Bounds<ScaledPixels>| (place.top() + place.bottom()).as_f32() == LINE * scale;
    let sides = |place: Bounds<ScaledPixels>| (place.left().as_f32() / scale, place.right().as_f32() / scale);
    let mut boxes: Vec<_> = boxes.inspect(|place| assert!(in_the_middle(place), "{place:?}")).map(sides).collect();
    boxes.dedup();
    (glyphs, boxes)
}

/// The font for tests has an emoji that cannot be drawn. Here `?` stands for it.
#[test]
fn an_emoji_that_cannot_be_drawn_is_shown_as_a_box() {
    // The columns where the boxes begin and end. An emoji has two columns.
    let cases: [(&str, &[(i32, i32)]); 5] = [
        ("a?b", &[(1, 3)]),
        ("a??\u{1f600}", &[(1, 3), (3, 5)]),
        ("?\ta?", &[(0, 2), (5, 7)]),
        ("\u{5d0}??b", &[(1, 3), (3, 5)]),
        ("a\u{1f600} b", &[]),
    ];
    for (text, expected) in cases {
        let (_, boxes) = show_line(&text.replace('?', &UNDRAWABLE.to_string()), &mut Studio::new());
        // The number of the line has four columns.
        let column = |place: f32| (place / COLUMN).round() as i32 - 4;
        let mut columns: Vec<_> = boxes.iter().map(|&(start, end)| (column(start), column(end))).collect();
        columns.sort();
        assert_eq!(columns, expected, "{text}");
        let width = |&(start, end): &(f32, f32)| end - start;
        assert!(boxes.iter().all(|place| width(place) < 2.0 * COLUMN - 1.0), "there is a gap between two: {boxes:?}");
    }
}

/// Some systems have a font for emoji that GPUI cannot draw, and our own lacks the newest ones. If no font has a sign, the font for
/// code shows a box, which counts as drawn.
#[cfg(target_os = "linux")]
#[test]
fn a_new_emoji_is_drawn_or_shown_as_a_box() {
    let mut studio = Studio::with_real_fonts();
    for text in ["\u{1fae9}", "\u{1fac6}", "\u{1fabe}", "\u{1fadc}", "\u{1fae9}\u{fe0f}", "\u{1faea}", "\u{10ffff}"] {
        let (glyphs, boxes) = show_line(text, &mut studio);
        // The first one is the number of the line.
        assert_eq!(glyphs.len() - 1 + boxes.len(), 1, "{text}: {boxes:?}");
    }
    let (_, boxes) = show_line("a \t\u{6f22}\u{1f600}e\u{301}\u{200b}", &mut studio);
    assert_eq!(boxes, []);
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
