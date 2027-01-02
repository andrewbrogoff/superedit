//! The commands for writing code, on the keys of each system. The rules for whole lines are tested in the `text` crate.

use crate::screen::{LINE, Screen};
use gpui::{Modifiers, OperatingSystem, px, size};
use proptest::prelude::*;
use text::Buffer;
use ui::Language;

fn open(marked: &str, language: Language) -> Screen {
    Screen::with(marked, Some(language), size(px(800.0), px(10.0 * LINE)))
}

/// Presses a key, and then undoes what it did.
#[track_caller]
fn check(language: Option<Language>, key: &str, before: &str, after: &str) {
    let mut screen = Screen::with(before, language, size(px(800.0), px(10.0 * LINE)));
    let text = screen.text();
    screen.press(key);
    assert_eq!(screen.marked(), after, "{key} in {language:?}");
    if screen.text() != text {
        assert_eq!(screen.press("ctrl-z").marked(), before, "undoing {key} in {language:?}");
    }
}

#[test]
fn each_command_is_on_the_key_that_each_system_uses() {
    let rust = Some(Language::Rust);
    let cases = [
        ("ctrl-d", "cmd-d", "a|\nb\nc", "a\na|\nb\nc"),
        ("ctrl-y", "cmd-backspace", "a|\nb\nc", "|b\nc"),
        ("alt-shift-down", "alt-shift-down", "a|\nb\nc", "b\na|\nc"),
        ("alt-shift-up", "alt-shift-up", "a\nb|\nc", "b|\na\nc"),
        ("ctrl-/", "cmd-/", "  a|\nb", "  // a\nb|"),
        ("shift-enter", "shift-enter", "  a|b\nc", "  ab\n  |\nc"),
        ("enter", "enter", "  a|b\nc", "  a\n  |b\nc"),
        ("tab", "tab", "[a\nb|", "    [a\n    b|"),
        ("shift-tab", "shift-tab", "    a|", "a|"),
        ("alt-j", "ctrl-g", "a [b| b", "a [b| [b|"),
        ("alt-j alt-shift-j", "ctrl-g ctrl-shift-g", "a [b| b", "a [b| b"),
        ("ctrl-w", "alt-up", "ab|c d", "[abc| d"),
        ("ctrl-w ctrl-shift-w", "alt-up alt-down", "ab|c d", "ab|c d"),
    ];
    for (others, mac, before, after) in cases {
        for (os, keys) in
            [(OperatingSystem::Linux, others), (OperatingSystem::Windows, others), (OperatingSystem::Mac, mac)]
        {
            let mut screen = Screen::on(os, before, rust, size(px(800.0), px(200.0)));
            screen.press(keys);
            assert_eq!(screen.marked(), after, "{keys} on {os:?}");
        }
    }
}

#[test]
fn each_language_has_its_own_comments() {
    use Language::*;
    for (language, signs) in [
        (Python, "# "),
        (JavaScript, "// "),
        (TypeScript, "// "),
        (Tsx, "// "),
        (Rust, "// "),
        (C, "// "),
        (Cpp, "// "),
        (Zig, "// "),
    ] {
        check(Some(language), "ctrl-/", "a|", &format!("{signs}a|"));
    }
    for language in [Rust, Zig, C, Cpp, JavaScript, TypeScript, Tsx] {
        check(Some(language), "ctrl-/", "/// a|", "// /// a|");
    }
    for language in [Rust, Zig] {
        check(Some(language), "ctrl-/", "//! a|", "// //! a|");
    }
    check(Some(JavaScript), "ctrl-/", "//!ready && go();|", "!ready && go();|");
    check(Some(Html), "ctrl-/", "<p>|</p>", "<!-- <p>|</p> -->");
    check(Some(Css), "ctrl-/", "a |{ b: c }", "/* a |{ b: c } */");
    check(None, "ctrl-/", "a|", "a|");
}

