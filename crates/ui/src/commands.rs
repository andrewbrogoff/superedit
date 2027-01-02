//! The editor's commands for writing code: on whole lines, on the next occurrence of a word, and on larger and larger parts of the code.
//!
//! `keys.rs` says which key calls which. What a command does to the text is in the `text` crate, in `lines.rs`. This file adds what
//! only the editor knows: the language, its tree, and which caret came last.

use crate::document::name_of;
use crate::editor::{Burst, Editor, range_of};
use crate::highlight::Language;
use crate::{keys, typing};
use gpui::{Context, Window};
use std::ops::Range;
use text::{Buffer, Change, CommentSigns, EditError, Point, Selection};

/// Commands on lines.
impl Editor {
    fn on_lines(
        &mut self,
        command: impl FnOnce(&mut Buffer) -> Result<Change, EditError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let change = self.document.edit(|buffer| command(buffer).ok());
        self.finish_single_edit(change, window, cx);
    }

    pub(crate) fn duplicate(&mut self, _: &keys::Duplicate, window: &mut Window, cx: &mut Context<Self>) {
        self.on_lines(Buffer::duplicate, window, cx);
    }

    pub(crate) fn delete_lines(&mut self, _: &keys::DeleteLines, window: &mut Window, cx: &mut Context<Self>) {
        self.on_lines(Buffer::delete_lines, window, cx);
    }

    pub(crate) fn move_lines_up(&mut self, _: &keys::MoveLinesUp, window: &mut Window, cx: &mut Context<Self>) {
        self.on_lines(|buffer| buffer.move_lines(false), window, cx);
    }

    pub(crate) fn move_lines_down(&mut self, _: &keys::MoveLinesDown, window: &mut Window, cx: &mut Context<Self>) {
        self.on_lines(|buffer| buffer.move_lines(true), window, cx);
    }

    pub(crate) fn start_line_below(&mut self, _: &keys::StartLineBelow, window: &mut Window, cx: &mut Context<Self>) {
        let unit = self.indent_unit();
        self.read_code();
        let known = typing::code_in(&self.highlighter);
        let change = self.document.edit(|buffer| {
            buffer.start_line_below(&unit, |buffer, place| typing::line_break(known, buffer, place)).ok()
        });
        self.finish_single_edit(change, window, cx);
    }

    /// In a file whose comments are not known, this does nothing.
    pub(crate) fn comment_lines(&mut self, _: &keys::CommentLines, window: &mut Window, cx: &mut Context<Self>) {
        let signs = match &mut self.highlighter {
            Some(known) => known.comment_signs(&self.document),
            None => WITH_HASH.contains(&self.ending()).then_some(CommentSigns { start: "#", end: "", code: &[] }),
        };
        if let Some(signs) = signs {
            self.on_lines(|buffer| buffer.toggle_comments(signs), window, cx);
        }
    }

    pub(crate) fn enter(&mut self, _: &keys::Enter, window: &mut Window, cx: &mut Context<Self>) {
        let group = self.group(Burst::Typing, cx);
        let unit = self.indent_unit();
        self.read_code();
        let known = typing::code_in(&self.highlighter);
        let change = self.document.edit(|buffer| {
            buffer.insert_line_break(&unit, |buffer, place| typing::line_break(known, buffer, place), group).ok()
        });
        self.finish_edit(change, window, cx);
    }

    /// Indents the chosen lines if anything is selected, and otherwise types one level of indentation.
    pub(crate) fn tab(&mut self, _: &keys::Tab, window: &mut Window, cx: &mut Context<Self>) {
        let unit = self.indent_unit();
        if self.document.selections().iter().any(|one| one.anchor != one.head) {
            self.on_lines(|buffer| buffer.indent_lines(&unit), window, cx);
        } else {
            self.type_text(&unit, window, cx);
        }
    }

    pub(crate) fn unindent(&mut self, _: &keys::Unindent, window: &mut Window, cx: &mut Context<Self>) {
        let unit = self.indent_unit();
        self.on_lines(|buffer| buffer.unindent_lines(&unit), window, cx);
    }

    /// One level of indentation, as the lines around the caret have it, or as is usual for the language.
    pub(crate) fn indent_unit(&self) -> String {
        if self.ending() == "Makefile" {
            return "\t".into(); // `make` takes nothing else.
        }
        let usual = self.highlighter.as_ref().map_or("    ", |known| known.language.usual_indentation());
        self.document.indent_unit(self.line_of(self.lead().head) as usize, usual)
    }

    /// What stands behind the last dot of the file's name, or all of a name without one.
    fn ending(&self) -> &str {
        name_of(self.document.path()).rsplit('.').next().unwrap_or_default()
    }
}

/// Files without colours whose comments begin with `#`: the ending of the name, or all of it.
const WITH_HASH: [&str; 3] = ["Makefile", "Dockerfile", "gitignore"];

/// Selecting.
impl Editor {
    /// Selects the words at the carets. If something is selected already, it adds the next place with the same text.
    pub(crate) fn add_occurrence(&mut self, _: &keys::AddOccurrence, _: &mut Window, cx: &mut Context<Self>) {
        let mut selections = self.document.selections().to_vec();
        let mut lead = self.lead().head;
        if selections.iter().any(|one| one.anchor == one.head) {
            for (selection, word) in selections.iter_mut().zip(self.document.words()) {
                if let Some(word) = word.filter(|_| selection.anchor == selection.head) {
                    *selection = Selection { anchor: word.start, head: word.end };
                }
            }
        } else if let Some(found) = self.document.next_occurrence(self.lead()) {
            lead = found.head;
            selections.push(found);
        }
        self.select(selections);
        // Two carets in one word are one selection now, so this looks for the one that holds the lead.
        self.lead = self.document.selections().partition_point(|one| range_of(one).end < lead);
        self.moved(cx);
    }

