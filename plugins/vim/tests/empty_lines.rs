//! Operators over lines that hold no character at all, and other
//! keys that ended the editor.
mod common;

use common::{edits, on, typed};

/// Every way to change the case of whole lines.
const CASES: [&str; 13] = [
    "g~~", "gUU", "guu", "g~j", "gUk", "guj", "gUip", "V~", "VU", "Vu", "VjU",
    "3g~~", "9gUU",
];

/// Each of `CASES` on `line`, then again with `.`, changes nothing.
fn unchanged(text: &str, line: usize) {
    for keys in CASES {
        let mut vim = on(text);
        typed(&mut vim, &format!("{line}G{keys}"));
        assert_eq!(vim.text(), text, "{line}G{keys}");
        typed(&mut vim, ".");
        assert_eq!(vim.text(), text, "{line}G{keys}.");
    }
}

#[test]
fn a_case_change_leaves_empty_lines_as_they_are() {
    for text in ["\n", "", "\n\n\n", "1\n\n2\n", "\n1\n", "1\n\n", "1\n\n\n2"] {
        for line in 1..=on(text).line_count() {
            unchanged(text, line);
        }
    }
}

#[test]
fn a_case_change_across_empty_lines_reaches_the_text_around_them() {
    for (text, keys, after, position) in [
        ("abc\n\nx\n", "g~j", "ABC\n\nx\n", (0, 0)),
        ("abc\n\nx\n", "lgUj", "ABC\n\nx\n", (0, 1)),
        ("abc\n\nx\n", "jgUj", "abc\n\nX\n", (1, 0)),
        ("abc\n\nx\n", "jgUk", "ABC\n\nx\n", (0, 0)),
        ("abc\n\nx\n", "jV~j.", "abc\n\nX\n", (2, 0)),
        ("\n\nx\n", "gUG", "\n\nX\n", (0, 0)),
        ("\n\nx", "3gUU", "\n\nX", (0, 0)),
        ("aB\n\n\nc\n", "VG~", "Ab\n\n\nC\n", (0, 0)),
        ("aB\n\n", "Gg~gg", "Ab\n\n", (0, 0)),
    ] {
        let mut vim = on(text);
        typed(&mut vim, keys);
        assert_eq!(vim.text(), after, "{text:?} {keys}");
        assert_eq!(vim.position(), position, "{text:?} {keys}");
    }
}

#[test]
fn a_case_change_never_replaces_the_newline_around_its_lines() {
    for (text, keys, at, len) in
        [("abc\nx", "jgUU", 4, 1), ("\nabc\n", "gUj", 0, 4)]
    {
        let mut vim = on(text);
        let changes = edits(&mut vim, keys);
        assert_eq!((changes[0].at, changes[0].len), (at, len), "{keys}");
        assert_eq!(changes.len(), 1);
    }
    assert_eq!(edits(&mut on("abc\n\nx\n"), "jgUU").len(), 0);
}

#[test]
fn joining_onto_an_empty_line_adds_no_space() {
    for (text, keys, after, position) in [
        ("\nabc\n", "J", "abc\n", (0, 0)),
        ("\n  abc\nx\n", "3J", "abc x\n", (0, 3)),
        ("\n\nx\n", "J.", "x\n", (0, 0)),
        ("abc\n\nx\n", "jVJ", "abc\nx\n", (1, 0)),
    ] {
        let mut vim = on(text);
        typed(&mut vim, keys);
        assert_eq!(vim.text(), after, "{text:?} {keys}");
        assert_eq!(vim.position(), position, "{text:?} {keys}");
    }
}

