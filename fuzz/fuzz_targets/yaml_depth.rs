//! Reads random YAML with its grammar, which ends the program if too many levels are open at once. `is_too_deep` must refuse all such text.
//! Each byte stands for a piece that can begin or end a level, because random letters would never nest so deep.

#![no_main]

#[path = "../../crates/ui/src/yaml_depth.rs"]
mod yaml_depth;
use libfuzzer_sys::fuzz_target;

const PIECES: [&str; 16] =
    ["- ", "? ", "a: ", ": ", "-\n", "a:\n", "\n", "\r", " ", "\t", "é", "#", "{", "\"", "|\n", "&a "];

fuzz_target!(|input: &[u8]| {
    let Some((kind, input)) = input.split_first() else { return };
    let mut text = String::new();
    for (line, part) in input.chunks(input.len() / 4 + 1).enumerate() {
        // The high half of a byte says how often its piece comes, such as the blanks of an indentation.
        text.extend(part.iter().map(|byte| PIECES[usize::from(byte % 16)].repeat(1 + usize::from(byte / 16).pow(2))));
        // In every other text, each part is followed by a deep line behind the one before. By chance, they would hardly ever come together.
        if kind % 2 == 1 {
            // The grammar counts columns in 16 bits. So lines that go back by more than that can look to it as if they went on.
            let further = if kind % 4 == 3 { (1 << 16) * (3 - line) } else { 0 };
            text += &format!("\n{}{}\n", " ".repeat(200 * line + further), "- ".repeat(90));
        }
    }
    if !yaml_depth::is_too_deep(text.bytes()) {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_yaml::LANGUAGE.into()).expect("the grammar fits this version of tree-sitter");
        parser.parse(&text, None);
    }
});