#[test]
fn script_and_style_in_html_have_the_comments_of_their_own_language() {
    let page = "<script>\n  a();\n</script>\n<style>\n  b { }\n</style>\n<p>";
    let changed = |line: &str, commented: &str| {
        let selected = page.replace(line, &format!("[{line}|"));
        check(Some(Language::Html), "ctrl-/", &selected, &page.replace(line, commented));
    };
    changed("  a();", "[  // a();|");
    changed("  b { }", "[  /* b { } */|");
    changed("<p>", "<!-- [<p> -->|");
    // A script can hold something else.
    for (kind, commented) in [("application/json", "// [a|"), ("text/template", "<!-- [a -->|")] {
        let page = |line: &str| format!("<script type=\"{kind}\">\n{line}\n</script>\n<p>");
        check(Some(Language::Html), "ctrl-/", &page("[a|"), &page(commented));
    }
}

/// The lines with the signs around a block are Markdown, and so is a block whose opening signs are chosen too.
#[test]
fn a_block_of_markdown_has_the_comments_of_its_own_language() {
    let check = |before: &str, after: &str| check(Some(Language::Markdown), "ctrl-/", before, after);
    check("```js\n[a();|\n```\n", "```js\n// [a();|\n```\n");
    check("a\n\n~~~ python\nb()\n[a()|\n\n~~~", "a\n\n~~~ python\nb()\n# [a()|\n\n~~~");
    check("```css\n[a {}|\n```", "```css\n/* [a {} */|\n```");
    check("- ```js\n  [a();|\n  ```\n", "- ```js\n  // [a();|\n  ```\n");
    check("```js\n[a();|", "```js\n// [a();|");
    for name in ["", "klingon", "html"] {
        check(&format!("```{name}\n[a|\n```"), &format!("```{name}\n<!-- [a -->|\n```"));
    }
    check("> ```js\n[> a();|\n> ```", "> ```js\n<!-- [> a(); -->|\n> ```");
    for blank in ["", "\n"] {
        // Without its closing signs, a block would go on below them.
        check(&format!("```js\na();\n{blank}[```|"), &format!("```js\na();\n{blank}[```|"));
        check(&format!("```js\n[a();\n{blank}```|"), &format!("```js\n[a();\n{blank}```|"));
    }
    check("[```js\na();|\n```", "<!-- [```js -->\n<!-- a(); -->|\n```");
    check("[```js\na();\n```|", "<!-- [```js -->\n<!-- a(); -->\n<!-- ``` -->|");
    check("- ~~~\n  ~~~|\n", "- ~~~\n  ~~~|\n");
    check("```js\na();\n```\n[b|", "```js\na();\n```\n<!-- [b -->|");
    // All signs go into one column, and the lower block ends where a line begins before its own.
    let mut screen = open("```js\nrun();\n```\n- ```js\n  run();\n  ```\n", Language::Markdown);
    let text = screen.press("down shift-end alt-j").text();
    assert_eq!(screen.press("ctrl-/").text(), text);
}

/// It ends the script or style, also inside a comment of the page, which would then be cut in two.
#[test]
fn an_end_tag_alone_never_gets_the_comment_of_the_page() {
    check(Some(Language::Html), "ctrl-/", "<style>\nb {}\n</style>|\n<p>", "<style>\nb {}\n</style>|\n<p>");
    let page = "<script>\na();\n[</script>|\n<p>";
    let mut screen = open(page, Language::Html);
    screen.press("ctrl-/").shows("<script>\na();\n// [</script>|\n<p>").press("ctrl-/").shows(page);
}

