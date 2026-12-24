//! Where the cursor is after an undo or a redo of an insert, a put and
//! a join, as in Neovim 0.13.0. `|` ends a line.
mod common;

use common::host::check;
use common::{on, typed};

#[test]
fn an_undo_of_an_insert_goes_back_to_where_its_key_was_typed() {
    check(
        "abc|  cde|ijk",
        &[
            ("jllA!<Esc>u", "abc|  cde|ijk", (1, 2), ""),
            ("jllA!<Esc>u<C-r>", "abc|  cde!|ijk", (1, 2), ""),
            ("jlla!<Esc>u", "abc|  cde|ijk", (1, 2), ""),
            ("jlla!<Esc>u<C-r>", "abc|  c!de|ijk", (1, 2), ""),
            ("jlI!<Esc>u", "abc|  cde|ijk", (1, 1), ""),
            ("jlI!<Esc>u<C-r>", "abc|  !cde|ijk", (1, 1), ""),
            ("jlli!<Esc>u", "abc|  cde|ijk", (1, 2), ""),
            ("jlA!<CR>!<Esc>u", "abc|  cde|ijk", (1, 1), ""),
            ("jlA!<CR>!<Esc>1Gu<C-r>", "abc|  cde!|  !|ijk", (1, 1), ""),
            ("jlA<Up>?<Esc>u", "abc|  cde|ijk", (1, 1), ""),
            ("jlA!<Left>?<Esc>uu", "abc|  cde|ijk", (1, 1), ""),
            ("jlA<Esc>0ix<Esc>u", "abc|  cde|ijk", (1, 0), ""),
            ("jlAx<Esc>1G0.u", "abc|  cdex|ijk", (0, 0), ""),
            ("jlA!<BS><Esc>u<C-r>", "abc|  cde|ijk", (1, 1), ""),
        ],
    );
}

#[test]
fn an_undo_of_a_block_insert_goes_back_to_where_the_block_was_started() {
    check(
        "abcd|abcd|abcd",
        &[
            ("l<C-v>j$AQ<Esc>u", "abcd|abcd|abcd", (0, 1), ""),
            ("l<C-v>jAQ<Esc>u", "abcd|abcd|abcd", (0, 1), ""),
            ("l<C-v>jlAQ<Esc>u", "abcd|abcd|abcd", (0, 1), ""),
            ("jl<C-v>kAQ<Esc>u", "abcd|abcd|abcd", (1, 1), ""),
            ("jl<C-v>klIQ<Esc>u", "abcd|abcd|abcd", (1, 1), ""),
            ("jl<C-v>kAQ<Esc>u<C-r>", "abQcd|abQcd|abcd", (1, 1), ""),
            ("jl<C-v>I<Esc>0ix<Esc>u", "abcd|abcd|abcd", (1, 0), ""),
        ],
    );
}

#[test]
fn a_put_before_its_like_is_undone_where_it_was_put() {
    check(
        "abc|  cde|ijk",
        &[
            ("jlyjPu", "abc|  cde|ijk", (1, 1), "  cde|ijk"),
            ("jlyjPu<C-r>", "abc|  cde|ijk|  cde|ijk", (1, 1), "  cde|ijk"),
            ("jlyGPu", "abc|  cde|ijk", (1, 1), "  cde|ijk"),
            ("jlyGP1Gu<C-r>", "abc|  cde|ijk|  cde|ijk", (1, 1), "  cde|ijk"),
            ("jlyyPu", "abc|  cde|ijk", (1, 1), "  cde"),
            ("jlyypu", "abc|  cde|ijk", (1, 1), "  cde"),
            ("jlyjpu", "abc|  cde|ijk", (1, 1), "  cde|ijk"),
        ],
    );
}

#[test]
fn a_redo_that_joins_lines_goes_back_to_the_line_below() {
    check(
        "abc|  cde|ijk",
        &[
            ("jlVkJu<C-r>", "abc cde|ijk", (1, 1), ""),
            ("jlvkJu<C-r>", "abc cde|ijk", (1, 1), ""),
            ("jlvkdu<C-r>", "acde|ijk", (1, 1), "bc|  "),
            ("jldbu<C-r>", " cde|ijk", (1, 1), "abc| "),
            ("jddu<C-r>", "abc|ijk", (1, 0), "  cde"),
            ("jlddGu<C-r>", "abc|ijk", (1, 1), "  cde"),
            ("Gddu<C-r>", "abc|  cde", (1, 0), "ijk"),
        ],
    );
}

