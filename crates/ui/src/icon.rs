//! The icons: lines that are drawn here, in the code. There are no image files.

use gpui::{App, Bounds, Canvas, PathBuilder, Pixels, Window, canvas, point, prelude::*, px, rgb};

/// The lines of an icon, each with its points. An icon is 16 units wide and high.
pub(crate) type Icon = &'static [&'static [(f32, f32)]];

pub(crate) const FOLDER: Icon =
    // It starts in the middle of a side, because where a line starts and ends there is no proper corner.
    &[&[(2.5, 8.0), (2.5, 3.0), (6.5, 3.0), (8.0, 5.0), (13.5, 5.0), (13.5, 13.0), (2.5, 13.0), (2.5, 8.0)]];
/// Some lines of a menu.
pub(crate) const COMMANDS: Icon =
    &[&[(2.5, 4.0), (13.5, 4.0)], &[(2.5, 8.0), (13.5, 8.0)], &[(2.5, 12.0), (13.5, 12.0)]];
pub(crate) const PLUS: Icon = &[&[(8.0, 3.5), (8.0, 12.5)], &[(3.5, 8.0), (12.5, 8.0)]];
pub(crate) const MINUS: Icon = &[&[(3.5, 8.0), (12.5, 8.0)]];
pub(crate) const PLUS_MINUS: Icon =
    &[&[(8.0, 2.5), (8.0, 9.5)], &[(4.5, 6.0), (11.5, 6.0)], &[(4.5, 13.0), (11.5, 13.0)]];
/// A clock.
pub(crate) const HISTORY: Icon = &[
    &[
        (8.0, 2.5),
        (11.9, 4.1),
        (13.5, 8.0),
        (11.9, 11.9),
        (8.0, 13.5),
        (4.1, 11.9),
        (2.5, 8.0),
        (4.1, 4.1),
        (8.0, 2.5),
        (11.9, 4.1),
    ],
    &[(8.0, 5.0), (8.0, 8.0), (10.5, 9.5)],
];
pub(crate) const WARNING: Icon = &[
    &[(8.0, 13.0), (14.0, 13.0), (8.0, 2.5), (2.0, 13.0), (8.0, 13.0)],
    &[(8.0, 6.5), (8.0, 9.3)],
    &[(8.0, 10.7), (8.0, 11.6)],
];
pub(crate) const BRANCH: Icon =
    &[&[(5.0, 2.5), (5.0, 13.5)], &[(11.0, 2.5), (11.0, 5.5), (5.0, 9.5)], &[(9.0, 4.5), (11.0, 2.5), (13.0, 4.5)]];
/// Around in a circle: it asks the remote again and takes nothing.
#[rustfmt::skip]
pub(crate) const FETCH: Icon = &[
    &[(12.9, 10.0), (11.5, 12.1), (8.0, 13.5), (4.1, 11.9), (2.5, 8.0), (4.1, 4.1), (8.0, 2.5), (11.5, 3.9), (13.0, 6.2)],
    &[(13.4, 2.6), (13.1, 6.4), (9.4, 5.9)],
];
/// An arrow down to a line, and one up from it.
pub(crate) const PULL: Icon =
    &[&[(8.0, 2.5), (8.0, 10.0)], &[(4.5, 6.6), (8.0, 10.1), (11.5, 6.6)], &[(3.5, 13.5), (12.5, 13.5)]];
pub(crate) const PUSH: Icon =
    &[&[(8.0, 10.5), (8.0, 2.5)], &[(4.5, 5.9), (8.0, 2.4), (11.5, 5.9)], &[(3.5, 13.5), (12.5, 13.5)]];