/// Its end sign would also end the comment around it.
#[test]
fn a_line_inside_a_longer_comment_is_left_alone_if_comments_have_an_end() {
    check(Some(Language::Css), "ctrl-/", "/* a\nb|\nc */", "/* a\nb|\nc */");
    check(Some(Language::Html), "ctrl-/", "<!-- a\nb|\nc -->", "<!-- a\nb|\nc -->");
    check(Some(Language::Css), "ctrl-/", "/* a| */", "a|");
    // Also if only the last of the lines is inside, or the last of the carets.
    check(Some(Language::Css), "ctrl-/", "[a\n/* b\nc|\n*/", "[a\n/* b\nc|\n*/");
    check(Some(Language::Css), "ctrl-/", "a|\n/* b\nc|\n*/", "a|\n/* b\nc|\n*/");
    check(Some(Language::Html), "ctrl-/", "<p>|\n<!-- a\nb|\n-->", "<p>|\n<!-- a\nb|\n-->");
    check(Some(Language::Css), "ctrl-/", "/*/images\na {}|\nb {}\n*/", "/*/images\na {}|\nb {}\n*/");
    // The first sign is in a string, so the comment is only opened in the second line.
    let after_string = "a { b: \"/*\" }\n/*/c\nd {}|\ne {}\n*/";
    check(Some(Language::Css), "ctrl-/", after_string, after_string);
    // Also if its end is not typed yet, or if there is nothing but a special blank in the line.
    check(Some(Language::Css), "ctrl-/", "/* a\nb {}|\nc {}", "/* a\nb {}|\nc {}");
    check(Some(Language::Html), "ctrl-/", "<!-- a\n<p>|\n<b>", "<!-- a\n<p>|\n<b>");
    check(Some(Language::Html), "ctrl-/", "<!-- a\n\u{a0}|\n-->", "<!-- a\n\u{a0}|\n-->");
    check(Some(Language::Css), "ctrl-/", "/* a */ b {}\n[c {}|", "/* a */ b {}\n/* [c {} */|");
}

#[test]
fn a_comment_in_a_style_of_a_page_counts_too() {
    let check = |before: &str, after: &str| check(Some(Language::Html), "ctrl-/", before, after);
    check("<style>\n/* a\nb|\n*/\n</style>", "<style>\n/* a\nb|\n*/\n</style>");
    check("<style>\n/* a */\n[b {}|\n</style>", "<style>\n/* a */\n/* [b {} */|\n</style>");
    check("<style></style>\n<style>\n/* a\nb|\n*/</style>", "<style></style>\n<style>\n/* a\nb|\n*/</style>");
    check("<style>\n[b {}|\n/* a */\n</style>", "<style>\n/* [b {} */|\n/* a */\n</style>");
    // The second comment, and one that is deeper in the page than the one before it.
    let two = "<div><!-- a --></div>\n<style>\na {}\n/* b */\nc {}\n/* d\ne|\n*/\n</style>";
    check(two, two);
    check("<p><!-- a --></p>\n<!-- b\nc|\n-->", "<p><!-- a --></p>\n<!-- b\nc|\n-->");
    // The end tag is not typed yet.
    check("<STYLE>\n[b {}|", "<STYLE>\n/* [b {} */|");
    check("<script>\n[b()|", "<script>\n// [b()|");
    // The end sign would be outside of the style.
    check("<style>\nb {}|</style>", "<style>\nb {}|</style>");
}

/// The lines of a style sheet, some with signs where they start or end no comment.
const RULES: &[&str] =
    &["a {}", "/* b */", "/*", "*/", "/*/", "c { d: \"/*\" }", "e { f: \"*/\" }", "/* /*/", "g {} /* h", "i */ j {}"];

/// For each line whether it starts in a comment, as a browser reads it: a text ends with its line at the latest. The colours cannot say
/// it, because in broken code they are a guess.
fn starts_in_comment(text: &str) -> Vec<bool> {
    let mut is_open = false;
    let line_starts = text.lines().map(|line| {
        let starts = is_open || line.starts_with("/*");
        let mut rest = line;
        loop {
            let end = if is_open { rest.find("*/") } else { rest.find("/*").into_iter().chain(rest.find('"')).min() };
            let Some(end) = end else { return starts };
            if rest[end..].starts_with('"') {
                rest = rest[end + 1..].split_once('"').map_or("", |(_, behind)| behind);
            } else {
                (is_open, rest) = (!is_open, &rest[end + 2..]);
            }
        }
    });
    line_starts.collect()
}

