//! Moves inside an insert that has more to do when it ends: the rows of
//! a block, and the indent `o` copied. As Neovim 0.13.0; `|` ends a line.
mod common;

use common::host::{Host, check};
use reovim_plugin_vim::notation::keys;

#[test]
fn a_block_insert_moved_in_still_copies_what_was_typed() {
    check(
        "  abc|  cde|ef",
        &[
            ("$h<C-v>jIx<Home><Esc>", "  axbc|  cxde|ef", (0, 3), ""),
            ("$h<C-v>jIxyz<Left><Esc>", "  axyzbc|  cxyzde|ef", (0, 3), ""),
            ("$h<C-v>jIx<Left>y<Esc>", "  ayxbc|  cyxde|ef", (0, 3), ""),
            ("$h<C-v>jIx<End><Esc>", "  axbc|  cxde|ef", (0, 3), ""),
            ("$h<C-v>jIx<Right><Esc>", "  axbc|  cxde|ef", (0, 3), ""),
            ("$h<C-v>jAx<Left><Esc>", "  abxc|  cdxe|ef", (0, 3), ""),
            ("$h<C-v>jAxy<Left>z<Esc>", "  abxzyc|  cdxzye|ef", (0, 3), ""),
            ("$h<C-v>j$Ax<Left>y<Esc>", "  abcyx|  cdeyx|ef", (0, 3), ""),
            ("$h<C-v>jcx<Left><Esc>", "  axc|  cxe|ef", (0, 2), "b|d"),
            ("$h<C-v>jcxy<Left>z<Esc>", "  axzyc|  cxzye|ef", (0, 4), "b|d"),
            ("$h<C-v>jcx<Down><Esc>", "  axc|  cxe|ef", (1, 3), "b|d"),
            ("$h<C-v>jIx<Left><Esc>.", "  axxbc|  cxxde|ef", (0, 3), ""),
            ("$h<C-v>jIx<Left>y<Esc>u", "  axbc|  cde|ef", (0, 3), ""),
        ],
    );
}

#[test]
fn a_block_insert_goes_on_where_the_typing_did() {
    check(
        "  abcd efg|  hijk lmn|xy|  opqr stu",
        &[
            (
                "$hhh<C-v>jIx<Home>yz<Esc>",
                "yz  abcdx efg|  hijkcdx lmn|xy|  opqr stu",
                (0, 0),
                "",
            ),
            (
                "$hhh<C-v>jIx<Right>y<Esc>",
                "  abcdx yefg|  hijkx  lmn|xy|  opqr stu",
                (0, 6),
                "",
            ),
            (
                "$hhh<C-v>jIxy<Left><BS><Esc>",
                "  abcdy efg|  hijky lmn|xy|  opqr stu",
                (0, 6),
                "",
            ),
            (
                "$hhhh<C-v>lljA<Left>x<Esc>",
                "  abcd xefg|  hijk lemn|xy|  opqr stu",
                (0, 5),
                "",
            ),
            (
                "$hhhh<C-v>lljjjA<Left>x<Esc>",
                "  abcd xefg|  hijk lemn|xy      e|  opqr setu",
                (0, 5),
                "",
            ),
            (
                "$hhhh<C-v>jA<Left>x<Esc>",
                "  abcxd efg|  hijxk lmn|xy|  opqr stu",
                (0, 5),
                "",
            ),
            (
                "$hhhh<C-v>lljjjAx<Home>y<Esc>",
                "y  abcd exfg|y   hijk lmn|y xy|y   opqr stu",
                (0, 0),
                "",
            ),
            (
                "$hhhh<C-v>lljjjIx<Right>y<Esc>",
                "  abcxdy efg|  hijxdk lmn|xy|  opqxdr stu",
                (0, 5),
                "",
            ),
            (
                "$hhh<C-v>j$Ax<Home>y<Esc>",
                "y  abcd efgx|  hijk lmn|xy|  opqr stu",
                (0, 0),
                "",
            ),
        ],
    );
}