pub(crate) const BACK: Icon = &[&[(3.0, 8.0), (13.0, 8.0)], &[(7.0, 4.0), (3.0, 8.0), (7.0, 12.0)]];
/// An arrow that turns back.
pub(crate) const UNDO: Icon = &[
    &[(3.0, 6.0), (10.0, 6.0), (12.3, 7.1), (13.0, 9.5), (12.3, 11.9), (10.0, 13.0), (6.0, 13.0)],
    &[(6.0, 3.0), (3.0, 6.0), (6.0, 9.0)],
];
/// A triangle with a dot. Without the dot it would mean that something is resumed.
pub(crate) const START: Icon = &[
    &[(3.0, 7.0), (3.0, 2.5), (11.0, 7.0), (3.0, 11.5), (3.0, 7.0)],
    &[(12.0, 11.0), (13.2, 12.2), (12.0, 13.4), (10.8, 12.2), (12.0, 11.0), (13.2, 12.2)],
];
pub(crate) const RUN: Icon = &[&[(5.0, 8.0), (5.0, 3.5), (12.0, 8.0), (5.0, 12.5), (5.0, 8.0)]];
/// A triangle in front of a list, because all tests run.
pub(crate) const TESTS: Icon = &[
    &[(2.0, 8.0), (2.0, 4.0), (8.0, 8.0), (2.0, 12.0), (2.0, 8.0)],
    &[(9.0, 3.5), (14.0, 3.5)],
    &[(11.0, 8.0), (14.0, 8.0)],
    &[(9.0, 12.5), (14.0, 12.5)],
];
/// What became of some tests, as a list.
pub(crate) const RESULTS: Icon = &[
    &[(2.0, 4.5), (3.5, 6.0), (6.5, 2.8)],
    &[(9.0, 4.5), (14.0, 4.5)],
    &[(2.5, 9.5), (6.0, 13.0)],
    &[(6.0, 9.5), (2.5, 13.0)],
    &[(9.0, 11.3), (14.0, 11.3)],
];
pub(crate) const CHECK: Icon = &[&[(3.0, 8.5), (6.5, 12.0), (13.0, 4.5)]];
pub(crate) const CROSS: Icon = &[&[(4.0, 4.0), (12.0, 12.0)], &[(12.0, 4.0), (4.0, 12.0)]];
pub(crate) const STOP: Icon = &[&[(8.0, 3.5), (12.5, 3.5), (12.5, 12.5), (3.5, 12.5), (3.5, 3.5), (8.0, 3.5)]];
/// A bar and a triangle.
pub(crate) const RESUME: Icon =
    &[&[(3.0, 3.0), (3.0, 13.0)], &[(6.0, 8.0), (6.0, 3.0), (13.5, 8.0), (6.0, 13.0), (6.0, 8.0)]];
/// An arrow over a dot, into it and out of it. The dot is a line of the program.
pub(crate) const STEP_OVER: Icon = &[
    &[(2.5, 9.0), (3.0, 6.3), (5.0, 4.3), (8.0, 3.6), (11.0, 4.6), (13.0, 7.5)],
    &[(13.6, 3.8), (13.2, 7.8), (9.4, 6.9)],
    &[(8.0, 11.0), (9.2, 12.2), (8.0, 13.4), (6.8, 12.2), (8.0, 11.0), (9.2, 12.2)],
];
pub(crate) const STEP_INTO: Icon = &[
    &[(8.0, 2.0), (8.0, 9.0)],
    &[(4.8, 5.9), (8.0, 9.1), (11.2, 5.9)],
    &[(8.0, 11.8), (9.2, 13.0), (8.0, 14.2), (6.8, 13.0), (8.0, 11.8), (9.2, 13.0)],
];
pub(crate) const STEP_OUT: Icon = &[
    &[(8.0, 9.0), (8.0, 2.0)],
    &[(4.8, 5.1), (8.0, 1.9), (11.2, 5.1)],
    &[(8.0, 11.8), (9.2, 13.0), (8.0, 14.2), (6.8, 13.0), (8.0, 11.8), (9.2, 13.0)],
];
/// Lines of a program, the second with a breakpoint.
pub(crate) const DEBUG: Icon = &[
    &[(7.0, 3.5), (13.5, 3.5)],
    &[(9.0, 8.0), (13.5, 8.0)],
    &[(7.0, 12.5), (13.5, 12.5)],
    &[(4.0, 6.0), (6.0, 8.0), (4.0, 10.0), (2.0, 8.0), (4.0, 6.0), (6.0, 8.0)],
];
/// What a shell shows when it waits: a sign and the line where the user types.
pub(crate) const TERMINAL: Icon = &[&[(3.0, 4.0), (7.0, 8.0), (3.0, 12.0)], &[(8.5, 12.0), (13.5, 12.0)]];
/// A magnifying glass.
pub(crate) const SEARCH: Icon = &[
    &[
        (7.0, 3.0),
        (9.8, 4.2),
        (11.0, 7.0),
        (9.8, 9.8),
        (7.0, 11.0),
        (4.2, 9.8),
        (3.0, 7.0),
        (4.2, 4.2),
        (7.0, 3.0),
        (9.8, 4.2),
    ],
    &[(10.0, 10.0), (13.5, 13.5)],
];
pub(crate) const ARROW_DOWN: Icon = &[&[(4.0, 6.0), (8.0, 10.0), (12.0, 6.0)]];
pub(crate) const ARROW_UP: Icon = &[&[(4.0, 10.0), (8.0, 6.0), (12.0, 10.0)]];
pub(crate) const ARROW_RIGHT: Icon = &[&[(6.0, 4.0), (10.0, 8.0), (6.0, 12.0)]];

/// The element that shows an icon in one of the colours of the theme.
pub(crate) fn icon(lines: Icon, size: Pixels, colour: u32) -> Canvas<()> {
    let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        let unit = bounds.size.width / 16.0;
        let mut path = PathBuilder::stroke(px(1.3));
        for line in lines {
            let points: Vec<_> = line.iter().map(|(x, y)| bounds.origin + point(unit * *x, unit * *y)).collect();
            path.add_polygon(&points, false);
        }
        window.paint_path(path.build().expect("every line above has at least two points"), rgb(colour));
    };
    canvas(|_, _, _| (), paint).size(size).flex_none()
}
