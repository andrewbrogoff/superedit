//! Try saved window positions and sizes, varying each field alone too so that a bad coordinate cannot hide a bad size.
#![no_main]

#[path = "../../crates/ui/src/place/bounds.rs"]
mod bounds;
use bounds::{LEAST_HEIGHT, LEAST_WIDTH, MOST_SIZE};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: [f32; 4]| {
    let least = [-MOST_SIZE, -MOST_SIZE, LEAST_WIDTH, LEAST_HEIGHT];
    let expected = input.iter().zip(least).all(|(&value, low)| low <= value && value < MOST_SIZE);
    assert_eq!(bounds::valid(input), expected);

    for (index, low) in least.into_iter().enumerate() {
        let mut window = least;
        for value in [
            input[index],
            low.next_down(),
            low,
            low.next_up(),
            MOST_SIZE.next_down(),
            MOST_SIZE,
            MOST_SIZE.next_up(),
            f32::MIN,
            f32::MAX,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NAN,
        ] {
            window[index] = value;
            assert_eq!(bounds::valid(window), low <= value && value < MOST_SIZE, "{window:?}");
        }
    }
});