#[test]
fn a_mark_keeps_its_column_through_a_redo_of_a_block_insert() {
    check(
        "abcd|abcd",
        &[
            ("$mz0<C-v>jIQ<Esc>u<C-r>`z", "Qabcd|Qabcd", (0, 3), ""),
            ("jlmzk0<C-v>jlAQ<Esc>u<C-r>`z", "abQcd|abQcd", (1, 1), ""),
        ],
    );
}

#[test]
fn an_undo_of_a_macro_goes_back_to_where_it_was_typed() {
    check(
        "abcd||defg|hij|klm",
        &[
            ("qajjxq1Gl@au", "abcd||efg|hij|klm", (0, 1), "f"),
            ("qajjxq1Gl@au<C-r>", "abcd||eg|hij|klm", (2, 1), "f"),
            ("qajddq1Gl@au", "abcd|defg|hij|klm", (0, 1), "defg"),
            ("qajjddq1Gl@auu", "abcd||defg|hij|klm", (2, 0), "hij"),
            ("qaddq1Gl@au", "|defg|hij|klm", (0, 0), ""),
            ("qa2Gddq5Gl@au", "abcd|defg|hij|klm", (3, 1), "defg"),
            ("qakxq5Gl@au", "bcd||defg|hij|klm", (4, 1), "i"),
            ("qakxq5Gl@au<C-r>", "bcd||defg|hj|klm", (4, 1), "i"),
            ("qaA!<Esc>q5Gl@au", "abcd!||defg|hij|klm", (4, 2), ""),
            ("qajJq1Gl@au", "abcd|defg|hij|klm", (0, 1), ""),
            ("qajJq1Gl@au<C-r>", "abcd|defg hij|klm", (0, 1), ""),
            ("2l5Gqakxq$@auk", "abcd||defg|hi|klm", (2, 1), "g"),
            ("qavjdq3Gl@au", "defg|hij|klm", (2, 1), "abcd|"),
            ("qajvldq1G@au", "abcd|defg|hij|klm", (0, 0), "de"),
            ("jjx1Gl.u", "abcd||efg|hij|klm", (0, 1), "b"),
        ],
    );
}

#[test]
fn a_line_jump_to_the_same_line_goes_to_the_wanted_column() {
    check(
        "abcd",
        &[
            ("l2$ggrX", "abcX", (0, 3), ""),
            ("l2$GrX", "abcX", (0, 3), ""),
            ("l1GrX", "aXcd", (0, 1), ""),
            ("l2$rX", "aXcd", (0, 1), ""),
        ],
    );
}

/// A line that is not beside the lines put is far, and what is left of
/// the selection below them is not one of those.
#[test]
fn a_redo_of_a_put_from_a_far_gv_goes_to_the_first_line_put() {
    check(
        "abc|new|up|abcdef|old|six|seven",
        &[
            (
                "ggyy4Gllvj<Esc>G0gvpu",
                "abc|new|up|abcdef|old|six|seven",
                (6, 0),
                "cdef|old",
            ),
            (
                "ggyy4Gllvj<Esc>G0gvpu<C-r>",
                "abc|new|up|ab|abc||six|seven",
                (3, 0),
                "cdef|old",
            ),
            (
                "ggyy4Gllvj<Esc>G0gvPu<C-r>",
                "abc|new|up|ab|abc||six|seven",
                (3, 0),
                "abc",
            ),
            (
                "ggyy4Gllvj<Esc>6G0gvpu<C-r>",
                "abc|new|up|ab|abc||six|seven",
                (5, 0),
                "cdef|old",
            ),
            (
                "ggyy4Gllvj<Esc>G0lgvPu<C-r>",
                "abc|new|up|ab|abc||six|seven",
                (3, 1),
                "abc",
            ),
            (
                "ggyy4GllVj<Esc>G0gvpu<C-r>",
                "abc|new|up|abc|six|seven",
                (3, 0),
                "abcdef|old",
            ),
            (
                "ggyy4GllVj<Esc>6G0gvPu<C-r>",
                "abc|new|up|abc|six|seven",
                (3, 0),
                "abc",
            ),
        ],
    );
    check(
        "abc|new|up|abcdef|old|six|seven|eight|nine",
        &[
            (
                "gg2yy4Gllvj<Esc>8G0gvpu<C-r>",
                "abc|new|up|ab|abc|new||six|seven|eight|nine",
                (3, 0),
                "cdef|old",
            ),
            (
                "gg2yy4Gllvj<Esc>7G0gvPu<C-r>",
                "abc|new|up|ab|abc|new||six|seven|eight|nine",
                (6, 0),
                "abc|new",
            ),
            (
                "ggyy4Gll<C-v>j<Esc>7G0gvpu<C-r>",
                "abc|new|up|abdef|ol|abc|six|seven|eight|nine",
                (6, 0),
                "c|d",
            ),
            (
                "ggyy4Gll<C-v>j<Esc>8G0gvPu<C-r>",
                "abc|new|up|abc|abdef|ol|six|seven|eight|nine",
                (3, 0),
                "abc",
            ),
            (
                "gg2yy4Gll<C-v>jP",
                "abc|new|up|abc|new|abdef|ol|six|seven|eight|nine",
                (3, 0),
                "abc|new",
            ),
            (
                "gg2yy4Gll<C-v>jPgvd",
                "abc|new|up|||abdef|ol|six|seven|eight|nine",
                (3, 0),
                "abc|new",
            ),
            (
                "ggyygg<C-v>P",
                "abc|bc|new|up|abcdef|old|six|seven|eight|nine",
                (0, 0),
                "abc",
            ),
            (
                "gg0y2l4Gll<C-v>j<Esc>7G0lgvpu<C-r>",
                "abc|new|up|ababdef|olab|six|seven|eight|nine",
                (3, 1),
                "c|d",
            ),
        ],
    );
}

