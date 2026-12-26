//! What must hold for any output, however it is cut into pieces. The tests and the fuzzer share this.

use text::Printed;

/// Whoever shows the text does not look after each piece.
fn follow(shown: &mut String, printed: &mut Printed) {
    for edit in printed.take_edits().into_iter().rev() {
        shown.replace_range(edit.range, &edit.insert);
    }
    assert!(shown == printed.text(), "the edits lead to another text");
}

/// Prints some pieces, each as many times in a row as it says.
pub fn check<'a>(pieces: impl IntoIterator<Item = (usize, &'a str)>) {
    let (mut printed, mut whole, mut shown) = (Printed::default(), String::new(), String::new());
    for (index, (times, piece)) in pieces.into_iter().enumerate() {
        let piece = piece.repeat(times);
        printed.add(&piece);
        whole += &piece;
        assert!(printed.text().len() <= 1 << 20);
        if index % 3 != 1 {
            follow(&mut shown, &mut printed);
        }
    }
    follow(&mut shown, &mut printed);
    assert!(shown.chars().all(|sign| !sign.is_control() || sign == '\n' || sign == '\t'));
    if whole.len() < 1 << 20 {
        let mut at_once = Printed::default();
        at_once.add(&whole);
        assert!(at_once.text() == shown, "{whole:?} printed at once is another text");
    }
}