#[test]
fn a_block_insert_left_for_another_line_copies_nothing() {
    check(
        "  abcd efg|  hijk lmn|xy",
        &[
            ("$h<C-v>jIx<Down><Esc>", "  abcd exfg|  hijk lmn|xy", (1, 8), ""),
            (
                "$h<C-v>jIx<Down>y<Esc>",
                "  abcd exfg|  hijk lmyn|xy",
                (1, 9),
                "",
            ),
            (
                "$h<C-v>jIx<Up>y<Esc>",
                "  abcd exyfg|  hijk lxymn|xy",
                (0, 8),
                "",
            ),
            (
                "j$h<C-v>jIx<Up>y<Down><Esc>",
                "  aybcd efg|  xhijk lmn|xyx",
                (1, 2),
                "",
            ),
            (
                "j$h<C-v>jIx<Up>y<Down>z<Esc>",
                "  aybcd efg|  xhzijk lmn|xyxh",
                (1, 2),
                "",
            ),
        ],
    );
}

#[test]
fn a_block_change_left_for_a_row_below_keeps_the_cursor_there() {
    check(
        "  abc|  cde|  efg|  hij",
        &[
            (
                "$h<C-v>jjcx<Down><Down><Esc>",
                "  axc|  cxe|  exg|  hij",
                (2, 3),
                "b|d|f",
            ),
            (
                "$h<C-v>jjcx<Down><Down><Down>y<Esc>",
                "  axc|  cxe|  exg|  hiyj",
                (3, 4),
                "b|d|f",
            ),
            (
                "$h<C-v>jcx<Down><Down>yz<Esc>",
                "  axc|  cxe|  efyzg|  hij",
                (2, 5),
                "b|d",
            ),
        ],
    );
}

#[test]
fn an_indent_goes_when_the_cursor_leaves_its_line() {
    check(
        "  ab|  cd|ef",
        &[
            ("o<Up><Esc>", "  ab||  cd|ef", (0, 1), ""),
            ("o<Up>x<Esc>", "  xab||  cd|ef", (0, 2), ""),
            ("o<Down><Esc>", "  ab||  cd|ef", (2, 1), ""),
            ("o<Right><Esc>", "  ab||  cd|ef", (1, 0), ""),
            ("o<Left><Esc>", "  ab|  |  cd|ef", (1, 0), ""),
            ("o<Home>x<Esc>", "  ab|x  |  cd|ef", (1, 0), ""),
            ("o<End><Esc>", "  ab|  |  cd|ef", (1, 1), ""),
            ("O<Up><Esc>", "|  ab|  cd|ef", (0, 0), ""),
            ("O<Down>x<Esc>", "|  xab|  cd|ef", (1, 2), ""),
            ("o<Up>x<Esc>u", "  ab||  cd|ef", (0, 2), ""),
            ("o<Up>x<Esc>uu", "  ab|  cd|ef", (0, 0), ""),
            ("A<CR><Up><Esc>", "  ab||  cd|ef", (0, 1), ""),
            ("cc<Up>x<Esc>", "  x|  cd|ef", (0, 2), "  ab"),
            ("S<Down>x<Esc>", "|  xcd|ef", (1, 2), "  ab"),
            ("o<CR><Up><Esc>", "  ab|||  cd|ef", (1, 0), ""),
            ("ox<Up><Esc>", "  ab|  x|  cd|ef", (0, 2), ""),
        ],
    );
}

#[test]
fn a_block_insert_with_enter_leaves_no_indent_behind() {
    check(
        "ab|  cdef|gh",
        &[
            ("jlll<C-v>Ax<CR><Esc>GoQ<Esc>", "ab|  cdx|  ef|gh|Q", (4, 0), ""),
            ("jlll<C-v>cx<CR><Esc>GoQ<Esc>", "ab|  cx|  ef|gh|Q", (4, 0), "d"),
        ],
    );
}