/// The column of a tab is its last cell.
#[test]
fn a_redo_from_afar_lands_in_the_column_the_cursor_wants() {
    check(
        "abc|new|up|abcdef|old|six|a\tbc",
        &[
            (
                "gg0y2l4Gllvj<Esc>7G0lgvpu",
                "abc|new|up|abcdef|old|six|a\tbc",
                (6, 1),
                "cdef|old",
            ),
            (
                "gg0y2l4Gllvj<Esc>7G0lgvpu<C-r>",
                "abc|new|up|abab|six|a\tbc",
                (3, 3),
                "cdef|old",
            ),
            (
                "gg0y2l4Gllvj<Esc>7G0lgvPu<C-r>",
                "abc|new|up|abab|six|a\tbc",
                (3, 3),
                "ab",
            ),
            (
                "gg0y2l4Gllvj<Esc>7G0llgvpu<C-r>",
                "abc|new|up|abab|six|a\tbc",
                (3, 3),
                "cdef|old",
            ),
            (
                "gg0y2l4Gllvj<Esc>7G0lgvpu2G$<C-r>",
                "abc|new|up|abab|six|a\tbc",
                (3, 3),
                "cdef|old",
            ),
        ],
    );
    check(
        "abc|new|up|abcdef|old|six|界éz",
        &[
            (
                "gg0y2l4Gllvj<Esc>7G0lgvpu<C-r>",
                "abc|new|up|abab|six|界éz",
                (3, 2),
                "cdef|old",
            ),
            (
                "gg0y2l4Gllvj<Esc>7G0llgvPu<C-r>",
                "abc|new|up|abab|six|界éz",
                (3, 3),
                "ab",
            ),
            (
                "gg0y2l4Gllvj<Esc>7G0gvpu<C-r>",
                "abc|new|up|abab|six|界éz",
                (3, 0),
                "cdef|old",
            ),
        ],
    );
}

#[test]
fn undo_and_redo_of_a_put_of_a_block_on_a_row_of_tabs() {
    check(
        "ab|cd|ef|ab\tcd",
        &[
            ("gg<C-v>jjly4G0Pu", "ab|cd|ef|ab\tcd", (3, 0), "ab|cd|ef"),
            (
                "gg<C-v>jjly4G0Pu<C-r>",
                "ab|cd|ef|abab\tcd|cd|ef",
                (3, 0),
                "ab|cd|ef",
            ),
            (
                "gg<C-v>jjly4G0llPu<C-r>",
                "ab|cd|ef|abab\tcd|  cd|  ef",
                (3, 2),
                "ab|cd|ef",
            ),
            (
                "gg<C-v>jjly4G0lpu<C-r>",
                "ab|cd|ef|abab\tcd|  cd|  ef",
                (3, 1),
                "ab|cd|ef",
            ),
            (
                "gg<C-v>jjly4G0llpu<C-r>",
                "ab|cd|ef|ab\tabcd|        cd|        ef",
                (3, 2),
                "ab|cd|ef",
            ),
        ],
    );
}

