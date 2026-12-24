//! The fold keys while a selection stands, as Neovim has them.
mod common;

use common::host::Host;
use common::{Vim, typed};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::notation;
use reovim_plugin_vim::{Mode, Visual};

const TEXT: &str = "a1 x\nb2 {{{\nc3 {{{\nd4 in\ne5 }}}\nf6 }}}\n\
                    g7 {{{\nh8 }}}\ni9 end";
const ALL: Lines = &[(2, 6), (3, 5), (7, 8)];
const LINE: Mode = Mode::Visual(Visual::Line);
const CHAR: Mode = Mode::Visual(Visual::Char);
const BLOCK: Mode = Mode::Visual(Visual::Block);

type Lines = &'static [(u64, u64)];

/// Types `keys` from the text's first line.
fn after(text: &str, keys: &str) -> Vim {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, text.as_bytes(), 24, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    typed(&mut vim, keys);
    vim
}

/// The same with a host, which feeds what `.` and a macro type.
fn hosted(text: &str, keys: &str) -> Vim {
    let mut host = Host::with(after(text, ""), text);
    for key in notation::keys(keys).unwrap() {
        host.typed(key);
    }
    host.vim
}

/// The lines of the folds closed in `vim`.
fn closed(vim: &Vim) -> Vec<(u64, u64)> {
    let folds = vim.window_folds(Rd(1)).unwrap().1;
    folds.iter().map(|v| (v.line + 1, v.line + v.lines)).collect()
}

/// The keys, the mode they leave, the cursor's line and column, and the
/// folds closed.
#[test]
fn a_fold_key_in_a_selection_does_what_neovim_does() {
    let rows: &[(&str, Mode, (usize, usize), Lines)] = &[
        ("VzM", LINE, (1, 0), ALL),
        ("3GVzM", LINE, (6, 6), ALL),
        ("zM3GvzR", CHAR, (6, 6), &[]),
        ("4Gvza", CHAR, (5, 6), &[(3, 5)]),
        ("4GV2za", LINE, (6, 6), &[(2, 6), (3, 5)]),
        ("zM2GVza", LINE, (6, 6), &[(3, 5), (7, 8)]),
        ("zM2GVzv", LINE, (6, 6), &[(3, 5), (7, 8)]),
        ("lvzj", CHAR, (2, 0), &[]),
        ("<C-v>2zj", BLOCK, (3, 0), &[]),
        ("9GV2zk", LINE, (6, 0), &[]),
        // One level at every line, no count, and the selection ends.
        ("zMVGzo", Mode::Normal, (1, 0), &[(3, 5)]),
        ("zMVG3zo", Mode::Normal, (1, 0), &[(3, 5)]),
        ("zMGvggzogvzo", Mode::Normal, (1, 0), &[]),
        ("VGzc", Mode::Normal, (1, 0), &[(2, 6), (7, 8)]),
        ("4GVjzc", Mode::Normal, (4, 0), &[(3, 5)]),
        ("4GVj2zc", Mode::Normal, (4, 0), &[(3, 5)]),
        ("4GVjjzc", Mode::Normal, (4, 0), &[(2, 6), (3, 5)]),
        ("zM2Gvzc", Mode::Normal, (2, 0), ALL),
        ("Vzo", Mode::Normal, (1, 0), &[]),
        // Every level at every line.
        ("zMVGzO", Mode::Normal, (1, 0), &[]),
        ("zMVzO", Mode::Normal, (1, 0), ALL),
        ("zM2GvzO", Mode::Normal, (2, 0), &[(7, 8)]),
        ("3Gzc2GVzO", Mode::Normal, (2, 0), &[(3, 5)]),
        ("3Gzc1GVGzO", Mode::Normal, (1, 0), &[]),
        ("7GVzC", Mode::Normal, (7, 0), &[(7, 8)]),
        ("VGzC", Mode::Normal, (1, 0), ALL),
        ("4GllvjzC", Mode::Normal, (4, 2), &[(2, 6), (3, 5)]),
        ("4Gll<C-v>jzC", Mode::Normal, (4, 2), &[(2, 6), (3, 5)]),
        // To the edge of the fold, which the selection grows to.
        ("4Glv[z", CHAR, (3, 0), &[]),
        ("4GlV]z", LINE, (5, 0), &[]),
        ("4Gl<C-v>2]z", BLOCK, (6, 0), &[]),
        ("9Gv[z", CHAR, (9, 0), &[]),
        // The cursor goes where the lines, the text or the block begin.
        ("4GllVjzc", Mode::Normal, (4, 0), &[(3, 5)]),
        ("4GllVjzoj", Mode::Normal, (5, 0), &[]),
        ("4G3lVhhzo", Mode::Normal, (4, 0), &[]),
        ("5GllVkzo", Mode::Normal, (4, 2), &[]),
        ("5G5lVkzoj", Mode::Normal, (5, 5), &[]),
        ("4Gllvjzo", Mode::Normal, (4, 2), &[]),
        ("4Gll<C-v>jhzo", Mode::Normal, (4, 1), &[]),
    ];
    for &(keys, mode, at, left) in rows {
        let vim = after(TEXT, keys);
        assert_eq!(vim.mode(), mode, "{keys}");
        let (line, column) = vim.position();
        assert_eq!((line + 1, column), at, "{keys}");
        assert_eq!(closed(&vim), left, "{keys}");
        assert_eq!(vim.text(), TEXT, "{keys}");
    }
}

