//! Text objects where the text around them runs out.
mod common;

use common::{on, typed};
use reovim_plugin_vim::{Mode, Visual};

/// Two paragraphs with blank lines before, between and after.
const TEXT: &str = "\nab\ncd\n\n  \nef\n\n";

/// `keys` on `text` leave `after`, the cursor at `position`.
fn check(text: &str, keys: &str, after: &str, position: (usize, usize)) {
    let mut vim = on(text);
    typed(&mut vim, keys);
    assert_eq!(vim.text(), after, "{text:?} {keys}");
    assert_eq!(vim.position(), position, "{text:?} {keys}");
}

/// `ap` from the last line of `text`, under every operator, with and
/// without a count, changes nothing at all.
fn refused(text: &str) {
    for keys in [
        "dap", "d2ap", "d9ap", "yap", "y2ap", "cap", "c2ap", "gUap", "gU2ap",
        ">ap", ">2ap",
    ] {
        let mut vim = on(text);
        typed(&mut vim, &format!("G0{keys}"));
        assert_eq!(vim.text(), text, "{keys}");
        assert_eq!(vim.position(), (vim.line_count() - 1, 0), "{keys}");
        assert_eq!(vim.stored('"'), "", "{keys}");
        assert_eq!(vim.mode(), Mode::Normal, "{keys}");
    }
}

#[test]
fn a_paragraph_on_the_last_blank_lines_is_none() {
    for text in ["abc\nx\n\n", "abc\nx\n  \n\n", "abc\nx\n\n  ", "\n", " \n\n"]
    {
        refused(text);
    }
}

#[test]
fn a_refused_paragraph_leaves_the_last_change_for_dot() {
    check("abc\nx\n\n", "xGdapgg.", "c\nx\n\n", (0, 0));
}

#[test]
fn a_paragraph_with_no_blank_line_after_takes_those_before() {
    for (text, keys, after, position) in [
        ("ab\n\n  \ncd\n", "Gdap", "ab\n", (0, 0)),
        ("ab\n\ncd\n", "Gdap.", "", (0, 0)),
        ("ab\n\ncd\n\nef\n", "3Gd2ap", "ab\n", (0, 0)),
        ("ab\n\ncd\n", "d2ap", "", (0, 0)),
        ("ab\n\ncd\n", "d3ap", "ab\n\ncd\n", (0, 0)),
        ("ab\n\ncd\n", "Gd2ip", "ab\n\ncd\n", (2, 0)),
        ("ab\n\ncd\n\n", "Gkdap", "ab\n\n", (1, 0)),
        ("ab\n\ncd\n", "2Gdap", "ab\n", (0, 0)),
        ("ab\n\ncd\n", "2Gd2ap", "ab\n\ncd\n", (1, 0)),
        ("ab\n\ncd\n\n", "Gdip", "ab\n\ncd\n", (2, 0)),
    ] {
        check(text, keys, after, position);
    }
}

/// `keys` select the lines `first` to `last` of `TEXT`, the cursor on
/// `line`, and leave the mode `kind`.
fn selects(keys: &str, kind: Visual, line: usize, lines: &str) {
    let mut vim = on(TEXT);
    typed(&mut vim, keys);
    assert_eq!(vim.mode(), Mode::Visual(kind), "{keys}");
    assert_eq!(vim.position(), (line, 0), "{keys}");
    typed(&mut vim, if kind == Visual::Line { "y" } else { "Vy" });
    assert_eq!(vim.stored('"'), lines, "{keys}");
}