proptest! {
    /// Otherwise a rule could come into force, or stop, without the user seeing it.
    #[test]
    fn no_other_line_becomes_a_comment_or_code(rules in prop::collection::vec(prop::sample::select(RULES), 1..8)) {
        let mut screen = open(&[&rules.join("\n"), "\na {}|\nz {}"].concat(), Language::Css);
        let mut before = starts_in_comment(&screen.text());
        let mut after = starts_in_comment(&screen.press("ctrl-/").text());
        // The line of the caret is the only one that may change.
        (before[rules.len()], after[rules.len()]) = (false, false);
        prop_assert_eq!(after, before, "{}", screen.text());
    }
}

/// Such as the kinds of files that a page takes, or a comment in another style.
#[test]
fn what_looks_like_a_comment_before_a_style_does_not_matter_in_it() {
    for before in ["<input accept=\"image/*\">", "<style>\n/* a\n</style>"] {
        let page = format!("{before}\n<style>\n[b {{}}|\n</style>");
        check(Some(Language::Html), "ctrl-/", &page, &page.replace("[b {}|", "/* [b {} */|"));
    }
}

/// Then it is a part of the page like any other.
#[test]
fn a_whole_script_or_style_gets_the_comments_of_the_page() {
    for page in [
        "[<script>\n  a();\n</script>|\n<p>",
        "<p>\n[<style>\n  /* a\n  b */\n</style>\n<script>\na();\n</script>|",
        "[<p><script\n  defer>\na();\n</script>|",
        "[<script>\na();|",
    ] {
        let mut screen = open(page, Language::Html);
        let count = page.split(['[', '|']).nth(1).unwrap().lines().count();
        screen.press("ctrl-/");
        assert_eq!(screen.text().matches("<!-- ").count(), count, "{}", screen.text());
        assert!(!screen.text().contains("//"), "{}", screen.text());
        screen.press("ctrl-/");
        assert_eq!(screen.text(), page.replace(['[', '|'], ""));
    }
}

/// There is no sign that is right for all of them.
#[test]
fn lines_with_different_comments_are_left_alone() {
    for page in [
        "<script>\n[a();\n</script>\n<p>|",
        "<script>\na();|\n</script>\n<p>|",
        "<p>|\n<script>\na();|\n</script>",
        "<script>\na();|\n</script><style>\nb {}|\n</style>",
    ] {
        check(Some(Language::Html), "ctrl-/", page, page);
    }
}

/// The document is read again on another thread, but this key does not wait for that.
#[test]
fn comments_are_right_while_the_code_is_being_read() {
    let mut screen = open("|\na { }\n*/", Language::Css);
    screen.at_once(|screen, now| {
        for key in ["/", "*", "down", "ctrl-/"] {
            now.key(screen, key);
        }
    });
    screen.shows("/*\na |{ }\n*/");

    let mut screen = open("/*|\na { }\nb", Language::Css);
    screen.at_once(|screen, now| {
        for key in ["backspace", "backspace", "down", "ctrl-/"] {
            now.key(screen, key);
        }
    });
    screen.shows("\n/* a { } */\n|b");

    // It becomes a style only now.
    let mut screen = open("<|tyle>\na { }\n</style>", Language::Html);
    screen.at_once(|screen, now| {
        for key in ["s", "down", "ctrl-/"] {
            now.key(screen, key);
        }
    });
    screen.shows("<style>\n/* a { } */\n</|style>");
}

#[test]
fn the_same_key_again_comments_the_next_line() {
    let mut screen = open("a();|\nb();\nc();", Language::Rust);
    screen.press("ctrl-/ ctrl-/").shows("// a();\n// b();\nc();|");
    screen.press("ctrl-z").shows("// a();\nb();|\nc();").press("ctrl-z").shows("a();|\nb();\nc();");
}

