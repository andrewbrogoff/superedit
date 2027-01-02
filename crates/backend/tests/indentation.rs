//! What `.editorconfig` files say about a file, and what they must not be able to do to the backend.
//!
//! The cases in [`GLOBS`] come from <https://github.com/editorconfig/editorconfig-core-test>, which has this notice:
//!
//! Copyright (c) 2011-2018 EditorConfig Team
//! All rights reserved.
//!
//! Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions
//! are met:
//!
//! 1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.
//!
//! 2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in
//!    the documentation and/or other materials provided with the distribution.
//!
//! THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
//! LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE
//! COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
//! (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION)
//! HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
//! ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

mod support;

use protocol::{Indentation, Request, Response};
use std::fs;
use std::path::Path;
use support::{Interface, empty_folder, text_of};

/// The name of a section, the files that it is for, and some that it is not for.
const GLOBS: &[(&str, &[&str], &[&str])] = &[
    ("a*e.c", &["ace.c", "ae.c", "abcde.c"], &["a/e.c"]),
    ("Bar/*", &["Bar/foo.txt", "Bar/.editorconfig"], &["bat/Bar/foo.txt"]),
    ("*", &[".editorconfig", "a/b"], &[]),
    ("som?.c", &["some.c"], &["som.c", "something.c", "som/.c"]),
    ("a**z.c", &["a/z.c", "amnz.c", "am/nz.c", "a/mnz.c", "amn/z.c", "a/mn/z.c"], &[]),
    ("b/**z.c", &["b/z.c", "b/mnz.c", "b/mn/z.c"], &["bmnz.c", "bm/nz.c", "bmn/z.c"]),
    ("c**/z.c", &["c/z.c", "cmn/z.c", "c/mn/z.c"], &["cmnz.c", "cm/nz.c", "c/mnz.c"]),
    ("d/**/z.c", &["d/z.c", "d/mn/z.c"], &["dmnz.c", "dm/nz.c", "d/mnz.c", "dmn/z.c"]),
    ("[ab].a", &["a.a"], &["c.a"]),
    ("[!ab].b", &["c.b"], &["a.b"]),
    ("[d-g].c", &["f.c"], &["h.c"]),
    ("[!d-g].d", &["h.d"], &["f.d"]),
    ("[abd-g].e", &["e.e"], &["c.e"]),
    ("[-ab].f", &["-.f"], &["c.f"]),
    (r"[\]ab].g", &["].g"], &["b].g"]),
    ("[ab]].g", &["b].g"], &["b.g"]),
    (r"[!\]ab].g", &["c.g"], &["].g"]),
    ("[!ab]].g", &["c].g"], &["a].g"]),
    ("ab[e/]cd.i", &["ab[e/]cd.i"], &["ab/cd.i", "abecd.i"]),
    ("ab[/c", &["ab[/c"], &[]),
    ("*.{py,js,html}", &["test.py", "test.js", "test.html"], &["test.pyc"]),
    ("{single}.b", &["{single}.b"], &[".b", "single.b"]),
    ("{}.c", &["{}.c"], &[".c"]),
    ("a{b,c,}.d", &["a.d", "ab.d", "ac.d"], &["a,.d"]),
    ("a{,b,,c,}.e", &["a.e", "ab.e", "ac.e"], &["a,.e"]),
    ("{.f", &["{.f"], &[".f"]),
    ("{word,{also},this}.g", &["word.g", "{also}.g", "this.g"], &["word,this}.g", "{also,this}.g"]),
    ("{{a,b},c}.k", &["a.k", "b.k", "c.k"], &["{{a,b},c}.k", "{a,b}.k"]),
    ("{a,{b,c}}.l", &["a.l", "b.l", "c.l"], &["{a,{b,c}}.l", "{b,c}.l"]),
    ("{},b}.h", &["{},b}.h"], &["b.h"]),
    ("{{,b,c{d}.i", &["{{,b,c{d}.i"], &["{.i", "b.i", "c{d.i", ".i"]),
    (r"{a\,b,cd}.txt", &["a,b.txt", "cd.txt"], &["a.txt"]),
    (r"{e,\},f}.txt", &["e.txt", "}.txt", "f.txt"], &[]),
    (r"{g,\\,i}.txt", &["g.txt", "i.txt"], &[r"\\.txt"]),
    (
        "{some,a{*c,b}[ef]}.j",
        &["some.j", "abe.j", "abf.j", "ace.j", "acf.j", "abce.j", "abcf.j"],
        &["abg.j", "acg.j", "abcg.j", "ae.j", ".j"],
    ),
    ("{3..120}", &["3", "15", "60", "120"], &["1", "5a", "121", "060"]),
    ("{aardvark..antelope}", &["{aardvark..antelope}"], &["a", "aardvark", "agreement"]),
    ("中文.txt", &["中文.txt"], &["文.txt"]),
    ("path/separator", &["path/separator"], &["nested/path/separator"]),
    ("/top/of/path", &["top/of/path"], &["not/top/of/path"]),
    (r"windows\separator", &[], &["windows/separator"]),
    (r"test\;.c", &["test;.c"], &[]),
    (" test 7 ", &[" test 7 "], &["test 7"]),
    // From here on, these are our own.
    ("/a.c", &["a.c"], &["b/a.c"]),
    ("**/a.c", &["a.c", "b/a.c", "b/c/a.c"], &["ba.c"]),
    ("lib/**.js", &["lib/a.js", "lib/b/a.js"], &["a.js"]),
    ("[a&&b]", &["&", "b"], &["a&&b"]),
    ("[!a]b", &["cb"], &["a/b/"]),
    ("a[!b]c", &["adc"], &["a/c", "abc"]),
    ("[a-]", &["a", "-"], &["b"]),
    ("[!a-]", &["b"], &["a", "-"]),
    ("[!-ab]", &["5", "c"], &["-", "a"]),
    (r"[a\-c]", &["-", "c"], &["b"]),
    ("[]", &["[]"], &[""]),
    ("[z-a]", &[], &["b"]),
    ("}{", &[], &["}{"]),
    (r"a\", &[r"a\"], &["a"]),
    ("*{10..20}", &["page15", "page+15", "page0/15", "page20"], &["page5", "page21", "page010", "page"]),
    ("{-4..-2}", &["-3"], &["3", "-1", "-5"]),
    ("{0..3}", &["0"], &["00", "-00"]),
    ("{3..1}", &[], &["2", "{3..1}"]),
    ("{1..9999999999999999999999}", &["{1..9999999999999999999999}"], &["2"]),
    ("{1..3}", &["2"], &["99999999999999999999999999"]),
    ("a{1..3,b}c", &["a1..3c", "abc"], &["a2c"]),
    ("{a,{1..3}}", &["a", "2"], &["4"]),
];

#[test]
fn a_section_is_for_the_files_that_its_glob_names() {
    for (glob, files, others) in GLOBS {
        let rules = format!("[{glob}]\nindent_size = 3");
        let is_for = |file: &&&str| says(&[(&rules, file)]).level == Some(3);
        assert_eq!(files.iter().find(|file| !is_for(file)), None, "[{glob}] is for this file");
        assert_eq!(others.iter().find(is_for), None, "[{glob}] is not for this file");
    }
}

fn says(files: &[(&str, &str)]) -> Indentation {
    backend::indentation(files.iter().copied())
}

fn found(tabs: impl Into<Option<bool>>, level: impl Into<Option<u8>>, tab: impl Into<Option<u8>>) -> Indentation {
    Indentation { tabs: tabs.into(), level: level.into(), tab: tab.into() }
}

#[test]
fn the_values_say_how_to_indent() {
    for (rules, expected) in [
        ("", found(None, None, None)),
        ("indent_style = space\nindent_size = 2", found(false, 2, 2)),
        ("indent_style = tab\nindent_size = 4\ntab_width = 8", found(true, 4, 8)),
        ("indent_style=tab\nindent_size=tab\ntab_width=3", found(true, 3, 3)),
        ("indent_size = tab", found(None, None, None)),
        ("indent_style = space\ntab_width = 8", found(false, None, 8)),
        // Capitals, blanks and comments, also those that the newest specification does not know.
        ("  Indent_Style\t=  TAB  \r\n# indent_size = 3\n; tab_width = 3", found(true, None, None)),
        ("indent_size = 2 # two\nindent_style = space;", found(false, 2, 2)),
        // The last one counts, and may take back what was said before.
        ("indent_size = 2\nindent_size = 4", found(None, 4, 4)),
        (
            "indent_style = tab\nindent_size = 2\n[*.a]\nindent_style = Unset\nindent_size = unset",
            found(None, None, None),
        ),
        ("indent_size = 2\n[*.a]\nindent_size = 4\n[*.b]\nindent_size = 8", found(None, 4, 4)),
        // What makes no sense.
        ("indent_style = both\nindent_size = 0\ntab_width = -1", found(None, None, None)),
        ("indent_size = 99999999\ntab_width = 17", found(None, None, None)),
        ("indent_size = 16\ntab_width = 1", found(None, 16, 1)),
        ("indent_size", found(None, None, None)),
        ("[*.b\nindent_size = 2", found(None, None, None)),
        ("[*.b] # [*]\nindent_size = 2", found(None, None, None)),
        ("[*.a] ; all\nindent_size = 2", found(None, 2, 2)),
    ] {
        assert_eq!(says(&[(&format!("indent_size = 7\n[*]\n{rules}"), "x.a")]), expected, "{rules}");
    }
}

/// The folder is inside of superedit's own, which may have such a file one day. So the outermost one here is a root.
#[test]
fn the_nearest_file_counts_most_and_a_root_ends_the_search() {
    let folder = empty_folder("indentation-above");
    fs::create_dir_all(folder.join("project/part")).unwrap();
    let write = |name: &str, rules: &[u8]| fs::write(folder.join(name).join(".editorconfig"), rules).unwrap();
    write("", b"root = true\n[*]\nindent_style = tab\n[project/*/a.py]\ntab_width = 5\n");
    write("project", b"[*]\nindent_size = 3\n");
    // With a mark in front, as Windows writes it, and a letter that is not in UTF-8.
    write("project/part", b"\xef\xbb\xbf[*]\r\n# \xe9\r\nindent_size = 2\r\n");
    let (mut interface, _end) = Interface::with_backend();
    // Nobody trusts the folder, and it is not even opened.
    let mut ask = |name: &str| ask(&mut interface, &folder.join(name));
    assert_eq!(ask("project/part/a.py"), found(true, 2, 5));
    assert_eq!(ask("project/a.py"), found(true, 3, 3));
    assert_eq!(ask("project/gone/a.py"), found(true, 3, 5));
    for (root, above) in [("Root = True", false), ("root = true\nroot = false", true), ("[a]\nroot = true", true)] {
        write("project", root.as_bytes());
        assert_eq!(ask("project/a.py"), found(above.then_some(true), None, None), "{root}");
    }
    write("project", b"\xef\xbb\xbfroot = true");
    assert_eq!(ask("project/a.py"), found(None, None, None));
}

fn ask(interface: &mut Interface, file: &Path) -> Indentation {
    match interface.ask(Request::Indentation { path: text_of(file) }) {
        Ok(Response::Indentation(found)) => found,
        other => panic!("{other:?}"),
    }
}

/// Each of these would take minutes or gigabytes if nothing stopped it. The test runner ends a test that hangs.
#[test]
fn rules_that_want_to_do_harm_are_left_out() {
    const MOST: usize = 262_144;
    let folder = empty_folder("indentation-harm");
    fs::create_dir_all(folder.join("inner")).unwrap();
    let outer = |rules: &str| fs::write(folder.join(".editorconfig"), rules).unwrap();
    let inner = folder.join("inner/.editorconfig");
    let (mut interface, _end) = Interface::with_backend();
    let mut ask = || ask(&mut interface, &folder.join("inner/a.py"));
    outer("root = true\n[*]\nindent_size = 3");

    let rules = "[*]\nindent_size = 2\n";
    let filled = |size: usize| format!("{rules}{}", "#".repeat(size - rules.len()));
    fs::write(&inner, filled(MOST + 1)).unwrap();
    assert_eq!(ask().level, Some(3), "a file that is too long does not count, and the next one does");
    // Together they are too long.
    fs::write(&inner, filled(MOST - 10)).unwrap();
    assert_eq!(ask().level, Some(2));
    fs::write(&inner, "#".repeat(MOST - 10)).unwrap();
    assert_eq!(ask().level, None);
    // Each of these bytes becomes a sign of three.
    fs::write(&inner, vec![b'\xff'; MOST]).unwrap();
    assert_eq!(ask().level, None);
    fs::remove_file(&inner).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/dev/zero", &inner).unwrap();
        assert_eq!(ask().level, Some(3));
        fs::remove_file(&inner).unwrap();
    }
    fs::create_dir(&inner).unwrap();
    assert_eq!(ask().level, Some(3));

    let long = "a".repeat(200);
    for glob in ["*a".repeat(400) + "b", "{".repeat(500) + &"}".repeat(500), "{a,b".repeat(200) + &"}".repeat(200)] {
        assert_eq!(says(&[(&format!("[{glob}]\nindent_size = 2"), &long)]).level, None);
    }
    for (length, level) in [(1024, Some(2)), (1025, None)] {
        let path = "é".repeat(length);
        assert_eq!(says(&[(&format!("[{path}]\nindent_size = 2"), &path)]).level, level, "{length}");
    }
}
