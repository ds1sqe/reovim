//! Counts over composed and wide letters, tabs and Hangul, at both ends of
//! a line and over line ends, and what Neovim 0.13.0 leaves.
mod common;

use common::host::check;

#[test]
fn a_count_of_chars_stops_and_crosses_lines_as_nvim_does() {
    check(
        "e\u{301}a\u{301}b|界\t한x|\ta\u{301}|y",
        &[
            ("3l", "e\u{301}a\u{301}b|界\t한x|\ta\u{301}|y", (0, 4), ""),
            ("99l", "e\u{301}a\u{301}b|界\t한x|\ta\u{301}|y", (0, 4), ""),
            ("$2h", "e\u{301}a\u{301}b|界\t한x|\ta\u{301}|y", (0, 0), ""),
            ("$99h", "e\u{301}a\u{301}b|界\t한x|\ta\u{301}|y", (0, 0), ""),
            ("2x", "b|界\t한x|\ta\u{301}|y", (0, 0), "e\u{301}a\u{301}"),
            ("99x", "|界\t한x|\ta\u{301}|y", (0, 0), "e\u{301}a\u{301}b"),
            ("$2X", "b|界\t한x|\ta\u{301}|y", (0, 0), "e\u{301}a\u{301}"),
            ("$99X", "b|界\t한x|\ta\u{301}|y", (0, 0), "e\u{301}a\u{301}"),
            ("2~", "E\u{301}A\u{301}b|界\t한x|\ta\u{301}|y", (0, 4), ""),
            ("99~", "E\u{301}A\u{301}B|界\t한x|\ta\u{301}|y", (0, 4), ""),
            ("3rZ", "ZZZ|界\t한x|\ta\u{301}|y", (0, 2), ""),
            ("2sQ<Esc>", "Qb|界\t한x|\ta\u{301}|y", (0, 0), "e\u{301}a\u{301}"),
            ("j$2h", "e\u{301}a\u{301}b|界\t한x|\ta\u{301}|y", (1, 1), ""),
            ("jj$99h", "e\u{301}a\u{301}b|界\t한x|\ta\u{301}|y", (2, 0), ""),
            ("j02<BS>", "e\u{301}a\u{301}b|界\t한x|\ta\u{301}|y", (0, 2), ""),
            ("G099<BS>", "e\u{301}a\u{301}b|界\t한x|\ta\u{301}|y", (0, 0), ""),
            ("jj$3<BS>", "e\u{301}a\u{301}b|界\t한x|\ta\u{301}|y", (1, 2), ""),
            ("j$3d<BS>", "e\u{301}a\u{301}b|x|\ta\u{301}|y", (1, 0), "界\t한"),
            (
                "jj0v3<BS>x",
                "e\u{301}a\u{301}b|界\ta\u{301}|y",
                (1, 2),
                "한x|\t",
            ),
            ("v99lx", "界\t한x|\ta\u{301}|y", (0, 0), "e\u{301}a\u{301}b"),
        ],
    );
}

#[test]
fn l_stays_on_a_line_of_nothing_but_marks() {
    let text = "\u{301}\u{301}|b|\u{301}\u{301}\u{301}";
    let rows = [("l", 0), ("3l", 0), ("G2l", 2)];
    check(text, &rows.map(|(keys, line)| (keys, text, (line, 0), "")));
}
