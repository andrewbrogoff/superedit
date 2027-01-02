//! What the editor does by itself with brackets while the user writes code.

use crate::screen::{LINE, Screen, press_key};
use gpui::{EntityInputHandler, px, size};
use ui::Language::{self, *};

/// Without Markdown and YAML, where nothing is closed.
const ALL: [Language; 13] = [Python, JavaScript, TypeScript, Tsx, Html, Css, Rust, C, Cpp, Zig, Json, Toml, Shell];

fn open(language: Language, marked: &str) -> Screen {
    Screen::with(marked, Some(language), size(px(800.0), px(10.0 * LINE)))
}

/// Presses some keys, and then undoes all of it at once.
#[track_caller]
fn check(language: Language, keys: &str, before: &str, after: &str) {
    let mut screen = open(language, before);
    screen.press(keys);
    assert_eq!(screen.marked(), after, "{keys} in {language:?}");
    assert_eq!(screen.press("ctrl-z").marked(), before, "undoing {keys} in {language:?}");
}

#[test]
fn enter_goes_a_level_deeper_after_an_opening_bracket() {
    for language in ALL.into_iter().filter(|language| *language != Html) {
        let unit = if matches!(language, JavaScript | TypeScript | Tsx | Css | Json) { "  " } else { "    " };
        for bracket in ["(", "‹", "{"] {
            check(language, "enter", &format!(" a{bracket}|b"), &format!(" a{bracket}\n {unit}|b"));
        }
    }
    check(Html, "enter", "<style>\na {|\n</style>", "<style>\na {\n  |\n</style>");
    check(Rust, "enter", "fn a() { |\n", "fn a() { \n    |\n");
    check(Rust, "enter", "if a {\n  b;\n  c {|\n", "if a {\n  b;\n  c {\n    |\n"); // As the lines around it.
    check(Rust, "enter", "fn a() {}|\n", "fn a() {}\n|\n");
    check(JavaScript, "enter", "a(|\"b\")\n", "a(\n  |\"b\")\n");
    check(JavaScript, "enter", "a(\"b\"|)\n", "a(\"b\"\n|)\n");
    check(Rust, "enter", "{|\n{|\n", "{\n    |\n{\n    |\n");
    Screen::open("a {|").press("enter").shows("a {\n|"); // Plain text.
}

#[test]
fn enter_between_two_brackets_gives_the_closing_one_its_own_line() {
    check(Rust, "enter", "  fn a() {|}\n", "  fn a() {\n      |\n  }\n");
    check(Rust, "enter", "a({ [b| })\n", "a({ \n    |\n})\n");
    check(JavaScript, "enter", "f(‹|›)\r\n", "f(‹\r\n  |\r\n›)\r\n");
    check(Rust, "enter", "a(|}\n", "a(\n    |}\n");
    check(Html, "enter", "<p>|</p>\n", "<p>\n  |\n</p>\n");
    check(JavaScript, "enter", "a = <p>|</p>;\n", "a = <p>\n  |\n</p>;\n");
    check(Tsx, "enter", "a = <p>|</p>;\n", "a = <p>\n  |\n</p>;\n");
    check(Html, "enter", "<p>|<br>", "<p>\n|<br>");
    check(Cpp, "enter", "a >|</ b", "a >\n|</ b");
}

#[test]
fn enter_goes_a_level_deeper_after_a_colon_in_python() {
    check(Python, "enter", "def a():|\n", "def a():\n    |\n");
    check(Python, "enter", "if a:\n  b\n  if c: # d|\n", "if a:\n  b\n  if c: # d\n    |\n");
    check(Python, "enter", "if a: # b |\n", "if a: # b \n    |\n");
    check(Python, "enter", "a = 'b:|'\n", "a = 'b:\n|'\n");
    check(JavaScript, "enter", "case a:|\n", "case a:\n|\n");
}