/// The same without a selection.
#[test]
fn a_fold_key_in_normal_mode_does_what_neovim_does() {
    let both = &[(2, 6), (3, 5)];
    let rows: &[(&str, (usize, usize), Lines)] = &[
        ("zM4GzO", (4, 0), &[(7, 8)]),
        ("zM2G3zO", (2, 0), &[(7, 8)]),
        ("zMzO", (1, 0), ALL),
        ("3Gzc2GzO", (2, 0), &[(3, 5)]),
        ("4GzC", (4, 0), both),
        ("4G2zC", (4, 0), both),
        ("4GlzM<BS>", (4, 0), &[(7, 8)]),
        ("4GzCzo", (4, 0), &[(3, 5)]),
        ("2GzC", (2, 0), &[(2, 6)]),
        ("4GzC2G.", (2, 0), both),
        ("4Gl[z", (3, 0), &[]),
        ("4Gl2[z", (2, 0), &[]),
        ("4Gl9]z", (6, 0), &[]),
        ("3Gl[z", (2, 0), &[]),
        ("5Gl]z", (6, 0), &[]),
        ("6Gl]z", (6, 1), &[]),
        ("2Gl[z", (2, 1), &[]),
        ("7Gl]z", (8, 0), &[]),
        // The cell j aims at is kept, and the place it came from.
        ("4Gl[zj", (4, 1), &[]),
        ("4Gl[z``", (4, 1), &[]),
        ("4Gl]z<C-o>", (4, 1), &[]),
        // One that is closed has no lines to go to.
        ("3Gzc[z", (2, 0), &[(3, 5)]),
        ("3Gzc]z", (6, 0), &[(3, 5)]),
        ("zM2G]z", (2, 0), ALL),
        ("zM4G[z", (4, 0), ALL),
    ];
    for &(keys, at, left) in rows {
        let vim = hosted(TEXT, keys);
        let (line, column) = vim.position();
        assert_eq!((line + 1, column), at, "{keys}");
        assert_eq!(closed(&vim), left, "{keys}");
        assert_eq!(vim.text(), TEXT, "{keys}");
    }
}

/// `[z` and `]z` for an operator: chars, up to the edge's first column.
#[test]
fn an_operator_takes_the_text_to_a_folds_edge() {
    let rows = [
        ("4Gl2d]z", &[(4, "d"), (5, "f6 }}}")][..]),
        ("4Gld]z", &[(4, "d"), (5, "e5 }}}")]),
        ("4Gld[z", &[(2, "b2 {{{"), (3, "4 in")]),
        ("4Glc]zQ<Esc>", &[(4, "dQ"), (5, "e5 }}}")]),
        ("4GlgU]z", &[(4, "d4 IN")]),
        ("4Gl>]z", &[(4, "\td4 in"), (5, "e5 }}}")]),
        ("2Gd[z", &[(2, "b2 {{{"), (3, "c3 {{{")]),
        ("9Gd]z", &[(9, "i9 end")]),
        // A macro ends where there is nowhere to go.
        ("9Gqa[zrXq4G@a", &[(3, "X3 {{{"), (4, "d4 in")]),
        ("1GqazOrXq2G@a", &[(1, "X1 x"), (2, "X2 {{{")]),
    ];
    for (keys, lines) in rows {
        let vim = hosted(TEXT, keys);
        for &(line, text) in lines {
            assert_eq!(vim.text().lines().nth(line - 1), Some(text), "{keys}");
        }
    }
}

/// The end of a last line with no newline is in the fold it ends.
#[test]
fn a_selection_to_the_texts_end_reaches_the_last_fold() {
    let text = "a\nb {{{\nc }}}";
    for keys in ["zMGVza", "zMVGzo", "zMGvzo", "zMGVzv"] {
        assert_eq!(closed(&after(text, keys)), [], "{keys}");
    }
    assert_eq!(closed(&after(text, "Gv$o$zc")), [(2, 3)]);
}

/// The lines of a closed fold are one to `zo`, the inner one's among them.
#[test]
fn folds_closed_at_one_line_open_once() {
    let text = "a {{{ {{{\nb\nc }}}\nd {{{\ne }}}\nf }}}\ng";
    assert_eq!(closed(&after(text, "zMVGzo")), [(1, 3), (4, 5)]);
}

/// The selection's low end was after its line's last char.
#[test]
fn the_next_x_takes_the_last_char_of_the_line() {
    let vim = after(TEXT, "5G$vkzox");
    assert_eq!(vim.text().lines().nth(3), Some("d4 i"));
}

#[test]
fn a_fold_key_in_a_selection_is_not_what_a_dot_repeats() {
    let vim = after(TEXT, "x3GVzo.");
    assert_eq!(vim.text().lines().nth(2), Some("3 {{{"));
}

