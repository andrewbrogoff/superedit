//! Prints a line and then panics.
fn fail(number: Option<u8>) -> u8 {
    number.expect("a number")
}

fn main() {
    println!("went on");
    fail(None);
}
