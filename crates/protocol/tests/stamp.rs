//! Stamps are compared across restarts and releases, so they must match the published method, not just themselves.

use protocol::Stamp;

#[test]
fn matches_the_published_fnv_1a_values() {
    // From the test list of the method's authors: http://www.isthe.com/chongo/tech/comp/fnv/
    for (content, expected) in
        [("", 0xcbf2_9ce4_8422_2325_u64), ("a", 0xaf63_dc4c_8601_ec8c), ("foobar", 0x8594_4171_f739_67e8)]
    {
        let stamp = Stamp::of(content.as_bytes());
        assert_eq!(serde_json::to_string(&stamp).unwrap(), expected.to_string(), "stamp of {content:?}");
        assert_eq!(format!("{stamp:016x}"), format!("{expected:016x}"));
    }
}