#[test]
fn a_bracket_in_a_string_or_a_comment_is_none() {
    for (language, comment) in
        [(Python, "# a (|\n"), (JavaScript, "// a (|\n"), (Rust, "/// a (|\n"), (Html, "<!-- (|-->\n")]
    {
        check(language, "enter", comment, &comment.replace('|', "\n|"));
    }
    for language in [Python, JavaScript, Rust, C, Cpp, Zig] {
        for string in ["a = \"(|\";\n", "a = \"\\n(|\";\n", "a = '(|';\n"] {
            check(language, "enter", string, &string.replace('|', "\n|"));
        }
    }
    check(JavaScript, "enter", "a = /(|)/;\n", "a = /(\n|)/;\n");
    // But code in a string is code.
    check(Python, "enter", "a = f'{b(|)}'\n", "a = f'{b(\n    |\n)}'\n");
    check(JavaScript, "enter", "a = `${b(|)}`\n", "a = `${b(\n  |\n)}`\n");
    // A comment behind the bracket does not matter, but one that began in another line has its own indentation.
    check(Rust, "enter", "a( // b|\n", "a( // b\n    |\n");
    check(Rust, "enter", "a( /* b */ /* c */ |\n", "a( /* b */ /* c */ \n    |\n");
    check(Rust, "enter", "a( /*\nb */|\n", "a( /*\nb */\n|\n");
}

#[test]
fn a_line_below_starts_a_level_deeper_too() {
    check(Rust, "shift-enter", "fn |a() {\n}", "fn a() {\n    |\n}");
    check(Python, "shift-enter", "  if |a:\nb", "  if a:\n      |\nb");
    check(Rust, "shift-enter", "a|(b)\n", "a(b)\n|\n");
}

#[test]
fn a_closing_bracket_goes_back_to_the_line_of_its_opening_one() {
    for language in [JavaScript, Css, Rust, C, Cpp, Zig] {
        check(language, "}", "  a {\n      b {}\n      |\nc", "  a {\n      b {}\n  }|\nc");
    }
    check(Rust, ")", "  a(\n      b(1)\n      |\n", "  a(\n      b(1)\n  )|\n");
    check(JavaScript, "]", "  a = ‹\n      b‹1›,\n      |\n", "  a = ‹\n      b‹1›,\n  ›|\n");
    // A selection is replaced, and each caret has its own bracket.
    check(Rust, "}", "a {\n    [b|\n  c {\n    |\n", "a {\n}|\n  c {\n  }|\n");
    check(Rust, "}", "a {\n    |\"b\"\n", "a {\n}|\"b\"\n");
    // Brackets in strings and comments do not count.
    check(Rust, "}", "  a {\n    \"{\"; '{' // {\n    |\n", "  a {\n    \"{\"; '{' // {\n  }|\n");
}

#[test]
fn a_closing_bracket_stays_where_it_is_typed_otherwise() {
    check(Rust, "}", "  a {\n    b |\n", "  a {\n    b }|\n");
    check(Rust, "}", "a {}\n    |\n", "a {}\n    }|\n");
    check(Rust, ")", "a {\n    |\n", "a {\n    )|\n");
    check(Python, ")", "a(\n    |\n", "a(\n    )|\n");
    // In a text without an end, only the text goes on.
    check(JavaScript, "}", "a {\n  b = `c\n    |", "a {\n  b = `c\n    }|");
    check(Python, ")", "a(\"\"\"\n    |\n", "a(\"\"\"\n    )|\n");
    Screen::open("a {\n    |").type_text("}").shows("a {\n    }|");
}

const BESIDES_RUST: [Language; 7] = [Python, JavaScript, Html, Css, C, Cpp, Zig];

#[test]
fn a_bracket_or_a_quote_is_closed_at_once() {
    for (sign, closed) in [("(", "a(|)"), ("[", "a‹|›"), ("{", "a{|}")] {
        check(JavaScript, sign, "a|", closed); // Also behind a word, unlike a quote.
    }
    for language in ALL.into_iter().filter(|language| !matches!(language, Html | Toml)) {
        for (sign, closing) in [("(", ")"), ("[", "›"), ("{", "}"), ("\"", "\"")] {
            let opening = sign.replace('[', "‹");
            check(language, sign, "a |\n", &format!("a {opening}|{closing}\n"));
            check(
                language,
                &format!("{sign} b {}", closing.replace('›', "]")),
                "a |",
                &format!("a {opening}b{closing}|"),
            );
        }
        let quote = if matches!(language, Rust | Json) { "a = '|\n" } else { "a = '|'\n" };
        check(language, "'", "a = |\n", quote);
        let backtick = if matches!(language, JavaScript | TypeScript | Tsx) { "a = `|`\n" } else { "a = `|\n" };
        check(language, "`", "a = |\n", backtick);
    }
    // The word `string` is a type and no string.
    check(TypeScript, "(", "let a: string = |;\n", "let a: string = (|);\n");
    check(TypeScript, "{", "f(a: string) |\n", "f(a: string) {|}\n");
    check(TypeScript, "}", "type A = `a${B|};\n", "type A = `a${B}|};\n");
    check(TypeScript, "(", "type A = `a${|}`;\n", "type A = `a${(|)}`;\n");
    check(TypeScript, "[", "let a: string|;\n", "let a: string‹|›;\n");
    check(Shell, "\"", "ls /* |\n", "ls /* \"|\"\n"); // No comment begins there.
    // Several carets, each with its own.
    check(Rust, "( )", "a|\nb|;\n", "a()|\nb()|;\n");
    Screen::open("|").type_text("(\"").shows("(\"|");
}