#[test]
fn a_selection_is_duplicated_behind_itself() {
    let mut screen = Screen::open("a[b|c\nd");
    screen.press("ctrl-d ctrl-d").shows("abb[b|c\nd").press("ctrl-z ctrl-z").shows("a[b|c\nd");
}

#[test]
fn tab_indents_as_the_lines_around_do_or_as_is_usual() {
    check(None, "tab", "a\n\tb\n|", "a\n\tb\n\t|");
    check(None, "tab", "a\n  b\n|", "a\n  b\n  |");
    check(None, "tab", "|", "    |");
    // Also if the line with the caret is the only one with a tab. Spaces there do not count, so that Shift+Tab takes back one Tab.
    check(None, "tab", "a\n\t|b", "a\n\t\t|b");
    for document in ["a\n    |b", "a\n\t|b"] {
        Screen::open(document).press("tab shift-tab").shows(document);
    }
    check(None, "tab", "a\n\t[b|", "a\n\t\t[b|");
    check(Some(Language::Python), "tab", "|", "    |");
    for language in [Language::Html, Language::Json, Language::Yaml, Language::TypeScript, Language::Tsx] {
        check(Some(language), "tab", "|", "  |");
    }
    check(Some(Language::Rust), "tab", "fn a() {\n\tb\n[c\nd|", "fn a() {\n\tb\n\t[c\n\td|");
    // A selection inside a line is not replaced, and it is enough if one of several carets has one.
    check(None, "tab", "a[b|c", "    a[b|c");
    check(None, "tab", "a|\nb\n[c|", "    a|\nb\n    [c|");
}

#[test]
fn home_stops_at_the_first_letter() {
    let mut screen = Screen::open("  ab|\n\tc|");
    screen.press("home").shows("  |ab\n\t|c").press("home").shows("|  ab\n|\tc").press("home").shows("  |ab\n\t|c");
    screen.press("end shift-home").shows("  |ab]\n\t|c]").press("shift-home").shows("|  ab]\n|\tc]");
}

/// The lines that Tab has moved no longer fit to those around them, and must not change how far Shift+Tab goes.
#[test]
fn shift_tab_takes_back_what_tab_did() {
    let mut screen = Screen::open("a\n  [b\nc|");
    screen.press("tab shift-tab").shows("a\n  [b\nc|");
}

#[test]
fn enter_leaves_no_line_of_blanks_behind() {
    Screen::open("    a|").press("enter enter enter").shows("    a\n\n\n    |");
}

#[test]
fn the_view_follows_a_moved_line() {
    let mut screen = Screen::with("a|\nb\nc\nd\ne", None, size(px(800.0), px(2.0 * LINE)));
    screen.press("alt-shift-down alt-shift-down alt-shift-down").shows("b\nc\nd\na|\ne");
    assert_eq!(screen.carets(), [(1, 1)]);
}

#[test]
fn a_command_starts_its_own_undo_step() {
    let mut screen = Screen::open("|");
    screen.type_text("a").press("ctrl-d").type_text("b").shows("a\nab|");
    screen.press("ctrl-z").shows("a\na|").press("ctrl-z").shows("a|").press("ctrl-z").shows("|");
}

#[test]
fn occurrences_are_added_one_by_one_and_dropped_in_the_reverse_order() {
    let mut screen = Screen::open("a b1 b |b b");
    screen.press("alt-j").shows("a b1 b [b| b").press("alt-j").shows("a b1 b [b| [b|");
    screen.press("alt-j").shows("a b1 [b| [b| [b|").press("alt-j").shows("a b1 [b| [b| [b|");
    screen.press("alt-shift-j").shows("a b1 b [b| [b|").press("alt-shift-j").shows("a b1 b [b| b");
    screen.press("alt-shift-j").shows("a b1 b [b| b");
    screen.press("alt-j alt-j escape").shows("a b1 [b| b b");
    Screen::open("|a\nb").hold_ctrl().press("ctrl-down").let_go().press("alt-shift-j").shows("|a\nb");
}

