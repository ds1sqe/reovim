//! Where the cursor is after an undo or a redo of an insert, a put and
//! a join, as in Neovim 0.13.0. `|` ends a line.
mod common;

use common::host::check;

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