/// As typed in a terminal: Neovim fed keys by a script differs. Once text
/// was typed, a move further right does not take the other rows along.
#[test]
fn text_typed_after_a_move_goes_from_the_blocks_column() {
    check(
        "abcd|defghijk",
        &[
            ("l<C-v>jIx<Right>y<Esc>", "axbycd|dxbefghijk", (0, 1), ""),
            ("<C-v>jIxy<Right>z<Esc>", "xyazbcd|xyadefghijk", (0, 0), ""),
            ("<C-v>jIx<End>y<Esc>", "xabcdy|xadefghijk", (0, 0), ""),
            ("l<C-v>jIx<Left>y<Esc>", "ayxbcd|dyxefghijk", (0, 1), ""),
            (
                "l<C-v>jIx<Right>y<Left><Left>z<Esc>",
                "axzbycd|dxzbefghijk",
                (0, 1),
                "",
            ),
            ("l<C-v>jAx<Left><Left>y<Esc>", "aybxcd|dybefghijk", (0, 1), ""),
            ("l<C-v>jAx<End>y<Esc>", "abxcdy|dexcfghijk", (0, 1), ""),
            (
                "l<C-v>jIx<Right>y<Home>z<Esc>",
                "zaxbycd|daxbefghijk",
                (0, 1),
                "",
            ),
            (
                "ll<C-v>jIx<Right>y<Left><Left><Left><Left>zw<Esc>",
                "azwbxcyd|dewbxcfghijk",
                (0, 2),
                "",
            ),
        ],
    );
    check(
        "let_a = 1|let_long_name = 2",
        &[
            (
                "<C-v>jI//<End>.<Esc>",
                "//let_a = 1.|//llet_long_name = 2",
                (0, 0),
                "",
            ),
            (
                "<C-v>jI//<End>.<Esc>u",
                "//let_a = 1|let_long_name = 2",
                (0, 10),
                "",
            ),
            (
                "<C-v>jI//<Right><Right><Right>.<Esc>",
                "//let._a = 1|//llet_long_name = 2",
                (0, 0),
                "",
            ),
        ],
    );
}

#[test]
fn a_move_before_any_text_takes_the_other_rows_along() {
    check(
        "abcd|defghijk",
        &[
            ("l<C-v>jI<Right>y<Esc>", "abycd|deyfghijk", (0, 2), ""),
            ("<C-v>jI<End>yz<Esc>", "abcdyz|defgyzhijk", (0, 4), ""),
            ("l<C-v>jI<Left>y<Esc>", "yabcd|daefghijk", (0, 0), ""),
            ("l<C-v>jI<Right>y<Right>z<Esc>", "abyczd|deycfghijk", (0, 2), ""),
        ],
    );
    check(
        "abcd|ab||abcdef",
        &[
            ("<C-v>jjjI<End>yz<Esc>", "abcdyz|ab||abcdyzef", (0, 4), ""),
            ("<C-v>jjjI<End>.<Esc>", "abcd.|ab||abcd.ef", (0, 4), ""),
        ],
    );
}

/// `I` stays at its column, and `A` goes as far left of the longest line.
#[test]
fn a_move_in_a_block_to_the_line_ends() {
    check(
        "abc|def|ghi",
        &[
            ("l<C-v>j$I<Right>q<Esc>", "abqc|dbef|ghi", (0, 1), ""),
            ("<C-v>j$Aéy<Home>q<Esc>", "qabcéy|def|ghi", (0, 0), ""),
            ("jll<C-v>j$Ax<Home>q<Esc>", "abc|qdefx|ghi", (1, 0), ""),
        ],
    );
    check(
        "abcd|defghijk|ab",
        &[
            (
                "l<C-v>jj$Iyz<Home>w<Esc>",
                "wayzbcd|dayzefghijk|aayzb",
                (0, 0),
                "",
            ),
            (
                "l<C-v>jj$Iyz<Home>w<Esc>x",
                "ayzbcd|dayzefghijk|aayzb",
                (0, 0),
                "w",
            ),
            (
                "l<C-v>jj$Iyz<Left><Left><Left>w<Esc>",
                "wayzbcd|dayzefghijk|aayzb",
                (0, 0),
                "",
            ),
            (
                "l<C-v>jj$Iyz<Right>w<Esc>",
                "ayzbwcd|dyzbefghijk|ayzbb",
                (0, 1),
                "",
            ),
        ],
    );
    check(
        "a|bcdef||gh ij",
        &[
            ("<C-v>jj$A<Left>q<Esc>", "qa|bcdeqf|q|gh ij", (0, 0), ""),
            ("<C-v>jj$Ax<Home>q<Esc>", "qax|bcdeqaf|qa|gh ij", (0, 0), ""),
            ("j<C-v>jj$A<Left><Left>q<Esc>", "a|bcdqef|q|gh qij", (1, 0), ""),
        ],
    );
}

