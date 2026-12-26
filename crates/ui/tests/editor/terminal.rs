//! The colours and the font of the terminal.

use crate::picture::{all_themes, contrast};
use gpui::{TestAppContext, rgb};
use proptest::prelude::*;
use std::collections::HashSet;
use ui::{
    CellColour::{self, Default, Exact, Numbered},
    cell_colours, terminal_colours,
};
#[cfg(target_os = "linux")]
use {
    crate::picture::REAL_FONTS,
    gpui::{Font, HeadlessAppContext, TextRun, WindowTextSystem, px},
    std::sync::Arc,
};

/// Calls this for each theme, dark and light, with a function that draws a cell with these letters on this background.
fn in_all_themes(check: impl Fn(&dyn Fn(CellColour, CellColour, bool, bool) -> (u32, u32))) {
    let cx = TestAppContext::single();
    for choice in all_themes() {
        println!("{choice:?}");
        cx.update(|cx| {
            ui::choose(choice, cx);
            check(&|letters, behind, dim, reverse| cell_colours(letters, behind, dim, reverse, false, cx));
        });
    }
}

fn contrast_of((letters, behind): (u32, u32)) -> f32 {
    contrast(rgb(letters), rgb(behind))
}

/// The colours that a theme chooses.
fn of_the_theme() -> impl Iterator<Item = CellColour> {
    (0..16).map(Numbered).chain([Default])
}

/// Bars such as those of htop and tmux have one of the 16 colours on another one.
#[test]
fn letters_are_easy_to_read_in_each_colour_of_the_theme_on_each_other() {
    in_all_themes(|draw| {
        for letters in of_the_theme() {
            for behind in of_the_theme() {
                for (dim, reverse) in [(false, false), (false, true), (true, false), (true, true)] {
                    let contrast = contrast_of(draw(letters, behind, dim, reverse));
                    assert!(contrast >= 4.5, "{contrast} for {letters:?} on {behind:?}, dim {dim}, reverse {reverse}");
                }
            }
        }
    });
}

#[test]
fn a_program_gets_the_colour_that_it_names() {
    in_all_themes(|draw| {
        let colours = [0, 1, 2, 3, 4, 5, 6, 7].map(|number| draw(Numbered(number), Default, false, false));
        let bytes = colours.map(|(letters, _)| letters.to_be_bytes());
        let [_, red, green, yellow, blue, magenta, cyan, white] = bytes;
        assert!(red[1] > red[2].max(red[3]) && red[2] < yellow[2], "{red:?} {yellow:?}");
        assert!(green[2] > green[1].max(green[3]), "{green:?}");
        assert!(yellow[3] < yellow[1].min(yellow[2]), "{yellow:?}");
        assert!(blue[3] > blue[1].max(blue[2]), "{blue:?}");
        assert!(magenta[2] < magenta[1].min(magenta[3]), "{magenta:?}");
        assert!(cyan[1] < cyan[2].min(cyan[3]), "{cyan:?}");
        assert_eq!(white, draw(Default, Default, false, false).0.to_be_bytes());
        for (number, colour) in (8..).zip(colours) {
            let bright = draw(Numbered(number), Default, false, false);
            // Shells suggest the rest of a command in 8, which must not stand out.
            assert_eq!(contrast_of(bright) > contrast_of(colour), number != 8, "{number}");
        }
        let all: HashSet<_> = (0..16).map(|number| draw(Numbered(number), Default, false, false)).collect();
        assert_eq!(all.len(), 16);
    });
}

/// `ls` shows a broken link in red on black, and the library `curses` makes the whole screen black.
#[test]
fn colours_stay_on_a_black_background() {
    in_all_themes(|draw| {
        for letters in of_the_theme() {
            assert_eq!(
                draw(letters, Numbered(0), false, false).0,
                draw(letters, Default, false, false).0,
                "{letters:?}"
            );
        }
    });
}

/// A prompt puts an arrow in the colour of one part on the background of the next. Then the two must be the same.
#[test]
fn a_shape_has_the_colour_of_the_background_beside_it() {
    let cx = TestAppContext::single();
    for choice in all_themes() {
        cx.update(|cx| {
            ui::choose(choice, cx);
            for one in of_the_theme() {
                for other in (0..16).map(Numbered) {
                    let shape = cell_colours(other, one, false, false, true, cx).0;
                    assert_eq!(shape, cell_colours(Default, other, false, false, false, cx).1, "{other:?} on {one:?}");
                }
            }
        });
    }
}

/// A theme does not know these backgrounds, so its own letters may not fit. In the middle between dark and light, nothing fits quite.
#[test]
fn letters_of_the_theme_can_be_read_on_every_other_background() {
    in_all_themes(|draw| {
        for behind in 16..=255 {
            for letters in of_the_theme() {
                let contrast = contrast_of(draw(letters, Numbered(behind), false, false));
                assert!(contrast >= 3.9, "{contrast} for {letters:?} on {behind}");
            }
        }
        // `git diff` can do this: the background of the theme becomes the letters.
        for behind in (16..=255).map(Numbered).chain([Exact(0xffffff), Exact(0x000000)]) {
            let contrast = contrast_of(draw(behind, Default, false, true));
            assert!(contrast >= 3.9, "{contrast} on {behind:?}");
        }
        // The other way around it is the program's colour that gives way.
        assert!(contrast_of(draw(Exact(0x808080), Numbered(4), false, false)) >= 4.5);
        assert!(contrast_of(draw(Numbered(4), Exact(0x808080), false, true)) >= 3.9);
    });
}