#[test]
fn a_selection_grows_by_paragraphs_away_from_its_anchor() {
    use Visual::{Char, Line};
    for (keys, kind, line, lines) in [
        ("2Gvap", Line, 4, "ab\ncd\n\n  \n"),
        ("2Gvapap", Line, 6, "ab\ncd\n\n  \nef\n\n"),
        ("2Gvipip", Line, 4, "ab\ncd\n\n  \n"),
        ("2Gvipipip", Line, 5, "ab\ncd\n\n  \nef\n"),
        // Down from the cursor, never up past the anchor.
        ("3Gvjip", Char, 4, "cd\n\n  \n"),
        ("3GVjap", Line, 5, "cd\n\n  \nef\n"),
        // Up, when the cursor is the upper end.
        ("6Gvkip", Char, 3, "\n  \nef\n"),
        ("6GVkap", Line, 1, "ab\ncd\n\n  \nef\n"),
        ("4GVjoip", Line, 1, "ab\ncd\n\n  \n"),
        // `V` on a paragraph's first line grows, elsewhere it takes it.
        ("6GVip", Line, 6, "ef\n\n"),
        ("3GVip", Line, 2, "ab\ncd\n"),
        // Two runs of lines for each `ap`, and no more.
        ("1GVj2ap", Line, 6, TEXT),
    ] {
        selects(keys, kind, line, lines);
    }
}

#[test]
fn a_selection_grows_as_far_as_there_are_lines_and_rings() {
    for (keys, line, lines) in
        [("5GVj9ap", 6, "  \nef\n\n"), ("3GVk9ip", 0, "\nab\ncd\n")]
    {
        selects(keys, Visual::Line, line, lines);
        let mut vim = on(TEXT);
        typed(&mut vim, keys);
        assert!(vim.rung(), "{keys}");
    }
    // The blank run of the last `ap` may be missing.
    let mut vim = on(TEXT);
    typed(&mut vim, "3GVj2ip<Esc>5GVjap");
    assert_eq!(vim.position(), (6, 0));
    assert!(!vim.rung());
    typed(&mut vim, "<Esc>Gvap");
    assert_eq!(vim.mode(), Mode::Visual(Visual::Char));
    assert_eq!(vim.position(), (6, 0));
}

#[test]
fn a_selection_rings_only_when_it_moved_too_few_paragraphs() {
    for (keys, line, rings) in [
        ("1GVj2ap", 6, false),
        // One run short is the blank run an `ap` may lack.
        ("2GVj2ap", 6, false),
        ("2GVj3ap", 6, true),
        ("2GVj3ip", 6, false),
        ("2GVj4ip", 6, true),
        // Nowhere to go: the selection is as it was.
        ("6GVjap", 6, false),
        ("2GVk9ip", 0, false),
    ] {
        let mut vim = on(TEXT);
        typed(&mut vim, keys);
        assert_eq!(vim.position(), (line, 0), "{keys}");
        assert_eq!(vim.rung(), rings, "{keys}");
    }
}

#[test]
fn a_paragraph_keeps_the_column_of_an_anchor_on_its_first_line() {
    let mut vim = on("abc\n\nx\n");
    typed(&mut vim, "llvapvy");
    assert_eq!(vim.stored('"'), "c\n\n");
}

#[test]
fn a_word_never_takes_the_indent_or_the_line_before() {
    for (text, keys, after, position) in [
        ("  \nab\n", "2Gdaw", "  \n\n", (1, 0)),
        ("ab  \ncd\n", "2Gdaw", "ab  \n\n", (1, 0)),
        ("  ab\n", "$daw", "  \n", (0, 1)),
        ("  ab\n", "$daW", "  \n", (0, 1)),
        ("x .ab\n", "$daw", "x .\n", (0, 2)),
        ("x  ab\n", "$daw", "x\n", (0, 0)),
    ] {
        check(text, keys, after, position);
    }
}

#[test]
fn a_counted_line_end_on_the_last_line_is_none() {
    for (keys, after, position) in [
        ("G2D", "abc\nde\nfgh\n", (2, 0)),
        ("Gl9d$", "abc\nde\nfgh\n", (2, 1)),
        ("G2Cx", "abc\nde\ngh\n", (2, 0)),
        // From a line above, a count goes as far as there are lines.
        ("jl9D", "abc\nd\n", (1, 0)),
        // The end of the line is still what `k` wants.
        ("G2$k", "abc\nde\nfgh\n", (1, 1)),
    ] {
        check("abc\nde\nfgh\n", keys, after, position);
    }
}