#[test]
fn an_undo_of_a_put_among_its_like_goes_back_to_where_it_was_made() {
    check(
        "xy|abc|new|six",
        &[
            ("j2yykpu", "xy|abc|new|six", (0, 0), "abc|new"),
            ("j2yykpu<C-r>", "xy|abc|new|abc|new|six", (0, 0), "abc|new"),
            ("j2yykPu", "xy|abc|new|six", (0, 0), "abc|new"),
            ("j2yykPu<C-r>", "abc|new|xy|abc|new|six", (0, 0), "abc|new"),
        ],
    );
    check(
        "ab|ab|ab|ab|cd",
        &[
            ("yy2jpu", "ab|ab|ab|ab|cd", (2, 0), "ab"),
            ("yy2jPu", "ab|ab|ab|ab|cd", (2, 0), "ab"),
            ("yy2jPu<C-r>", "ab|ab|ab|ab|ab|cd", (2, 0), "ab"),
            ("2Gdd1Gu", "ab|ab|ab|ab|cd", (1, 0), "ab"),
        ],
    );
}

/// Neovim keeps all the lines an operator is on.
#[test]
fn undo_and_redo_go_back_to_a_line_an_operator_left_as_it_was() {
    check(
        "AB|CD|ef|gh",
        &[
            ("gU2ju", "AB|CD|ef|gh", (0, 0), ""),
            ("gU2ju<C-r>", "AB|CD|EF|gh", (0, 0), ""),
            ("gU2j3Gu", "AB|CD|ef|gh", (0, 0), ""),
            ("2GgUjG$u", "AB|CD|ef|gh", (1, 0), ""),
            ("4GgUggu", "AB|CD|ef|gh", (3, 0), ""),
            ("4GgUggu<C-r>", "AB|CD|EF|GH", (3, 0), ""),
            ("gUipu", "AB|CD|ef|gh", (0, 0), ""),
            ("3gUUu<C-r>", "AB|CD|EF|gh", (0, 0), ""),
            ("Vjj<Esc>gUGu", "AB|CD|ef|gh", (2, 0), ""),
            ("gU2jGu`[", "AB|CD|ef|gh", (0, 0), ""),
            ("gU2jGu`]", "AB|CD|ef|gh", (2, 0), ""),
            ("gU2jGu`.", "AB|CD|ef|gh", (0, 0), ""),
            ("gU2juG<C-r>`[", "AB|CD|EF|gh", (0, 0), ""),
            ("gU2juG<C-r>`.", "AB|CD|EF|gh", (0, 0), ""),
        ],
    );
    check(
        " a|b||\tc",
        &[
            ("4G<lt>3ku", " a|b||\tc", (3, 0), ""),
            ("4G<lt>3ku<C-r>", "a|b||c", (3, 0), ""),
            ("3G>ku", " a|b||\tc", (2, 0), ""),
            ("3G>ku<C-r>", " a|\tb||\tc", (2, 0), ""),
        ],
    );
}

#[test]
fn a_redo_that_leaves_fewer_lines_keeps_the_wanted_column() {
    check(
        "ab|cd|ef",
        &[
            ("GdduG$<C-r>", "ab|cd", (1, 1), "ef"),
            ("Gddu1G$<C-r>", "ab|cd", (1, 1), "ef"),
            ("Gddu1G0<C-r>", "ab|cd", (1, 0), "ef"),
            ("G$ddu1G0<C-r>", "ab|cd", (1, 0), "ef"),
        ],
    );
}

