//! The icons: lines that are drawn here, in the code. There are no image files.

use gpui::{App, Bounds, Canvas, PathBuilder, Pixels, Window, canvas, point, prelude::*, px, rgb};

/// The lines of an icon, each with its points. An icon is 16 units wide and high.
pub(crate) type Icon = &'static [&'static [(f32, f32)]];

pub(crate) const FOLDER: Icon =
    // It starts in the middle of a side, because where a line starts and ends there is no proper corner.
    &[&[(2.5, 8.0), (2.5, 3.0), (6.5, 3.0), (8.0, 5.0), (13.5, 5.0), (13.5, 13.0), (2.5, 13.0), (2.5, 8.0)]];
pub(crate) const PLUS: Icon = &[&[(8.0, 3.5), (8.0, 12.5)], &[(3.5, 8.0), (12.5, 8.0)]];
pub(crate) const MINUS: Icon = &[&[(3.5, 8.0), (12.5, 8.0)]];
pub(crate) const PLUS_MINUS: Icon =
    &[&[(8.0, 2.5), (8.0, 9.5)], &[(4.5, 6.0), (11.5, 6.0)], &[(4.5, 13.0), (11.5, 13.0)]];
pub(crate) const WARNING: Icon = &[
    &[(8.0, 13.0), (14.0, 13.0), (8.0, 2.5), (2.0, 13.0), (8.0, 13.0)],
    &[(8.0, 6.5), (8.0, 9.3)],
    &[(8.0, 10.7), (8.0, 11.6)],
];
pub(crate) const BRANCH: Icon =
    &[&[(5.0, 2.5), (5.0, 13.5)], &[(11.0, 2.5), (11.0, 5.5), (5.0, 9.5)], &[(9.0, 4.5), (11.0, 2.5), (13.0, 4.5)]];
pub(crate) const BACK: Icon = &[&[(3.0, 8.0), (13.0, 8.0)], &[(7.0, 4.0), (3.0, 8.0), (7.0, 12.0)]];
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