/// What `iw` and `iW` reach from an empty last line, and `aw` and `aW`
/// do not: back to the last character of the line before.
#[test]
fn a_word_on_an_empty_last_line_reaches_back_over_its_newline() {
    for (text, keys, after, position, taken) in [
        ("abc\n\n", "d#", "ab\n", (0, 1), "c\n"),
        ("abc\n\n", "v#d", "ab\n", (0, 1), "c\n"),
        ("abc\n\n", "V#d", "ab\n", (0, 1), "c\n"),
        ("abc\n\n", "v#<Esc>x", "ab\n\n", (0, 1), "c"),
        ("ab c\n\n", "<C-v>#U", "AB C\n\n", (0, 0), ""),
        ("abc\n\n", "y#", "abc\n\n", (0, 2), "c\n"),
        ("abc\n\n", "c#X<Esc>", "abX\n", (0, 2), "c\n"),
        ("abc\n\n", ">#", "\tabc\n\n", (0, 0), ""),
        ("\tabc\n\n", "<lt>#", "abc\n\n", (0, 0), ""),
        ("abc\n\n", "gU#", "abC\n\n", (0, 2), ""),
        ("aBC\n\n", "gu#", "aBc\n\n", (0, 2), ""),
        ("abc\n\n", "g~#.", "ABc\n\n", (0, 0), ""),
        ("abc\n\n\n", "d#", "abc\n", (0, 0), "\n\n"),
        ("abc\n\n\n", "d2#", "abc\n\n\n", (2, 0), ""),
        ("abc\n\n\n", "kd#", "abc\n\n\n", (1, 0), ""),
        ("\n", "gU#", "\n", (0, 0), ""),
    ] {
        for object in ["iw", "iW"] {
            let keys = keys.replace('#', object);
            let mut vim = on(text);
            typed(&mut vim, &format!("G{keys}"));
            assert_eq!(vim.text(), after, "{text:?} {keys}");
            assert_eq!(vim.position(), position, "{text:?} {keys}");
            assert_eq!(vim.stored('"'), taken, "{text:?} {keys}");
        }
    }
    for op in ["d", "y", "c", ">", "<lt>", "gU", "gu", "g~"] {
        for object in ["aw", "aW"] {
            let mut vim = on("abc\n\n");
            typed(&mut vim, &format!("G{op}{object}"));
            assert_eq!(vim.text(), "abc\n\n", "{op}{object}");
            assert_eq!(vim.position(), (1, 0), "{op}{object}");
        }
    }
}

#[test]
fn a_word_selected_from_whole_lines_is_characters() {
    for (text, keys, after) in [
        ("ab cd\n", "Viwd", " cd\n"),
        ("ab cd\n", "Vawd", "cd\n"),
        ("ab\ncd e\nf\n", "Vjiwd", " e\nf\n"),
        ("ab cde\n", "wlviwd", "ab \n"),
        ("foo\n bar\n", "vlliwd", "bar\n"),
        ("aB\n\ncd\n", "vllawd", "\n"),
    ] {
        let mut vim = on(text);
        typed(&mut vim, keys);
        assert_eq!(vim.text(), after, "{keys}");
    }
    // nvim: past the last word of the text, the lines stay.
    let mut vim = on("abc\n");
    typed(&mut vim, "Vlliwd");
    assert_eq!(vim.stored('"'), "abc\n");
}

#[test]
fn guw_lowers_capitals() {
    let mut vim = on("aB CD\nEF\n");
    typed(&mut vim, "wguwjguu");
    assert_eq!(vim.text(), "aB cd\nef\n");
}

#[test]
fn an_operator_before_gv_takes_the_last_selection() {
    for (keys, after, position) in [
        ("vly<Esc>$dgv", "c def\nghi\n", (0, 0)),
        ("vly<Esc>jcgvX<Esc>", "Xc def\nghi\n", (0, 0)),
        ("vly<Esc>jgUgv", "ABc def\nghi\n", (0, 0)),
        ("vly<Esc>$ygvP", "ababc def\nghi\n", (0, 1)),
        ("vly<Esc>j3>gv", "\t\t\tabc def\nghi\n", (0, 0)),
        ("<C-v>jly<Esc>Gdgv", "c def\ni\n", (0, 0)),
        ("vy<Esc>wdgvj.", "c def\nghi\n", (0, 0)),
        // With nothing to select, the operator waits no longer.
        ("dgvw", "abc def\nghi\n", (0, 4)),
    ] {
        let mut vim = on("abc def\nghi\n");
        typed(&mut vim, keys);
        assert_eq!(vim.text(), after, "{keys}");
        assert_eq!(vim.position(), position, "{keys}");
    }
}

#[test]
fn a_range_of_a_lone_quote_is_no_mark() {
    let mut vim = on("abc\nx\n");
    typed(&mut vim, "j:'<CR>");
    assert_eq!((vim.text(), vim.position()), ("abc\nx\n", (1, 0)));
    typed(&mut vim, "x");
    assert_eq!(vim.text(), "abc\n\n");
}
