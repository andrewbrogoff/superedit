//! Both Cargo and the program under test can write arbitrary bytes on the same pipe.
#![no_main]

use backend::cargo_tests::read;
use libfuzzer_sys::fuzz_target;

fn check(input: &[u8]) {
    let mut sent = Vec::new();
    let report = read(input, |_| {}, |batch| sent.extend_from_slice(batch)).finish(Some(0));
    assert_eq!(sent, report.results);
}

fuzz_target!(|input: &[u8]| {
    check(input);
    let header = br#"{"reason":"compiler-artifact","package_id":"path+file:///pkg#1.0.0","target":{"kind":["lib"],"name":"pkg"},"profile":{"test":true},"executable":"test"}
{"reason":"build-finished","success":true}
     Running unittests src/lib.rs (test)
running 1 test
"#;
    let mut text = header.to_vec();
    text.extend_from_slice(input);
    text.extend_from_slice(
        b"\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n",
    );
    check(&text);
});