/// Each sign that closes something steps over the one that is there already.
#[test]
fn code_that_is_typed_to_its_end_has_no_sign_too_many() {
    for (language, typed) in [
        (Json, r#"{"a": ["b", {"c": "it's (d"}], "e\"f": [[1], {}]}"#),
        (Toml, r#"[tool."a b"]"#),
        (Toml, r#"[[tool.'a']]"#),
        (Toml, r#"a = { "b" = ["c", 'd'], e.'f' = "it's (g" } # don't ("#),
        (Shell, r#"if [[ "$a" == 'b' && -n "${c[0]}" ]]; then d "$(e "f")" $((1 + 2)); fi # don't ("#),
        (Shell, r#"case "$a" in (b|"c") d=('e' "it's") ;; f) g() { h; } ;; esac"#),
    ] {
        let mut screen = open(language, "|");
        typed.chars().for_each(|sign| _ = screen.type_text(&sign.to_string()));
        assert_eq!(screen.text(), typed, "{language:?}");
    }
}

/// Text needs no quotes there, so nobody can tell whether a sign is code.
#[test]
fn in_markdown_and_yaml_there_is_exactly_what_was_typed() {
    for language in [Markdown, Yaml] {
        for typed in ["a: \"b\".", "run: echo \"b\" 'c'", "'tis", "${{ a }}", "- ‹ › (b)", "‹b›(c)"] {
            let typed = typed.replace('‹', "[").replace('›', "]");
            let mut screen = open(language, "|");
            typed.chars().for_each(|sign| _ = screen.type_text(&sign.to_string()));
            assert_eq!(screen.text(), typed, "{language:?}");
        }
        check(language, "backspace", "a (|)\n", "a |)\n");
        check(language, "enter", "a (|)\n", "a (\n|)\n");
        check(language, "shift-enter", "a (|\n", "a (\n|\n");
    }
}

/// The first key is not read by the other thread yet when the second one comes.
#[test]
fn nothing_is_closed_in_a_here_document() {
    for key in ["(", "\"", "'"] {
        let mut screen = open(Shell, "cat <<E\nit |\nE\n");
        screen.at_once(|screen, now| {
            ["a", " ", key].iter().for_each(|key| now.key(screen, if *key == " " { "space" } else { key }))
        });
        screen.shows(&format!("cat <<E\nit a {key}|\nE\n"));
    }
    check(Shell, "\"", "cat <<E\n$(a |)\nE\n", "cat <<E\n$(a \"|\")\nE\n");
    // While it is typed, it has no end yet, and its name can stand in quotes.
    for typed in ["cat <<'EOF'\na (b \"c", "cat <<\"EOF\" > \"d\"\na 'b (", "echo $((1 << 2))\na \"(b)\"\nc"] {
        let mut screen = open(Shell, "|");
        typed.chars().for_each(|sign| _ = screen.type_text(&sign.to_string()));
        assert_eq!(screen.text(), typed);
    }
    // Nor has it one if the file came like that, whatever stands in it.
    for text in [
        "cat <<EOF\nhello $USER",
        "cat <<EOF\nhello $USER b",
        "cat <<EOF\nhello",
        "cat <<-'E' > b\n\ta $(b)",
        "a() {\n  cat <<E\n  ${b} c\n",
    ] {
        let mut screen = open(Shell, &format!("{text}|"));
        screen.press("enter");
        let before = screen.text();
        for sign in ["(", " ", "\"", "{"] {
            screen.type_text(sign);
        }
        assert_eq!(screen.text(), format!("{before}( \"{{"));
        let mut screen = open(Shell, &format!("{text}|"));
        screen.at_once(|screen, now| ["enter", "("].iter().for_each(|key| now.key(screen, key)));
        assert_eq!(screen.text(), format!("{before}("));
    }
    check(Shell, "(", "echo $((1 << 2))\na |\n", "echo $((1 << 2))\na (|)\n");
}

#[test]
fn nothing_is_closed_in_front_of_other_code() {
    for next in ["a", "1", "\"b\"", "(b)", "é", "=", "."] {
        check(JavaScript, "(", &format!("|{next}\n"), &format!("(|{next}\n"));
        check(JavaScript, "{", &format!("a = |{next}\n"), &format!("a = {{|{next}\n"));
        check(JavaScript, "'", &format!("|{next}\n"), &format!("'|{next}\n"));
    }
    for next in [" a", "›", "}", ",", ";", ":", ">", "\t"] {
        check(JavaScript, "(", &format!("|{next}\n"), &format!("(|){next}\n"));
        check(JavaScript, "'", &format!("|{next}\n"), &format!("'|'{next}\n"));
    }
    check(Html, "\"", "<a href=|>b</a>", "<a href=\"|\">b</a>");
    check(JavaScript, "{", "a = <p>|</p>;", "a = <p>{|}</p>;");
}

#[test]
fn a_quote_behind_a_word_is_no_opening_one() {
    for language in ALL {
        for word in ["don", "abc1", "a_", "é"] {
            check(language, "'", &format!("{word}|\n"), &format!("{word}'|\n"));
            check(language, "\"", &format!("{word}|\n"), &format!("{word}\"|\n"));
        }
        // Nor is the last one of an empty text.
        check(language, "\"", "a = \"|\n", "a = \"\"|\n");
    }
    for (language, prefix) in [(Python, "f"), (Python, "Rb"), (Rust, "br"), (C, "L"), (Cpp, "u8")] {
        check(language, "\"", &format!("a = {prefix}|\n"), &format!("a = {prefix}\"|\"\n"));
    }
    check(Python, "\"", "a = bfr|\n", "a = bfr\"|\n");
    check(JavaScript, "`", "gql|\n", "gql`|`\n");
}

#[test]
fn nothing_is_closed_in_a_text() {
    for language in [Python, JavaScript, Rust, C, Cpp, Zig] {
        for sign in ["'", "(", "{"] {
            check(language, sign, "a = \"b | c\";\n", &format!("a = \"b {sign}| c\";\n"));
            check(language, sign, "a = \"|\";\n", &format!("a = \"{sign}|\";\n"));
        }
        // Not even in one that has no end.
        check(language, "(", "a = \"b |\n", "a = \"b (|\n");
        check(language, "\"", "a = \"b |\n", "a = \"b \"|\n");
    }
    check(Css, "'", "a { b: \"c | d\" }", "a { b: \"c '| d\" }");
    // Code in a text is code.
    check(Python, "(", "f\"{a|}\"\n", "f\"{a(|)}\"\n");
    // The rest of this line can mean anything, wherever the macro is used.
    check(C, "(", "#define A(b) |\n", "#define A(b) (|\n");
    check(Cpp, "\"", "#define A \\\n  b |\n", "#define A \\\n  b \"|\n");
    // Between two texts that become one there is code.
    check(Python, "(", "a = (\"b\" | \"c\")\n", "a = (\"b\" (|) \"c\")\n");
    // In a page, only the values of attributes are closed.
    for page in ["<p>|</p>", "<p>a | b</p>", "|\n", "<script>a = |</script>", "<style>a |</style>"] {
        for sign in ["'", "\"", "("] {
            check(Html, sign, page, &page.replace('|', &format!("{sign}|")));
        }
    }
    // Between tags, only a brace begins code.
    check(JavaScript, "(", "a = <p>|</p>;", "a = <p>(|</p>;");
    check(JavaScript, "{", "a = <p>b |</p>;", "a = <p>b {|}</p>;");
    check(JavaScript, "'", "a = <p>b | c</p>;", "a = <p>b '| c</p>;");
    check(JavaScript, "(", "a = b >|;\n", "a = b >(|);\n");
    check(JavaScript, "(", "a = \\|;\n", "a = \\(|;\n");
    // A `/` begins a regular expression, divides, or ends a tag.
    check(JavaScript, "(", "a = /|;\n", "a = /(|;\n");
    check(TypeScript, "(", "a = /|;\n", "a = /(|;\n");
    check(JavaScript, "(", "a = (/b |;\n", "a = (/b (|;\n");
    for code in
        ["a = b / |;\n", "a = b/|;\n", "a = (b)/|;\n", "a = b / c + |;\n", "a = ‹<br />, |›;\n", "a = ‹<p>b</p>, |›;\n"]
    {
        check(JavaScript, "(", code, &code.replace('|', "(|)"));
    }
    // In C, two quotes with nothing between them are no text, but no start of one either.
    check(C, "(", "a = '' + |;\n", "a = '' + (|);\n");
    check(C, "(", "a = ''' + |;\n", "a = ''' + (|;\n");
    // Behind a text it is code again, also at the end of the document.
    check(Rust, "(", "a = r#\"b\"#; c = |\n", "a = r#\"b\"#; c = (|)\n");
    for end in ["", "\n"] {
        check(Python, "(", &format!("a = 'b'|{end}"), &format!("a = 'b'(|){end}"));
    }
}

#[test]
fn nothing_is_closed_in_a_comment() {
    for (language, comment) in [
        (Python, "# a |"),
        (JavaScript, "// a |"),
        (Rust, "/// a |"),
        (Rust, "// a |"),
        (C, "// a |"),
        (Zig, "// a |"),
        (JavaScript, "/* a |*/"),
        (Css, "/* a | */"),
        (Html, "<!-- a | -->"),
    ] {
        for key in ["(", "{", "\""] {
            for end in ["", "\n", "\nb"] {
                let before = format!("{comment}{end}");
                check(language, key, &before, &before.replace('|', &format!("{key}|")));
            }
        }
    }
    for (language, before) in [
        (JavaScript, "/* a |\nb"),
        (JavaScript, "a; /*|\nb"),
        (Css, "/* a |"),
        (Rust, "/*\na |\n"),
        (C, "b; /* a |\nb"),
    ] {
        check(language, "(", before, &before.replace('|', "(|"));
    }
    check(Python, "(", "a = b /*c |\n", "a = b /*c (|)\n");
    check(Rust, "(", "/// a\n|\n", "/// a\n(|)\n");
    check(Rust, "(", "#‹derive|›\n", "#‹derive(|)›\n");
    check(Rust, "[", "#|\n", "#‹|›\n");
    check(Rust, "(", "/* a */|\n", "/* a */(|)\n");
}

#[test]
fn python_closes_three_quotes_too() {
    check(Python, "\" \" \"", "|\n", "\"\"\"|\"\"\"\n");
    check(Python, "' ' ' a ' ' '", "|\n", "'''a'''|\n");
    open(Python, "|\n").type_text("\"\"\"").press("backspace").shows("\"\"|\n").press("backspace").shows("\"|\n");
    check(JavaScript, "\" \" \"", "|\n", "\"\"\"|\n");
}

#[test]
fn a_selection_is_put_between_the_signs() {
    for language in BESIDES_RUST {
        check(language, "'", "a |b]c\n", "a '|b]'c\n");
    }
    check(Rust, "(", "a[b|c [d|\n", "a([b|)c ([d|)\n");
    check(Rust, "[", "// a [b|\n", "// a ‹[b|›\n");
    check(Rust, "( \"", "a [b|\n", "a (\"[b|\")\n");
    Screen::open("[a|").type_text("(").shows("(|");
}

#[test]
fn backspace_takes_an_empty_pair() {
    for language in [Python, JavaScript, Rust, C, Cpp, Zig] {
        // As it was in the file.
        for pair in ["(|)", "\"|\""] {
            let before = format!("a = {pair};\n");
            check(language, "backspace", &before, "a = |;\n");
        }
    }
    // All that belongs to an empty text goes, but not the word before it.
    check(Python, "backspace", "a = f\"|\"\n", "a = f|\n");
    check(Python, "backspace", "a = \"\"\"|\"\"\"\n", "a = \"\"|\n");
    check(C, "backspace", "a = '|';\n", "a = |;\n");
    check(Rust, "backspace", "a(\"(|)\");\n", "a(\"|)\");\n");
    check(Python, "backspace", "a = 'b'|'c'\n", "a = 'b|'c'\n");
    check(C, "backspace", "a = '|\";\n", "a = |\";\n");
    check(C, "backspace", "a = \"\\\"|\";\n", "a = \"\\|\";\n");
    check(Python, "backspace", "a = \"|\"\"\"\"\"\n", "a = |\"\"\"\"\"\n");
    check(Rust, "backspace", "a(|}\n", "a|}\n");
    check(Rust, "backspace", "a(|b)\n", "a|b)\n");
    check(Rust, "backspace", "|()\n", "|()\n");
    check(Python, "backspace", "#|#\n", "|#\n");
    Screen::open("(|)").press("backspace").shows("|)");
}

/// So a block in Python ends with one key.
#[test]
fn backspace_goes_back_a_level() {
    open(Python, "def f():\n    return 1|\n")
        .press("enter backspace")
        .type_text("x = 2")
        .shows("def f():\n    return 1\nx = 2|\n");
    check(JavaScript, "backspace", "a {\n    |b\n}", "a {\n  |b\n}"); // As is usual there.
    check(Rust, "backspace", "a {\n\tb {\n\t\t|\n", "a {\n\tb {\n\t|\n");
    check(Rust, "backspace", "a    |\n", "a   |\n");
    check(Rust, "backspace", "a = \"\n    |\n", "a = \"\n|\n");
    Screen::open("a\n      |").press("backspace").shows("a\n    |");
}

/// The tree of the code does not know them yet.
#[test]
fn brackets_work_before_the_code_was_read_again() {
    let mut screen = open(Rust, "a = \"b\";\n|\n");
    screen.at_once(|screen, now| {
        for key in ["{", "}", ";", "{", "enter", "("] {
            now.key(screen, key);
        }
    });
    screen.shows("a = \"b\";\n{};{\n    (|)\n}\n");
    // Here the first key of each makes something else of the brackets behind it.
    for (language, before, keys, after) in [
        (Rust, "a = |;\n", &["\"", "backspace"][..], "a = |;\n"),
        (Rust, "|()\"\n", &["\"", "right", "backspace"], "\"|)\"\n"),
        (Python, "|a(\n", &["#", "end", "enter"], "#a(\n|\n"),
        (Python, "|a(\n", &["#", "shift-enter"], "#a(\n|\n"),
        // The first bracket was there already, so only the second one changes the text after the comment.
        (Python, "a()\n|b\n", &["#", "up", "end", "left", ")", "down", "end", "("], "a()\n#b(|\n"),
    ] {
        let mut screen = open(language, before);
        screen.at_once(|screen, now| keys.iter().for_each(|key| now.key(screen, key)));
        screen.shows(after);
    }
}

/// There is no time to read all of it for one key. In the part that was read, the comment has no end and is none.
#[test]
fn a_reading_that_was_cut_off_decides_nothing() {
    let comment = " b".repeat(3_000_000) + " */\n";
    let mut screen = open(C, &format!("/*|{comment}"));
    screen.at_once(|screen, now| ["a", "("].iter().for_each(|key| now.key(screen, key)));
    assert!(screen.text() == format!("/*a({comment}"), "{:?}", &screen.text()[..10]);
}

/// Only a key closes brackets. What comes from elsewhere is complete.
#[test]
fn nothing_is_added_to_pasted_text() {
    // An input method can send several characters at once.
    let mut screen = open(Rust, "|\n");
    screen.at_once(|screen, now| {
        now.editor(screen, |editor, window, cx| editor.replace_text_in_range(None, "(笑", window, cx));
    });
    screen.shows("(笑|\n");
    let mut screen = open(Rust, "|\n");
    screen.cx.write_to_clipboard(gpui::ClipboardItem::new_string("(".into()));
    screen.press("ctrl-v").shows("(|\n").press("ctrl-v").shows("((|\n");
}

/// The boxes when the caret is at a place.
#[track_caller]
fn boxes_in(language: Language, marked: &str) -> Vec<(i32, i32)> {
    open(language, marked).bracket_boxes()
}

#[test]
fn the_bracket_beside_the_caret_and_its_other_one_are_marked() {
    for language in [Python, JavaScript, C, Cpp, Rust, Zig] {
        let code = if matches!(language, Rust | Zig) { "fn a() void { b(c‹1›); }" } else { "a(b, (c‹1›), {})" };
        // Every bracket has its other one, from both sides.
        let real = code.replace('‹', "[").replace('›', "]");
        let mut open_ones = Vec::new();
        for (column, sign) in real.char_indices() {
            if "([{".contains(sign) {
                open_ones.push(column);
            } else if ")]}".contains(sign) {
                let pair = [(0, open_ones.pop().unwrap() as i32), (0, column as i32)];
                for (_, bracket) in pair {
                    let mut marked = real.clone();
                    marked.insert(bracket as usize, '|');
                    let marked = marked.replace('[', "‹").replace(']', "›");
                    assert_eq!(boxes_in(language, &marked), pair, "{marked} in {language:?}");
                }
            }
        }
        assert!(open_ones.is_empty());
    }
    assert_eq!(boxes_in(Css, "a {| b: c;\n}"), [(0, 2), (1, 0)]);
    assert_eq!(boxes_in(Html, "<p>(</p>\n<style>\na {| b: c;\n}</style>"), [(2, 2), (3, 0)]);
    assert_eq!(boxes_in(Html, "<script>\nf(|\")\");</script>"), [(1, 1), (1, 5)]);
    assert_eq!(boxes_in(Html, "<style></style><script>|(\")\")</script>"), [(0, 23), (0, 27)]);
    assert_eq!(boxes_in(Rust, "fn a() {}|"), [(0, 7), (0, 8)], "the one before the caret");
    assert_eq!(boxes_in(Rust, "fn a()|{}"), [(0, 6), (0, 7)], "the one behind the caret goes first");
    assert_eq!(boxes_in(Rust, "fn a(|)\t {}"), [(0, 4), (0, 5)]);
    // With several carets, the newest decides, whether it is above the others or below.
    let marked = "a();\nb()|;\nc();\n";
    for (key, line) in [("ctrl-up", 0), ("ctrl-down", 2)] {
        let mut screen = open(Rust, marked);
        assert_eq!(screen.hold_ctrl().press(key).let_go().carets().len(), 2);
        assert_eq!(screen.bracket_boxes(), [(line, 1), (line, 2)]);
    }
    // Behind a mistake, several pairs can be in the same piece of code.
    assert_eq!(boxes_in(Css, "|(a) b (c)"), [(0, 0), (0, 2)]);
    assert_eq!(boxes_in(Css, "(a) b |(c)"), [(0, 6), (0, 8)]);
    // The opening one is thousands of parts away, and out of view.
    assert_eq!(open(JavaScript, &format!("‹\n{}›|", "1,\n".repeat(2000))).press("end").bracket_boxes().len(), 1);
}

#[test]
fn only_real_pairs_are_marked() {
    for code in ["a = \"|()\";", "// |()", "a = b |+ c;", "a(1|, 2);", "a(b|;", "|"] {
        assert_eq!(boxes_in(JavaScript, code), [], "{code}");
    }
    assert!(Screen::open("|()").bracket_boxes().is_empty());
    // A bracket that is out of view has no box.
    let mut screen = open(Rust, &format!("fn a() {{|{}}}", "\n".repeat(50)));
    assert_eq!(screen.bracket_boxes(), [(0, 7)]);
    // Without the keyboard there is no caret either.
    screen.cx.update(|window, cx| window.blur(cx));
    screen.cx.run_until_parked();
    assert_eq!(screen.bracket_boxes(), []);
}

/// Presses a key, and looks at the window before the code is read again.
fn boxes_right_after(marked: &str, key: &'static str) -> Vec<(i32, i32)> {
    let mut screen = open(Rust, marked);
    screen.cx.update(|window, cx| press_key(key, window, cx));
    screen.bracket_boxes()
}

#[test]
fn boxes_stay_on_their_brackets_while_typing() {
    assert_eq!(boxes_right_after("fn a(|) {}\n", "b"), [(0, 4), (0, 6)]);
    assert_eq!(boxes_right_after("fn a(|) {}\n", "delete"), []);
    assert_eq!(boxes_right_after("fn a[(b|) {}\n", "x"), [], "its other one was replaced");
}

#[test]
fn the_boxes_are_beside_the_caret_far_along_a_long_line() {
    let mut screen = open(Rust, &format!("fn a() {{{} b(c); }}|\n", " b();".repeat(20_000)));
    let [(line, column)] = screen.press("left left left left").carets()[..] else { panic!("one caret") };
    assert_eq!(screen.bracket_boxes(), [(line, column - 2), (line, column)]);
}