#[test]
fn a_block_insert_with_text_typed_on_another_line_too() {
    check(
        "a|bcdef||gh_ij",
        &[(
            "jl<C-v>jjllA<Left>yz<Down><Right>yz<Up><Esc>",
            "a|bcdyzef|yz  ze|gh_izej",
            (1, 1),
            "",
        )],
    );
    check(
        "  ab|  efg|    hi",
        &[(
            "ll<C-v>j$Aw<Down><Down><Left>xyz<Left><Up><Up><Esc>",
            "  abw|  efgw|    xyzhi",
            (0, 2),
            "",
        )],
    );
}

#[test]
fn a_block_insert_moved_back_past_a_wide_char() {
    check(
        "界|ab",
        &[
            ("<C-v>jA<Home>x<Esc>", "x界|xab", (0, 0), ""),
            ("<C-v>jA<Home>x<Esc>u", "界|ab", (0, 0), ""),
        ],
    );
}

/// A change repeats nothing, so there the line ends count.
#[test]
fn down_after_end_keeps_the_column_when_a_count_repeats_the_insert() {
    check(
        "ab|abcd|abc",
        &[
            ("2i<End><Down>x<Esc>", "ab|abxcd|abc", (1, 2), ""),
            ("3A<End><Down>x<Esc>", "ab|abxcd|abc", (1, 2), ""),
            ("2o<End><Down>x<Esc>", "ab||xabcd|abc", (2, 0), ""),
            ("2R<End><Down>x<Esc>", "ab|abxd|abc", (1, 2), ""),
            ("2s<End><Down>x<Esc>", "|abcdx|abc", (1, 4), "ab"),
            ("c2l<End><Down>x<Esc>", "|abcdx|abc", (1, 4), "ab"),
            ("2i<Esc>i<End><Down>x<Esc>", "ab|abcdx|abc", (1, 4), ""),
            ("<C-v>j2A<End><Down>x<Esc>", "ab|abxcd|abc", (1, 2), ""),
        ],
    );
}

/// Not after a move, which ends the count. One with nowhere to go is none.
#[test]
fn a_move_ends_the_count_that_keeps_the_column_after_end() {
    check(
        "ab|abcd|abc|abcde",
        &[
            ("2i<Left><End><Down>x<Esc>", "ab|abxcd|abc|abcde", (1, 2), ""),
            ("l2i<Left><End><Down>x<Esc>", "ab|abcdx|abc|abcde", (1, 4), ""),
            ("2i<Right><End><Down>x<Esc>", "ab|abcdx|abc|abcde", (1, 4), ""),
            ("2i<End><End><Down>x<Esc>", "ab|abcdx|abc|abcde", (1, 4), ""),
            ("2i<Home><End><Down>x<Esc>", "ab|abcdx|abc|abcde", (1, 4), ""),
            ("2i<Up><End><Down>x<Esc>", "ab|abxcd|abc|abcde", (1, 2), ""),
            ("2i<Down><End><Down>x<Esc>", "ab|abcd|abcx|abcde", (2, 3), ""),
            ("2iy<End><Down>x<Esc>", "yab|abcxd|abc|abcde", (1, 3), ""),
            ("2iy<Left><End><Down>x<Esc>", "yab|abcdx|abc|abcde", (1, 4), ""),
            ("2A<Right><End><Down>x<Esc>", "ab|abxcd|abc|abcde", (1, 2), ""),
            ("2A<Left><End><Down>x<Esc>", "ab|abcdx|abc|abcde", (1, 4), ""),
            (
                "3o<End><Down><End><Down>x<Esc>",
                "ab||abcd|abcx|abcde",
                (3, 3),
                "",
            ),
            (
                "2i<End><Down><End><Down>x<Esc>",
                "ab|abcd|abcx|abcde",
                (2, 3),
                "",
            ),
            ("2i<End><Down><Down>x<Esc>", "ab|abcd|abxc|abcde", (2, 2), ""),
            ("2R<Left><End><Down>x<Esc>", "ab|abxd|abc|abcde", (1, 2), ""),
            ("l2R<Left><End><Down>x<Esc>", "ab|abcdx|abc|abcde", (1, 4), ""),
            ("2i<BS><End><Down>x<Esc>", "ab|abxcd|abc|abcde", (1, 2), ""),
            ("l2iy<BS><End><Down>x<Esc>", "ab|abxcd|abc|abcde", (1, 2), ""),
            ("2iy<CR><End><Down>x<Esc>", "y|ab|abxcd|abc|abcde", (2, 2), ""),
            (
                "<C-v>j2A<Left><End><Down>x<Esc>",
                "ab|abcdx|abc|abcde",
                (1, 4),
                "",
            ),
            (
                "<C-v>j2I<End><End><Down>x<Esc>",
                "ab|abcdx|abc|abcde",
                (1, 4),
                "",
            ),
            ("2i<Left><End><Down>x<Esc>.", "ab|abxcd|abcx|abcde", (2, 3), ""),
            ("G2i<Down><End><Up>x<Esc>", "ab|abcd|abcx|abcde", (2, 3), ""),
            ("G$2a<Right><End><Up>x<Esc>", "ab|abcd|abcx|abcde", (2, 3), ""),
            ("2i<Esc>2i<End><Down>x<Esc>", "ab|abxcd|abc|abcde", (1, 2), ""),
            (
                "l2i<Left><End><Down><Down>x<Esc>",
                "ab|abcd|abcx|abcde",
                (2, 3),
                "",
            ),
            ("2i<End><Down><Up>x<Esc>", "abx|abcd|abc|abcde", (0, 2), ""),
            (
                "l3iy<Left><Right><End><Down>x<Esc>",
                "ayb|abcdx|abc|abcde",
                (1, 4),
                "",
            ),
        ],
    );
}

