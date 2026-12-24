//! The program of `story` in real.rs, which stops at the call, steps through `add` and reads its variables.
fn add(a: i32, b: i32) -> i32 {
    let first = a + b;
    // A comment cannot hold a breakpoint.
    let second = first + 1;
    std::hint::black_box(second)
}

fn main() {
    let total = add(40, 2);
    println!("{} {total}", std::env::args().nth(1).unwrap());
    std::process::exit(3);
}
