//! Reads random YAML with its grammar, which ends the program if too many levels are open at once. `is_too_deep` must refuse all such text.
//! Each byte stands for a piece that can begin or end a level, because random letters would never nest so deep.

#![no_main]

#[path = "../../crates/ui/src/yaml_depth.rs"]
mod yaml_depth;
use libfuzzer_sys::fuzz_target;

const PIECES: [&str; 16] =
    ["- ", "? ", "a: ", ": ", "-\n", "a:\n", "\n", "\r", " ", "\t", "é", "[", "{", "\"", "|\n", "&a "];

fuzz_target!(|input: &[u8]| {
    // The high half of a byte says how often its piece comes, such as the blanks of an indentation.
    let pieces = input.iter().map(|byte| PIECES[usize::from(byte % 16)].repeat(1 + usize::from(byte / 16).pow(2)));
    let text: String = pieces.collect();
    if !yaml_depth::is_too_deep(text.bytes()) {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_yaml::LANGUAGE.into()).expect("the grammar fits this version of tree-sitter");
        parser.parse(&text, None);
    }
});