#[test]
fn home_and_end_that_go_nowhere_still_end_the_undo_step() {
    check(
        "abc|def",
        &[
            ("o<Home>x<Esc>u", "abc||def", (1, 0), ""),
            ("O<Home>x<Esc>u", "|abc|def", (0, 0), ""),
            ("C<Home>x<Esc>u", "|def", (0, 0), "abc"),
            ("S<Home>x<Esc>u", "|def", (0, 0), "abc"),
            ("ciw<Home>x<Esc>u", "|def", (0, 0), "abc"),
            ("S<End>x<Esc>u", "|def", (0, 0), "abc"),
            ("S<Left>x<Esc>u", "abc|def", (0, 0), "abc"),
            ("i<Home>x<Esc>u", "abc|def", (0, 0), ""),
        ],
    );
}

#[test]
fn down_after_end_goes_to_the_end_of_the_next_line() {
    check(
        "ab|abcd|abc",
        &[
            ("i<End><Down>x<Esc>", "ab|abcdx|abc", (1, 4), ""),
            ("i<End><Down><Up>x<Esc>", "abx|abcd|abc", (0, 2), ""),
            ("i<End>y<Down>x<Esc>", "aby|abcxd|abc", (1, 3), ""),
            ("i<End><Down><Left><Down>x<Esc>", "ab|abcd|abcx", (2, 3), ""),
        ],
    );
}

/// Whatever is typed and wherever it moves, a copy ends with its line.
#[test]
fn a_copy_of_a_block_insert_never_goes_over_the_end_of_a_line() {
    let steps =
        ["xy", "é", "<End>", "<Home>", "<Left>", "<Right>", "<Down>", "<BS>"];
    let begins = ["<C-v>jI", "l<C-v>jI", "l<C-v>jA", "<C-v>j$A", "l<C-v>jc"];
    for n in 0..begins.len() * steps.len().pow(3) {
        let mut typed = String::from(begins[n % begins.len()]);
        let mut rest = n / begins.len();
        for _ in 0..3 {
            typed += steps[rest % steps.len()];
            rest /= steps.len();
        }
        let mut host = Host::new("abc\nlong line\nz\n");
        for key in keys(&(typed.clone() + "<Esc>")).unwrap() {
            host.typed(key);
        }
        // <BS> in the first column joins two lines.
        assert!(host.vim.text().lines().count() <= 3, "{typed}");
    }
}