/// `P` puts them above, but below the first row when that ends with the
/// block. `p` puts them below the row the cursor is on.
#[test]
fn lines_put_over_a_block_go_above_it_or_below_a_row_of_it() {
    check(
        "abc|de|fghi|j|klm",
        &[
            ("gg2yy1G0<C-v>jP", "abc|de|bc|e|fghi|j|klm", (0, 0), "abc|de"),
            ("gg2yy1G0l<C-v>jP", "abc|de|ac|d|fghi|j|klm", (0, 0), "abc|de"),
            ("gg2yy1G0l<C-v>jlP", "a|abc|de|d|fghi|j|klm", (1, 0), "abc|de"),
            ("gg2yy1G$<C-v>P", "ab|abc|de|de|fghi|j|klm", (1, 0), "abc|de"),
            ("ggyy2G0<C-v>j$P", "abc|abc|||j|klm", (1, 0), "abc"),
            ("ggyy2G0l<C-v>j$P", "abc|d|abc|f|j|klm", (2, 0), "abc"),
            ("ggyy3Gl<C-v>kP", "abc|d|abc|fhi|j|klm", (2, 0), "abc"),
            ("gg2yy2G0<C-v>jp", "abc|e|ghi|abc|de|j|klm", (3, 0), "d|f"),
            ("gg2yy2G0<C-v>kp", "bc|abc|de|e|fghi|j|klm", (1, 0), "a|d"),
            ("ggyy3G$<C-v>kp", "abc|de|abc|fg|j|klm", (2, 0), "|hi"),
            ("ggyy3Gl<C-v>2kp", "ac|abc|d|fhi|j|klm", (1, 0), "b|e|g"),
            ("ggyy1G0l<C-v>jokp", "ac|abc|d|fghi|j|klm", (1, 0), "b|e"),
        ],
    );
}

#[test]
fn a_redo_of_lines_put_over_a_block_goes_to_them_from_afar() {
    check(
        "abc|new|up|abcdef|old|six|seven|eight|nine",
        &[
            (
                "gg3yy5Gll<C-v>k<Esc>3G0lgvpu<C-r>",
                "abc|new|up|abdef|abc|new|up|ol|six|seven|eight|nine",
                (2, 1),
                "c|d",
            ),
            (
                "gg3yy5Gll<C-v>k<Esc>7G0lgvpu<C-r>",
                "abc|new|up|abdef|abc|new|up|ol|six|seven|eight|nine",
                (6, 1),
                "c|d",
            ),
            (
                "gg3yy5Gll<C-v>k<Esc>8G0lgvpu<C-r>",
                "abc|new|up|abdef|abc|new|up|ol|six|seven|eight|nine",
                (7, 1),
                "c|d",
            ),
            (
                "gg3yy5Gll<C-v>k<Esc>9G0lgvpu<C-r>",
                "abc|new|up|abdef|abc|new|up|ol|six|seven|eight|nine",
                (3, 1),
                "c|d",
            ),
            (
                "gg3yy5Gll<C-v>k<Esc>3G0lgvPu<C-r>",
                "abc|new|up|abc|new|up|abdef|ol|six|seven|eight|nine",
                (2, 1),
                "abc|new|up",
            ),
            (
                "gg3yy5Gll<C-v>k<Esc>7G0lgvPu<C-r>",
                "abc|new|up|abc|new|up|abdef|ol|six|seven|eight|nine",
                (6, 1),
                "abc|new|up",
            ),
            (
                "gg3yy5Gll<C-v>k<Esc>8G0lgvPu<C-r>",
                "abc|new|up|abc|new|up|abdef|ol|six|seven|eight|nine",
                (3, 1),
                "abc|new|up",
            ),
            (
                "gg3yy5Gll<C-v>k<Esc>9G0lgvPu<C-r>",
                "abc|new|up|abc|new|up|abdef|ol|six|seven|eight|nine",
                (3, 1),
                "abc|new|up",
            ),
            (
                "gg3yy4Gll<C-v>j<Esc>7G0lgvPu<C-r>",
                "abc|new|up|abc|new|up|abdef|ol|six|seven|eight|nine",
                (6, 1),
                "abc|new|up",
            ),
            (
                "gg3yy4Gll<C-v>j<Esc>8G0lgvPu<C-r>",
                "abc|new|up|abc|new|up|abdef|ol|six|seven|eight|nine",
                (3, 1),
                "abc|new|up",
            ),
        ],
    );
    check(
        "abc|new|up|abcdef|old|six|seven",
        &[(
            "ggyy6Gl<C-v>2k<Esc>7G0lgvpu<C-r>",
            "abc|new|up|acdef|abc|od|sx|seven",
            (6, 1),
            "b|l|i",
        )],
    );
    check(
        "abc|new|up|ab|old|six|seven",
        &[(
            "gg2yy4Gll<C-v>j<Esc>G0gvPu<C-r>",
            "abc|new|up|a|abc|new|od|six|seven",
            (6, 0),
            "abc|new",
        )],
    );
    check(
        "abc|new|up|a\tbcd|old|six|seven",
        &[(
            "ggyy4Gll<C-v>j<Esc>6G0gvPu<C-r>",
            "abc|new|up|abc|a  cd|old|six|seven",
            (5, 0),
            "abc",
        )],
    );
}