    /// Drops the selection that was added last. The one before it is then the last, because they were found from top to bottom.
    pub(crate) fn drop_occurrence(&mut self, _: &keys::DropOccurrence, _: &mut Window, cx: &mut Context<Self>) {
        let mut selections = self.document.selections().to_vec();
        let last = self.lead.min(selections.len() - 1);
        selections.remove(last);
        self.lead = last.checked_sub(1).unwrap_or(usize::MAX); // The last one, see `Editor::lead`.
        self.select(selections); // The only one stays, because an empty list changes nothing.
        self.moved(cx);
    }

    /// Makes each selection reach over the next larger part of the code.
    pub(crate) fn extend_selection(&mut self, _: &keys::ExtendSelection, _: &mut Window, cx: &mut Context<Self>) {
        let before = (self.document.version(), self.document.selections().to_vec());
        let larger = before.1.iter().zip(self.document.words());
        let larger = larger.map(|(selection, word)| self.larger_part(range_of(selection), word));
        let larger = larger.map(|part| Selection { anchor: part.start, head: part.end }).collect();
        self.select(larger);
        if self.extended.last() != Some(&before) {
            self.extended = vec![before.clone()]; // The text or the selections changed in another way since.
        }
        if self.document.selections() != before.1 {
            self.extended.push((before.0, self.document.selections().to_vec()));
        }
        self.selected_in_place(cx);
    }

    /// Goes back over the steps of `extend_selection`, as long as nothing else has changed the text or the selections.
    pub(crate) fn shrink_selection(&mut self, _: &keys::ShrinkSelection, _: &mut Window, cx: &mut Context<Self>) {
        let is_last = |(version, selections): &(u64, Vec<Selection>)| {
            *version == self.document.version() && selections == self.document.selections()
        };
        if self.extended.pop_if(|last| is_last(last)).is_some()
            && let Some((_, selections)) = self.extended.last().cloned()
        {
            self.select(selections);
            self.selected_in_place(cx);
        }
    }

    /// The `word` around a part of the text, then larger and larger parts of the code, and in the end the whole text.
    ///
    /// While the code is being read, the tree is only roughly right. Then, and in plain text, there is the line instead.
    fn larger_part(&self, part: Range<usize>, word: Option<Range<usize>>) -> Range<usize> {
        let is_larger = |other: &Range<usize>| other.start <= part.start && part.end <= other.end && *other != part;
        let known = self.highlighter.as_ref().filter(|known| known.is_read());
        let tree = known.and_then(|known| known.tree.as_ref());
        // Such as a script, and then the page around it.
        let embedded = known.and_then(|known| known.embedded_in(part.clone()).find(|code| is_larger(&code.place)));
        let line = || {
            let start = Point { line: self.line_of(part.start), utf16: 0 };
            let place = |point| self.document.offset(point).expect("the line exists");
            Some(place(start)..place(Point { utf16: u32::MAX, ..start })).filter(is_larger)
        };
        let code = || match tree {
            Some(tree) => {
                let smallest = tree.root_node().named_descendant_for_byte_range(part.start, part.end);
                let parts = std::iter::successors(smallest, |node| node.parent()).map(|node| node.byte_range());
                let inside = embedded.into_iter().flat_map(|code| code.parts_around(&part));
                inside.chain(parts).map(|part| self.without_line_break(part)).find(is_larger)
            }
            None => line(),
        };
        word.filter(is_larger).or_else(code).unwrap_or(0..self.document.len())
    }

    /// Some comments hold the line ending behind them, or only the CR of a CR LF, where no selection can end.
    fn without_line_break(&self, mut part: Range<usize>) -> Range<usize> {
        while !part.is_empty() && matches!(self.document.slice(part.end - 1..part.end).as_deref(), Some("\r" | "\n")) {
            part.end -= 1;
        }
        part
    }
}

impl Language {
    /// How this language writes comments.
    ///
    /// Taking `//` from `///` would leave a `/`, which is never what was meant. In Rust and Zig, `//!` also starts documentation.
    pub(crate) fn comment_signs(self) -> CommentSigns {
        let (start, end, code) = match self {
            Self::Python | Self::Toml | Self::Yaml | Self::Shell => ("#", "", &[][..]),
            Self::Html | Self::Markdown => ("<!--", "-->", &[][..]),
            Self::Css => ("/*", "*/", &[][..]),
            // Plain JSON has no comments, but many of its files are read by tools that allow these.
            Self::JavaScript | Self::TypeScript | Self::Tsx | Self::C | Self::Cpp | Self::Json => {
                ("//", "", &["///"][..])
            }
            Self::Rust | Self::Zig => ("//", "", &["///", "//!"][..]),
        };
        CommentSigns { start, end, code }
    }

    /// One level of indentation in most code of this language.
    fn usual_indentation(self) -> &'static str {
        match self {
            Self::Html | Self::Css | Self::Json | Self::Yaml => "  ",
            _ if self.is_javascript() => "  ",
            _ => "    ",
        }
    }
}