/// As xterm has them.
#[test]
fn the_colours_from_16_on_are_the_usual_ones() {
    let usual = [
        (16, 0x000000),
        (17, 0x00005f),
        (21, 0x0000ff),
        (22, 0x005f00),
        (52, 0x5f0000),
        (67, 0x5f87af),
        (196, 0xff0000),
        (231, 0xffffff),
        (232, 0x080808),
        (244, 0x808080),
        (255, 0xeeeeee),
    ];
    in_all_themes(|draw| {
        for (number, colour) in usual {
            assert_eq!(draw(Numbered(number), Exact(0x123456), false, false), (colour, 0x123456), "{number}");
        }
    });
}

/// Some look at the background first, and then choose their own colours for dark or light.
#[test]
fn programs_that_ask_hear_the_colours_that_are_drawn() {
    let cx = TestAppContext::single();
    for choice in all_themes() {
        cx.update(|cx| {
            ui::choose(choice, cx);
            let colours = terminal_colours(cx);
            for number in 0..=255 {
                let drawn = cell_colours(Numbered(number), Default, false, false, false, cx).0;
                assert_eq!(colours[usize::from(number)], drawn, "{number}");
            }
            let [text, background, cursor] = colours[256..] else { panic!() };
            assert_eq!((text, background), cell_colours(Default, Default, false, false, false, cx));
            assert!(contrast_of((cursor, background)) > contrast_of((text, background)));
        });
    }
}

#[test]
fn dim_letters_are_fainter() {
    in_all_themes(|draw| {
        for letters in of_the_theme() {
            let [normal, dim] = [false, true].map(|dim| contrast_of(draw(letters, Default, dim, false)));
            assert!(dim < normal, "{letters:?}");
        }
        assert_eq!(draw(Exact(0xffffff), Exact(0x000000), true, false), (0xafafaf, 0x000000));
        assert_eq!(draw(Exact(0x000000), Exact(0xffffff), true, true), (0xafafaf, 0x000000));
        assert_eq!(draw(Exact(0x102030), Exact(0x102030), true, false), (0x102030, 0x102030));
    });
}

/// A colour that is the same in every theme.
fn exact() -> impl Strategy<Value = CellColour> {
    prop_oneof![(0..=0xffffff_u32).prop_map(Exact), (16..=255_u8).prop_map(Numbered)]
}

proptest! {
    /// A pair that can be read stays as it is. The background always does.
    #[test]
    fn only_letters_that_are_hard_to_read_change(behind in prop_oneof![(0..16_u8).prop_map(Numbered), exact()]) {
        in_all_themes(|draw| {
            for letters in of_the_theme() {
                let drawn = draw(letters, behind, false, false);
                let wanted = (draw(letters, Default, false, false).0, drawn.1);
                if behind != Numbered(0) {
                    assert_eq!(drawn.1, draw(behind, Default, false, false).0);
                }
                assert_eq!(drawn == wanted, contrast_of(wanted) >= 4.5, "{letters:?} on {behind:?}");
            }
        });
    }

    /// Also if they are hard to read. Otherwise a picture made of such cells would get spots.
    #[test]
    fn a_program_that_says_exactly_what_it_wants_gets_that(letters in exact(), behind in exact()) {
        in_all_themes(|draw| {
            let value = |wanted| if let Exact(colour) = wanted { colour } else { draw(wanted, Exact(0), false, false).0 };
            let wanted = (value(letters), value(behind));
            assert_eq!(draw(letters, behind, false, false), wanted);
            assert_eq!(draw(letters, behind, false, true), (wanted.1, wanted.0));
            assert_eq!(draw(letters, Default, false, false).0, wanted.0);
        });
    }
}

/// The columns of a terminal have one width. In bold, too, the font could draw signs such as `!=` as one.
#[cfg(target_os = "linux")]
#[test]
fn bold_letters_are_as_wide_as_others() {
    let fonts = REAL_FONTS.with(Arc::clone);
    let mut cx = HeadlessAppContext::with_platform(fonts.clone(), Arc::new(()), || Ok(None));
    cx.update(|cx| {
        ui::load_fonts(fonts, cx);
        let fonts = WindowTextSystem::new(cx.text_system().clone());
        let glyphs = |text: &'static str, font: Font| {
            let run = TextRun { len: text.len(), font, ..std::default::Default::default() };
            let line = fonts.layout_line(text, px(13.0), &[run], None);
            let [run] = &line.runs[..] else { panic!("one font is enough for {text}") };
            let places: Vec<_> = run.glyphs.iter().map(|glyph| glyph.position.x).collect();
            (run.font_id, places, line.width)
        };
        let digits = glyphs("012345", ui::code_font());
        for text in ["012345", "a -> b", "a != b", "a => b", "a == b", "=== ab", "<!-- b", "│├─╮█é"] {
            let bold = glyphs(text, ui::code_font().bold());
            assert_ne!(bold.0, digits.0, "there is no bold font");
            assert_eq!(bold.1, digits.1, "{text}");
            assert!((bold.2 - digits.2).abs() < px(0.001), "{text}");
        }
    });
}