/// After the last place, it goes on from the top. The last one there is dropped first, and then the last one below.
#[test]
fn occurrences_from_the_top_are_dropped_before_those_below() {
    let mut screen = Screen::open("b b |b b b");
    screen.press("alt-j alt-j alt-j alt-j alt-j").shows("[b| [b| [b| [b| [b|");
    screen.press("alt-shift-j").shows("[b| b [b| [b| [b|").press("alt-shift-j").shows("b b [b| [b| [b|");
    screen.press("alt-shift-j").shows("b b [b| [b| b").press("alt-shift-j").shows("b b [b| b b");
}

#[test]
fn the_next_occurrence_is_that_of_the_last_caret_also_if_two_were_in_its_word() {
    for column in [2.0, 3.0] {
        let mut screen = Screen::open("f|oo bar| foo bar");
        let place = screen.place(0, column);
        screen.click(place, Modifiers::alt()).press("alt-j alt-j").shows("[foo| [bar| [foo| bar");
    }
}

#[test]
fn every_caret_selects_its_word_before_others_are_added() {
    Screen::open("ab| c|d\n|").press("alt-j").shows("[ab| [cd|\n|");
    Screen::open(" | a").press("alt-j").shows(" | a");
}

#[test]
fn the_view_follows_the_occurrence_that_was_added() {
    let mut screen = Screen::with("[a|\n\n\n\na", None, size(px(800.0), px(2.0 * LINE)));
    screen.press("alt-j");
    assert_eq!(screen.selections(), [(1, 0, 1)]);
}

const STEPS: &[&str] = &[
    "// é\nfn a() { b(\"one t|wo\", 1); }\n",
    "// é\nfn a() { b(\"one [two|\", 1); }\n",
    "// é\nfn a() { b(\"[one two|\", 1); }\n",
    "// é\nfn a() { b([\"one two\"|, 1); }\n",
    "// é\nfn a() { b[(\"one two\", 1)|; }\n",
    "// é\nfn a() { [b(\"one two\", 1)|; }\n",
    "// é\nfn a() { [b(\"one two\", 1);| }\n",
    "// é\nfn a() [{ b(\"one two\", 1); }|\n",
    "// é\n[fn a() { b(\"one two\", 1); }|\n",
    "[// é\nfn a() { b(\"one two\", 1); }|\n",
    "[// é\nfn a() { b(\"one two\", 1); }\n|",
];

#[test]
fn the_selection_grows_with_the_code_and_shrinks_over_the_same_steps() {
    let mut screen = open(STEPS[0], Language::Rust);
    for step in &STEPS[1..] {
        screen.press("ctrl-w").shows(step);
    }
    screen.press("ctrl-w").shows(STEPS[STEPS.len() - 1]);
    for step in STEPS[..STEPS.len() - 1].iter().rev() {
        screen.press("ctrl-shift-w").shows(step);
    }
    screen.press("ctrl-shift-w").shows(STEPS[0]);
}

#[test]
fn the_selection_grows_through_a_script_and_then_through_the_page() {
    let mut screen = open("<p>é</p><script>f(a, b|);</script>", Language::Html);
    for step in [
        "<p>é</p><script>f(a, [b|);</script>",
        "<p>é</p><script>f[(a, b)|;</script>",
        "<p>é</p><script>[f(a, b)|;</script>",
        "<p>é</p><script>[f(a, b);|</script>",
        "<p>é</p>[<script>f(a, b);</script>|",
        "[<p>é</p><script>f(a, b);</script>|",
    ] {
        screen.press("ctrl-w").shows(step);
    }
}

/// The caret is at the edge of the script, where the tag ends.
#[test]
fn the_selection_grows_from_the_start_of_a_script() {
    let mut screen = open("<script>|(a); b</script>", Language::Html);
    for step in ["<script>[(a)|; b</script>", "<script>[(a);| b</script>", "<script>[(a); b|</script>"] {
        screen.press("ctrl-w").shows(step);
    }
}