/// `.` types a fold key again, unless it failed, and takes no more lines
/// for a fold that closes. Where one fails, a `.` or a macro ends.
#[test]
fn a_dot_and_a_macro_take_a_fold_key_as_neovim_does() {
    const OPEN: &str = "a\nb {{{\nc\nd }}}\ne\nf {{{\ng\nh }}}\ni";
    // The keys, and of each line left its first char.
    for (keys, left) in [
        // `zj` and `zk` with nowhere to go.
        ("8GVzjd5G.", "abcdfgi"),
        ("1GVzjdG.", "cdefghi"),
        ("1GqaVzjrXqG@a", "XXcdefghi"),
        ("1GqazjrXqG@a", "aXcdefghi"),
        ("5GqaVzkrXq1G@a", "abcXXfghi"),
        // A fold that closes.
        ("GVzad2G.", "acdefgh"),
        ("GVzMd2G0.", "acdefgh"),
        // One closed where the selection starts is taken whole.
        ("GVzMd2G.", "aefgh"),
        ("1GVzjrX6Gzc5G.", "XXcdXXghi"),
        ("GqaVzarXq2G@a", "aXXXefghX"),
        // `zo` where no fold is closed, and where there is none.
        ("2GqaVzorXq7G@a", "aXcdefXhi"),
        ("2GqazorXq7G@a", "aXcdefXhi"),
        ("1GqaVzorXq9G@a", "Xbcdefghi"),
        // In Normal mode they are no part of the next change.
        ("1Gzjdd1G.", "cdefghi"),
        ("2GztddG.", "acdefgh"),
    ] {
        let vim = hosted(OPEN, keys);
        let first = |line: &str| line.chars().next();
        let lines: String = vim.text().lines().filter_map(first).collect();
        assert_eq!(lines, left, "{keys}");
    }
}

/// The column after `.` too, which a closed fold does not take.
#[test]
fn a_dot_keeps_its_own_column_in_a_fold_it_closed() {
    let text = "  ab\n  c {{{\n  de\n  f }}}\n";
    assert_eq!(hosted(text, "vlzM<lt>3G0.").position(), (2, 1));
}

/// A fold key keeps the column the cursor wants, in both modes, but `zM`
/// keeps none except the line's end, and `zo` and `zc` over a selection
/// leave the start of a fold that is closed.
#[test]
fn a_fold_key_keeps_the_wanted_column_where_neovim_does() {
    let ends = |keys: &str| {
        let up = after(TEXT, &format!("{keys}gg")).position();
        (up, after(TEXT, &format!("{keys}G")).position())
    };
    let rows =
        [("", "coavRjk", 3), ("", "M", 0), ("v", "oavRjk", 3), ("v", "cM", 0)];
    for (mode, all, column) in rows {
        for key in all.chars() {
            let open = format!("2G3l{mode}z{key}");
            assert_eq!(ends(&open), ((0, column), (8, column)), "{open}");
            let shut = format!("zM{open}");
            assert_eq!(ends(&shut), ((0, column), (8, column)), "{shut}");
        }
    }
    assert_eq!(after(TEXT, "2G$zMG").position(), (8, 5));
}

/// Whole lines put over a block go beside the cursor's row, as in Neovim. The
/// closed folds are still of the text before when the block is taken out:
/// their ends were a few bytes on, in another line or inside a letter.
#[test]
fn lines_put_over_a_block_go_beside_the_cursors_row() {
    let long = "}\\(\n\ta\n\tb\n{{{\n界";
    let text = "ab\n\tc\n\td\nefgh\n界gh\n";
    for (text, keys, left, line) in [
        (
            long,
            "<C-v>A<CR><Esc><C-v>c<CR><Esc>:2,3d<CR><C-v>jlp",
            "}\na\nb\n\n\n(\n界",
            4,
        ),
        (text, "yyj<C-v>p", "ab\n\n\nab\nefgh\n界gh\n", 3),
        (text, "yyj<C-v>jlp", "ab\nc\nd\n\nab\n界gh\n", 4),
        (text, "yyj<C-v>j2p", "ab\nc\nd\n\nab\nab\n界gh\n", 4),
        (text, "yyj<C-v>jlpu", text, 1),
        (text, "yyG<C-v>kkp", "ab\nc\nab\nd\n\n\n", 2),
        (text, "yyj<C-v>jP", "ab\nab\nc\nd\n\n界gh\n", 1),
    ] {
        let mut vim = Vim::default();
        vim.opened(Rd(20), None, text.as_bytes(), 24, 0, None);
        vim.bind_window(Rd(1)).unwrap();
        vim.set("foldmethod=indent foldlevel=0");
        while vim.advance_folds(Rd(1)).unwrap().pending {}
        let mut host = Host::with(vim, text);
        for key in notation::keys(keys).unwrap() {
            host.typed(key);
        }
        let at = host.vim.position();
        assert_eq!((host.vim.text(), at), (left, (line, 0)), "{keys}");
    }
}
