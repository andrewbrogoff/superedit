//! Has names inside of others, behind a reference and in a tuple, and a list of more elements than are shown.
struct Shop {
    pair: (i32, i32),
    items: [i32; 200],
}

impl Shop {
    fn sum(&self) -> i32 {
        let first = self.items[0];
        std::hint::black_box(first + self.pair.0)
    }
}

fn main() {
    let shop = Shop { pair: (4, 5), items: [7; 200] };
    println!("{}", shop.sum());
}
