//! Turning offsets into lines, columns and UTF-16 units: the traps. `edits.rs` compares every offset of random texts.

use text::{Buffer, Point};

#[test]
fn a_column_past_the_end_is_the_end_but_half_an_emoji_is_nothing() {
    let buffer = Buffer::new("a😀b\r\nlast").unwrap();
    let offset = |line, utf16| buffer.offset(Point { line, utf16 });
    assert_eq!([offset(0, 1), offset(0, 2), offset(0, 3)], [Some(1), None, Some(5)]);
    assert_eq!([offset(0, 5), offset(0, u32::MAX), offset(1, 9)], [Some(6), Some(6), Some(12)]);
    assert_eq!(offset(2, 0), None);
    assert_eq!(buffer.utf16_to_offset(2), None);
}

#[test]
fn parts_of_the_text_can_be_read() {
    let buffer = Buffer::new("a😀\nb").unwrap();
    assert_eq!(buffer.slice(1..6).as_deref(), Some("😀\n"));
    assert_eq!(buffer.short_slice(1..6, 2).as_deref(), Some("😀\n"));
    assert_eq!(buffer.short_slice(1..6, 1), None);
    assert_eq!(buffer.short_slice(1..2, 2), None);
    assert_eq!([buffer.slice(1..2), buffer.slice(6..8), buffer.line(2)], [None, None, None]);
}