#[test]
fn the_marks_of_an_undo_and_a_redo_are_on_the_lines_of_the_change() {
    check(
        "AB cd|ab|CD|EF|gh",
        &[
            ("4G0gU2ku", "AB cd|ab|CD|EF|gh", (3, 0), ""),
            ("4G$gUggu", "AB cd|ab|CD|EF|gh", (3, 1), ""),
            ("1G0yy<C-v>jpu1G<C-r>`.", "B cd|b|AB cd|CD|EF|gh", (2, 0), "A|a"),
            ("1G0<C-v>j~u1G<C-r>`.", "aB cd|Ab|CD|EF|gh", (0, 0), ""),
            ("1G0<C-v>jIx<Esc>u1G<C-r>`.", "xAB cd|xab|CD|EF|gh", (1, 0), ""),
            ("1G0<C-v>jIx<Esc>1Gu`]", "AB cd|ab|CD|EF|gh", (1, 0), ""),
            ("1G$yl<C-v>jPu`.", "AB cd|ab|CD|EF|gh", (0, 0), "d"),
            ("2Gyy<C-v>jPu`[", "AB cd|ab|CD|EF|gh", (1, 0), "ab"),
            ("1G3yy<C-v>Pu`[", "AB cd|ab|CD|EF|gh", (0, 0), "AB cd|ab|CD"),
            ("1G2ddpu`]", "CD|EF|gh", (1, 0), "AB cd|ab"),
            ("1G3yy<C-v>Pu`.", "AB cd|ab|CD|EF|gh", (0, 0), "AB cd|ab|CD"),
            ("1G0yjVpu1G<C-r>`[", "AB cd|ab|ab|CD|EF|gh", (0, 0), "AB cd"),
        ],
    );
    check(
        "a|a|a|a",
        &[
            ("<C-v>jrX<C-v>jrXgUjvjdu`]", "X|X|a|a", (1, 0), "X|X"),
            ("gg3yy<C-v>Pu`[", "a|a|a|a", (0, 0), "a|a|a"),
        ],
    );
    check("a|b||c|d", &[("2yy<C-v>jPu`[", "a|b||c|d", (0, 0), "a|b")]);
}

/// An undo can also take back what another Client changed.
#[test]
fn an_undo_away_from_the_lines_of_an_operator_goes_where_it_was() {
    let text = "ab\nab\nab\nab\nab\nab\nab\nab\n";
    for (line, at) in [(0, 0), (7, 7)] {
        let mut vim = on(text);
        typed(&mut vim, "4GgUju");
        let mut lines: Vec<_> = vim.text().lines().collect();
        lines[line] = "aX";
        let undone = lines.join("\n") + "\n";
        vim.loaded(undone.as_bytes());
        assert_eq!(vim.position().0, at);
    }
}

/// The lines an undo gives back, not those the put had left.
#[test]
fn an_undo_of_lines_put_over_a_block_ends_with_the_last_line_given_back() {
    check(
        "a1|b2|c3|d4|e5|f6|g7",
        &[
            ("yyl<C-v>jPu`]", "a1|b2|c3|d4|e5|f6|g7", (1, 0), "a1"),
            ("2yyjl<C-v>jpu`]", "a1|b2|c3|d4|e5|f6|g7", (3, 0), "2|3"),
            ("yyl<C-v>jPu`[", "a1|b2|c3|d4|e5|f6|g7", (0, 0), "a1"),
            ("3yyj<C-v>Pu`]", "a1|b2|c3|d4|e5|f6|g7", (2, 0), "a1|b2|c3"),
            ("3yy<C-v>2jpu`]", "a1|b2|c3|d4|e5|f6|g7", (3, 0), "a|b|c"),
            ("yyjl<C-v>kpu`]", "a1|b2|c3|d4|e5|f6|g7", (1, 0), "1|2"),
            ("yyG<C-v>pu`]", "a1|b2|c3|d4|e5|f6|g7", (6, 0), "g"),
            ("yljl<C-v>jpu`]", "a1|b2|c3|d4|e5|f6|g7", (2, 0), "2|3"),
            ("yljl<C-v>pu`]", "a1|b2|c3|d4|e5|f6|g7", (2, 0), "2"),
            ("2yyjl<C-v>jpu<C-r>`]", "a1|b|c|a1|b2|d4|e5|f6|g7", (4, 0), "2|3"),
        ],
    );
}
