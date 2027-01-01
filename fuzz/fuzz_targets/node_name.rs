//! Tries broken JavaScript literals in the Node test picker and checks the names it can run against JSON.

#![no_main]

use libfuzzer_sys::fuzz_target;
use text::Buffer;
use tree_sitter::Parser;

#[path = "../../crates/ui/src/test_signs/node_name.rs"]
mod node_name;

fuzz_target!(|name: &str| {
    if name.len() > 4096 {
        return;
    }
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_javascript::LANGUAGE.into()).unwrap();
    let mut read = |literal: &str| {
        let tree = parser.parse(literal, None)?;
        let node = tree.root_node().named_child(0)?.named_child(0)?;
        node_name::plain_text(&Buffer::new(literal).unwrap(), node)
    };
    // Raw quotes, escapes and template substitutions can change the shape of the tree.
    for quote in ['\'', '`'] {
        if let Some(text) = read(&format!("{quote}{name}{quote}")) {
            assert!(text.len() <= name.len());
        }
    }
    let literal = serde_json::to_string(name).unwrap();
    if literal.len() <= 1000 && name.chars().all(|c| c >= ' ' || matches!(c, '\n' | '\t')) {
        assert_eq!(read(&literal).as_deref(), Some(name));
    }
    assert_eq!(read(&format!(r#""\u0061{}"#, &literal[1..])), None);
});