#[test]
fn each_selection_grows_and_all_come_back() {
    let mut screen = open("f(|a, |b); c(|d)", Language::JavaScript);
    screen.press("ctrl-w").shows("f([a|, [b|); c([d|)").press("ctrl-w").shows("f[(a, b)|; c[(d)|");
    screen.press("ctrl-shift-w ctrl-shift-w").shows("f(|a, |b); c(|d)");
}

#[test]
fn another_change_of_the_text_or_the_selection_ends_the_steps_back() {
    for (key, after) in [("right", "ab| c"), ("shift-right", "[ab |c"), ("x", "x| c"), ("escape ctrl-z", "[ab| c")] {
        let mut screen = Screen::open("a|b c");
        screen.press("ctrl-w").shows("[ab| c").press(key).shows(after);
        if key != "escape ctrl-z" {
            screen.press("ctrl-shift-w").shows(after);
        }
    }
    // Steps from before something else happened are forgotten.
    let mut screen = Screen::open("a|b c\nd");
    screen.press("ctrl-w").shows("[ab| c\nd").press("right right ctrl-w").shows("ab [c|\nd");
    screen.press("ctrl-shift-w").shows("ab |c\nd").press("ctrl-shift-w").shows("ab |c\nd");
    // The same selection in another text.
    let mut screen = Screen::open("a|b c");
    screen.press("ctrl-w ctrl-x ctrl-z").shows("[ab| c").press("ctrl-shift-w").shows("[ab| c");
}

#[test]
fn plain_text_grows_by_word_line_and_everything() {
    let mut screen = Screen::open("one\ntw|o three\nfour");
    screen.press("ctrl-w").shows("one\n[two| three\nfour").press("ctrl-w").shows("one\n[two three|\nfour");
    screen.press("ctrl-w").shows("[one\ntwo three\nfour|").press("ctrl-w").shows("[one\ntwo three\nfour|");
}

/// Nobody waits for a large document to be read.
#[test]
fn code_that_is_not_read_yet_grows_like_plain_text() {
    let mut screen = open("f(a|);\ng();", Language::JavaScript);
    screen.at_once(|screen, now| {
        now.key(screen, "x");
        now.key(screen, "ctrl-w");
        now.key(screen, "ctrl-w");
    });
    screen.shows("[f(ax);|\ng();");
}

/// With CR LF, a Rust comment ends between the two, where a selection cannot. Extending must not stop there.
#[test]
fn a_comment_before_cr_lf_is_no_dead_end() {
    let mut screen = open("a();\r\n// o|ne two\r\nb();", Language::Rust);
    screen.press("ctrl-w").shows("a();\r\n// [one| two\r\nb();").press("ctrl-w").shows("a();\r\n[// one two|\r\nb();");
    screen.press("ctrl-w").shows("[a();\r\n// one two\r\nb();|");
}

/// Otherwise one would lose the place one is reading.
#[test]
fn extending_does_not_scroll() {
    let mut screen = Screen::with("a|\nb\nc\nd\ne", None, size(px(800.0), px(2.0 * LINE)));
    screen.press("ctrl-w ctrl-w").shows("[a\nb\nc\nd\ne|");
    assert_eq!(screen.selections(), [(0, 0, 2), (1, 0, 2)]);
}

#[test]
fn a_command_that_makes_the_document_too_large_says_so() {
    let buffer = Buffer::new(&"x".repeat(text::MAX_BYTES / 2 + 1)).unwrap();
    let mut screen = Screen::show(OperatingSystem::Linux, buffer, None, size(px(800.0), px(200.0)));
    screen.press("ctrl-d");
    assert!(screen.cx.has_pending_prompt());
    assert_eq!(screen.text().len(), text::MAX_BYTES / 2 + 1);
}
