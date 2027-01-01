//! Check the size and place from window.json before asking the system to open a window. X11 can end the program
//! if the window is too large or too far away.

pub(super) const LEAST_WIDTH: f32 = 420.0;
pub(super) const LEAST_HEIGHT: f32 = 240.0;
pub(super) const MOST_SIZE: f32 = 16_000.0;

pub(super) fn valid([x, y, width, height]: [f32; 4]) -> bool {
    (-MOST_SIZE..MOST_SIZE).contains(&x)
        && (-MOST_SIZE..MOST_SIZE).contains(&y)
        && (LEAST_WIDTH..MOST_SIZE).contains(&width)
        && (LEAST_HEIGHT..MOST_SIZE).contains(&height)
}
