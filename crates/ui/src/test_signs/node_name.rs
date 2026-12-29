//! Reads a literal name for the Run button beside a Node test. The fuzzer uses the same reader without opening a window.

use text::Buffer;
use tree_sitter::Node;

/// The names of longer ones are not looked at. No tool would take them.
const LONGEST: usize = 1000;

/// What a text in the code of JavaScript stands for. `None` if it is put together, or has a sign that is written in a rare way.
pub(super) fn plain_text(text: &Buffer, node: Node) -> Option<String> {
    if !["string", "template_string"].contains(&node.kind()) || node.byte_range().len() > LONGEST {
        return None;
    }
    let read = |part: Node| {
        let written = text.slice(part.byte_range())?;
        Some(match (part.kind(), &*written) {
            // JavaScript reads each line ending as this one.
            ("string_fragment", _) => written.replace("\r\n", "\n").replace('\r', "\n"),
            ("escape_sequence", r"\n") => "\n".into(),
            ("escape_sequence", r"\t") => "\t".into(),
            ("escape_sequence", r"\'" | r#"\""# | r"\`" | r"\\") => written[1..].into(),
            _ => return None,
        })
    };
    node.named_children(&mut node.walk()).map(read).collect()
}
