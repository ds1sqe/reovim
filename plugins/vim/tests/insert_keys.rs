//! What the keys of an insert do, `gi`, `gI` and `<Del>`. As Neovim
//! 0.13.0; `|` ends a line.
mod common;

use common::host::{Host, check};
use reovim_client_api::chrome::rows::Position;
use reovim_client_api::{NONE, keyboard::Press, origin};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim::{Vim, keyed};

#[test]
fn enter_in_a_line_drops_the_blanks_after_it() {
    check(
        "abc   def|  ab x",
        &[
            ("3li<CR><Esc>", "abc|def|  ab x", (1, 0), ""),
            ("3li<CR>y<Esc>", "abc|ydef|  ab x", (1, 0), ""),
            ("jlllax<CR><Esc>", "abc   def|  abx|  x", (2, 1), ""),
            ("jlllax<CR>y<Esc>u", "abc   def|  ab x", (1, 3), ""),
            ("3lR<CR>y<BS><BS><Esc>", "abc   def|  ab x", (0, 2), ""),
            ("3li<CR>y<Esc>.", "abc||yydef|  ab x", (2, 0), ""),
        ],
    );
}

#[test]
fn backspace_in_an_indent_goes_back_to_a_stop() {
    check(
        "abc|          de|\t  fg",
        &[
            (":set sw=4<CR>jwi<BS><Esc>", "abc|        de|\t  fg", (1, 7), ""),
            (
                ":set sw=4<CR>jwi<BS><BS>x<Esc>",
                "abc|    xde|\t  fg",
                (1, 4),
                "",
            ),
            (":set sw=4<CR>jwi<BS><Esc>.", "abc|     de|\t  fg", (1, 3), ""),
            (
                ":set ts=4 sw=3<CR>jwi<BS><Esc>",
                "abc|         de|\t  fg",
                (1, 8),
                "",
            ),
            (
                ":set sw=4<CR>jjwi<BS><BS><Esc>",
                "abc|          de|    fg",
                (2, 3),
                "",
            ),
            (
                ":set sw=4<CR>ox<BS><Tab>y<Tab>z<Esc>",
                "abc|    y\tz|          de|\t  fg",
                (1, 6),
                "",
            ),
            (
                ":set sw=4<CR>jI<BS><BS><BS><BS><Esc>",
                "abcde|\t  fg",
                (0, 2),
                "",
            ),
        ],
    );
}

#[test]
fn control_w_takes_a_word_and_stops_where_the_insert_began() {
    check(
        "one two.x|  ab cd",
        &[
            ("A<C-w><Esc>", "one two.|  ab cd", (0, 7), ""),
            ("A<C-w><C-w><Esc>", "one two|  ab cd", (0, 6), ""),
            ("A ef gh<C-w><Esc>", "one two.x ef |  ab cd", (0, 12), ""),
            ("wihi yo<C-w><C-w><C-w><Esc>", "two.x|  ab cd", (0, 0), ""),
            ("jI<C-w><Esc>", "one two.x|ab cd", (1, 0), ""),
            ("jI<C-w><C-w><Esc>", "one two.xab cd", (0, 8), ""),
            ("wRzz<C-w><Esc>", "one two.x|  ab cd", (0, 3), ""),
            ("2iab cd<C-w><Esc>", "ab ab one two.x|  ab cd", (0, 5), ""),
            ("wiab<Left><C-w><Esc>", "one btwo.x|  ab cd", (0, 3), ""),
            ("Ax yz<C-w><Esc>.", "one two.xx x |  ab cd", (0, 12), ""),
            ("l<C-v>jIab cd<C-w><Esc>", "oab ne two.x| ab  ab cd", (0, 1), ""),
        ],
    );
}

#[test]
fn control_u_takes_the_line_back_to_its_indent() {
    check(
        "one two|  ab cd",
        &[
            ("A<C-u><Esc>", "|  ab cd", (0, 0), ""),
            ("Axy z<C-u><Esc>", "one two|  ab cd", (0, 6), ""),
            ("Axy z<C-u><C-u><Esc>", "|  ab cd", (0, 0), ""),
            ("jA<C-u><Esc>", "one two|  ", (1, 1), ""),
            ("jA<C-u><C-u><Esc>", "one two|", (1, 0), ""),
            ("jA<C-u><C-u><C-u><Esc>", "one two", (0, 6), ""),
            ("jwiq r<C-u>z<Esc>", "one two|  zab cd", (1, 2), ""),
        ],
    );
}

#[test]
fn undo_after_control_w_or_u_brings_back_what_they_took() {
    check(
        "one two|  ab",
        &[
            ("Ax yz<C-w>q<Esc>u", "one twox yz|  ab", (0, 10), ""),
            ("Ax yz<C-w>q<Esc>uu", "one two|  ab", (0, 0), ""),
            ("ocd ef<C-u><Esc>u", "one two|cd ef|  ab", (1, 4), ""),
            ("A<C-w><Esc>u", "one two|  ab", (0, 0), ""),
        ],
    );
}

#[test]
fn control_t_and_d_move_the_indent_a_stop() {
    check(
        "ab|  cd|\t\tef",
        &[
            ("i<C-t><Esc>", "\tab|  cd|\t\tef", (0, 0), ""),
            ("ax<C-t>y<Esc>", "\taxyb|  cd|\t\tef", (0, 3), ""),
            ("j$a<C-t><C-t><Esc>", "ab|\t\tcd|\t\tef", (1, 3), ""),
            (":set sw=4<CR>wi<C-t><Esc>", "ab|    cd|\t\tef", (1, 3), ""),
            (":set sw=4<CR>jA<C-t><C-t><Esc>.", "ab|\t\tcd|\t\tef", (1, 3), ""),
            ("jjA<C-d><Esc>", "ab|  cd|\tef", (2, 2), ""),
            ("jjA<C-d><C-d><C-d>z<Esc>", "ab|  cd|efz", (2, 2), ""),
            (":set sw=4<CR>jjA<C-d><Esc>.", "ab|  cd|\tef", (2, 2), ""),
            ("jjA0<C-d>x<Esc>", "ab|  cd|efx", (2, 2), ""),
            ("jjA^<C-d>x<CR>y<Esc>", "ab|  cd|efx|\t\ty", (3, 2), ""),
            ("jji<C-t><Esc>", "ab|  cd|\t\t\tef", (2, 0), ""),
            ("2ix<C-t><Esc>", "\t\txxab|  cd|\t\tef", (0, 3), ""),
        ],
    );
}

#[test]
fn control_t_and_d_move_where_the_insert_began() {
    check(
        "one|안녕|\tone two",
        &[
            ("jA하세요<C-t><C-w><Esc>", "one|\t안녕|\tone two", (1, 2), ""),
            ("jA하세요<C-t><C-u><Esc>", "one|\t안녕|\tone two", (1, 2), ""),
            ("ji하<C-t><C-w><Esc>", "one|\t안녕|\tone two", (1, 0), ""),
            ("jjwwifoo<C-d><C-w><Esc>", "one|안녕|one two", (2, 3), ""),
            ("a<C-t>foo<C-u><Esc>", "\tone|안녕|\tone two", (0, 1), ""),
            ("ifoo<C-t><C-t><C-w><Esc>", "\t\tone|안녕|\tone two", (0, 1), ""),
            ("jjA<C-d><C-w><Esc>", "one|안녕|one ", (2, 3), ""),
            ("jj2lix<C-t><C-w><Esc>", "one|안녕|\t\tone two", (2, 2), ""),
        ],
    );
}

#[test]
fn a_tab_in_an_indent_moves_where_the_insert_began() {
    check(
        "    one",
        &[
            (":set sw=4<CR>4li<Tab>éé界<C-w><Esc>", "\tééone", (0, 2), ""),
            (":set sw=4<CR>4li<Tab>é<C-u><Esc>", "\tone", (0, 0), ""),
        ],
    );
}

#[test]
fn control_t_on_an_empty_line_leaves_it_empty() {
    check(
        "one||  ab",
        &[
            ("o<C-t><Esc>", "one|||  ab", (1, 0), ""),
            ("A<CR><C-t><Esc>", "one|||  ab", (1, 0), ""),
            ("S<C-t><Esc>", "||  ab", (0, 0), "one"),
            ("O<C-t><C-t><Esc>", "|one||  ab", (0, 0), ""),
            ("o<C-t><CR>x<Esc>", "one||\tx||  ab", (2, 1), ""),
            ("o<C-t>x<Esc>", "one|\tx||  ab", (1, 1), ""),
            ("jA<C-t><Esc>", "one|\t|  ab", (1, 0), ""),
            ("ix<CR><C-t><C-t><CR>y<Esc>", "x|\t\t|\t\tyone||  ab", (2, 2), ""),
        ],
    );
}

#[test]
fn control_w_in_replace_takes_the_indent_of_control_t() {
    check(
        "one|  ab",
        &[
            ("R<C-t><C-w><Esc>", "one|  ab", (0, 0), ""),
            ("jwR<C-t><C-t><BS><Esc>", "one|\tab", (1, 0), ""),
            ("jR  <C-t><BS><Esc>", "one|  ab", (1, 0), ""),
            ("R<Tab>x<C-t><BS><BS><Esc>", "\tone|  ab", (0, 0), ""),
        ],
    );
}

#[test]
fn a_count_before_a_repeat_goes_to_what_delete_took() {
    check(
        "abcdefghij|klmnopqrst",
        &[
            ("<Del>2.", "defghij|klmnopqrst", (0, 0), "bc"),
            ("<Del>3.u", "bcdefghij|klmnopqrst", (0, 0), "bcd"),
            ("2<Del>12.", "abcdefghij|klmnopqrst", (0, 0), ""),
            ("\"a<Del>j2.", "bcdefghij|mnopqrst", (1, 0), "kl"),
            ("23<Del>x.", "efghij|klmnopqrst", (0, 0), "cd"),
            ("x23<Del>j.", "bcdefghij|lmnopqrst", (1, 0), "k"),
        ],
    );
}

#[test]
fn control_a_after_a_move_types_what_came_before_it() {
    check(
        "one|two",
        &[
            ("A foo<Left><C-a><Esc>", "one fo fooo|two", (0, 9), ""),
            ("Aq<Esc>jA bar<Left><C-a><Esc>", "oneq|two ba barr", (1, 9), ""),
            ("A foo<Left>z<C-a><Esc>", "one foz fooo|two", (0, 10), ""),
            ("A foo<Left>z<Esc>o<C-a><Esc>", "one fozo|z|two", (1, 0), ""),
            ("A foo<Left><Esc>o<C-a><Esc>", "one foo| foo|two", (1, 3), ""),
            ("A foo<Right>z<Esc>o<C-a><Esc>", "one fooz| fooz|two", (1, 4), ""),
            ("Aq<Esc>A<Home><C-a><Esc>", "oneq|two", (0, 0), ""),
            ("A foo<Left><Left><C-a><Esc>", "one f foooo|two", (0, 8), ""),
        ],
    );
}

#[test]
fn whole_lines_put_before_an_indent_leave_none_of_it() {
    check(
        "  foo|bar",
        &[
            ("yyS<C-r><C-o>\"<Esc>", "  foo||bar", (1, 0), "  foo"),
            ("yyo<C-r><C-p>\"<Esc>", "  foo|  foo||bar", (2, 0), "  foo"),
            ("yyo<C-r><C-o>\"x<Esc>", "  foo|  foo|x  |bar", (2, 0), "  foo"),
            ("jyykA<CR><C-r><C-o>\"<Esc>", "  foo|bar||bar", (2, 0), "bar"),
        ],
    );
}

#[test]
fn lines_put_in_replace_end_what_it_was_typed_over() {
    check(
        "한|long",
        &[
            ("yyR12é<C-r><C-o>\"<C-w><Esc>", "한|12é|long", (0, 0), "한"),
            ("yyjR1234<C-r><C-o>\"<C-u><Esc>", "한|한|1234", (1, 0), "한"),
            (
                "yyjR12<C-r><C-o>\"xyz<BS><BS><BS><Esc>",
                "한|한|12ng",
                (2, 0),
                "한",
            ),
            ("yyjR12<C-r><C-o>\"<C-t><C-w><Esc>", "한|한|12ng", (2, 0), "한"),
            ("yyjR12<C-r><C-o>\"<C-t><C-d><Esc>", "한|한|12ng", (2, 0), "한"),
            ("yyjR1<CR>2<C-r><C-o>\"<C-u><Esc>", "한|1|한|2ng", (2, 0), "한"),
        ],
    );
}

#[test]
fn text_put_in_a_replaced_line_carries_what_it_was_typed_over() {
    check(
        "한|long line",
        &[
            ("ylR12é<C-r><C-o>\"x<BS><Esc>", "12é한|long line", (0, 3), "한"),
            ("ylR12é<C-r><C-o>\"<BS><Esc>", "12é|long line", (0, 2), "한"),
            ("ylR<C-r><C-o>\"<BS><Esc>", "한한|long line", (0, 0), "한"),
            ("yljR12<C-r><C-o>\"<BS><BS><Esc>", "한|1long line", (1, 0), "한"),
            ("yljR12<C-r><C-o>\"<C-u><Esc>", "한|1long line", (1, 0), "한"),
        ],
    );
}

#[test]
fn gi_and_gi_upper_move_the_end_of_a_selection() {
    check(
        "  foo bar|ab cd|xy zw",
        &[
            ("jwvgIx<Esc>", "  foo bar|d|xy zw", (1, 0), "ab c"),
            ("jwvjgIx<Esc>", "  foo bar|ab y zw", (1, 3), "cd|x"),
            ("jw<C-v>jgIx<Esc>", "  foo bar|d|w", (1, 0), "ab c|xy z"),
            ("iq<Esc>jwvgix<Esc>", "qd|xy zw", (0, 1), "  foo bar|ab c"),
            ("iq<Esc>jwVgix<Esc>", "xy zw", (0, 1), "q  foo bar|ab cd"),
        ],
    );
}

#[test]
fn text_changed_elsewhere_ends_what_replace_typed_over() {
    let mut vim = Vim::default();
    let press = Press { key: 0, when: 0, source: NONE };
    let mut typed = |text: &str, then: &str| {
        vim.loaded(text.as_bytes());
        for key in keys(then).unwrap() {
            vim.key(keyed(key, origin::TYPED, &press));
        }
        String::from(vim.text())
    };
    assert_eq!(typed("abcd\n", "R12é"), "12éd\n");
    assert_eq!(typed("1한éd\n", "<BS><Esc>"), "1한éd\n");
}

#[test]
fn a_key_with_nothing_to_do_is_not_typed_again() {
    check(
        "one|two",
        &[
            ("i<C-u>ab<Esc>.", "aabbone|two", (0, 2), ""),
            ("3i<C-u>ab<Esc>.", "ababaabababbone|two", (0, 10), ""),
            ("i<C-w>ab<Esc>j.", "abone|tabwo", (1, 2), ""),
            ("i<BS>ab<Esc>.", "aabbone|two", (0, 2), ""),
            ("R<C-u>ab<Esc>.", "aab|two", (0, 2), ""),
            ("2R<C-w>ab<Esc>.", "abaabab|two", (0, 6), ""),
            ("i<Left>ab<Esc>.", "aabbone|two", (0, 2), ""),
            ("i<Left><C-u>ab<Esc>2.", "aababbone|two", (0, 4), ""),
            ("i<C-u>ab<Esc>o<C-a><Esc>", "abone|ab|two", (1, 1), ""),
            ("ji<C-u>ab<Esc>.", "abbtwo", (0, 1), ""),
        ],
    );
}

#[test]
fn a_key_after_a_zero_parts_it_from_control_d() {
    check(
        "x|  y",
        &[
            ("C0<End><C-d><Esc>", "0|  y", (0, 0), "x"),
            ("A 0<Left><Right><C-d><Esc>", "x 0|  y", (0, 2), ""),
            ("jA^<End><C-d><Esc>", "x|y^", (1, 1), ""),
            ("jA0<C-d><Esc>", "x|y", (1, 0), ""),
        ],
    );
}

#[test]
fn control_r_types_a_register() {
    check(
        "  foo|bar baz|qux",
        &[
            ("jywA<C-r>\"<Esc>", "  foo|bar bazbar |qux", (1, 10), "bar "),
            ("jywA<C-r>\"<Esc>.", "  foo|bar bazbar bar |qux", (1, 14), "bar "),
            (
                "jyw3iz<C-r>\"<Esc>",
                "  foo|zbar zbar zbar bar baz|qux",
                (1, 14),
                "bar ",
            ),
            ("jywjywkA<C-r>0z<Esc>u", "  foo|bar baz|qux", (1, 0), "qux"),
            ("yyjli<C-r>\"z<Esc>", "  foo|b  foo|zar baz|qux", (2, 0), "  foo"),
            (
                "\"ayjjjA<C-r>az<Esc>",
                "  foo|bar baz|  foo|bar baz|zqux",
                (4, 0),
                "  foo|bar baz",
            ),
            (
                "\"ayjjjA<C-r>az<Esc>.",
                "  foo|bar baz|  foo|bar baz|  foo|bar baz|zzqux",
                (6, 0),
                "  foo|bar baz",
            ),
            (
                "yyjli<C-r><C-o>\"z<Esc>",
                "  foo|  foo|zbar baz|qux",
                (2, 0),
                "  foo",
            ),
            (
                "yyjli<C-r><C-p>\"z<Esc>",
                "  foo|foo|zbar baz|qux",
                (2, 0),
                "  foo",
            ),
            (
                "vjyjji<C-r><C-o>\"z<Esc>",
                "  foo|bar baz|  foo|bzqux",
                (3, 1),
                "  foo|b",
            ),
            ("jywR<C-r>\"<Esc>", "  foo|bar baz|qux", (1, 3), "bar "),
            ("A<C-r>z<Esc>", "  foo|bar baz|qux", (0, 4), ""),
            ("jo<C-r>zx<Esc>u", "  foo|bar baz|qux", (1, 0), ""),
            ("jywjA<C-r><C-r>\"<Esc>", "  foo|bar baz|quxbar ", (2, 6), "bar "),
            (
                "jywl<C-v>jI<C-r>\"<Esc>",
                "  foo|bbar ar baz|qbar ux",
                (1, 1),
                "bar ",
            ),
        ],
    );
}

#[test]
fn control_a_types_the_last_insert_again() {
    check(
        "ab|cd",
        &[
            ("ixy<Esc>jA<C-a><Esc>", "xyab|cdxy", (1, 3), ""),
            ("ixy<Esc>jA<C-a>z<Esc>.", "xyab|cdxyzxyz", (1, 7), ""),
            ("ix<Left>y<Esc>jA<C-a><Esc>", "yxab|cdy", (1, 2), ""),
            ("3ix<Esc>jA<C-a><Esc>", "xxxab|cdx", (1, 2), ""),
            ("oq<Esc>A<C-@>x", "ab|q|cd", (1, 0), "q"),
        ],
    );
}

#[test]
fn control_y_and_e_type_the_char_above_and_below() {
    check(
        "abc def|x|q\t界w",
        &[
            ("jA<C-y><C-y><C-y><Esc>", "abc def|xbc |q\t界w", (1, 3), ""),
            ("jA<C-e><C-e><Esc>", "abc def|x\t界|q\t界w", (1, 2), ""),
            ("jA<C-y><Esc>.", "abc def|xbb|q\t界w", (1, 2), ""),
            ("A<C-y>z<Esc>", "abc defz|x|q\t界w", (0, 7), ""),
            ("j2i<C-e><Esc>", "abc def|qqx|q\t界w", (1, 1), ""),
            ("i<C-e><C-y><Esc>.", "xxabc def|x|q\t界w", (0, 0), ""),
        ],
    );
}

#[test]
fn control_v_types_a_char_as_it_is() {
    check(
        "ab",
        &[
            ("i<C-v>065<Esc>", "Aab", (0, 0), ""),
            ("i<C-v>65z<Esc>", "Azab", (0, 1), ""),
            ("i<C-v>u754c<Esc>", "界ab", (0, 0), ""),
            ("i<C-v>u41z<Esc>.", "AAzzab", (0, 2), ""),
            ("i<C-v>x41<Esc>", "Aab", (0, 0), ""),
            ("i<C-v>o101<Esc>", "Aab", (0, 0), ""),
            ("i<C-v><Tab><Esc>", "\tab", (0, 0), ""),
            ("i<C-v><Left><Esc>", "<Left>ab", (0, 5), ""),
            ("2i<C-v><Tab><Esc>", "\t\tab", (0, 1), ""),
            ("A<C-v><C-w><Esc>.", "ab\u{17}\u{17}", (0, 3), ""),
            ("i<C-v>127<Esc>.", "\u{7f}\u{7f}ab", (0, 0), ""),
        ],
    );
}

#[test]
fn control_c_leaves_insert() {
    check(
        "ab|cd",
        &[
            ("ix<C-c>j.", "xab|xcd", (1, 0), ""),
            ("3ix<C-c>", "xxxab|cd", (0, 2), ""),
            ("oq<C-c>u", "ab|cd", (0, 0), ""),
            ("Rx<C-c>l", "xb|cd", (0, 1), ""),
        ],
    );
}

#[test]
fn delete_takes_the_char_under_the_cursor() {
    check(
        "abc|de||f",
        &[
            ("<Del>", "bc|de||f", (0, 0), "a"),
            ("3<Del>", "abc|de||f", (0, 0), ""),
            ("23<Del>x", "c|de||f", (0, 0), "ab"),
            ("vl<Del>", "c|de||f", (0, 0), "ab"),
            ("i<Del><Esc>", "bc|de||f", (0, 0), ""),
            ("A<Del><Esc>", "abcde||f", (0, 2), ""),
            ("A<Del><Del><Esc>.", "abcef", (0, 3), ""),
            ("GA<Del>x<Esc>", "abc|de||fx", (3, 1), ""),
            ("2ix<Del><Esc>", "xxc|de||f", (0, 1), ""),
            ("R<Del>x<Esc>", "xc|de||f", (0, 0), ""),
            ("<C-v>jIx<Del><Esc>", "xbc|de||f", (0, 0), ""),
            ("<C-v>jIx<Del>y<Esc>", "xybc|xde||f", (0, 0), ""),
        ],
    );
}

#[test]
fn gi_goes_back_to_the_last_insert() {
    check(
        "  ab|cd",
        &[
            ("A!<Esc>jgix<Esc>", "  ab!x|cd", (0, 5), ""),
            ("wihi<Esc>0gix<Esc>.", "  hixxab|cd", (0, 4), ""),
            ("A!<Esc>ggOz<Esc>jjgix<Esc>", "  zx|  ab!|cd", (0, 3), ""),
            ("2gix<Esc>", "xx  ab|cd", (0, 1), ""),
            ("wgIx<Esc>", "x  ab|cd", (0, 0), ""),
            ("j2gIx<Esc>.", "  ab|xxxxcd", (1, 1), ""),
            ("A!<Esc>jddgix<Esc>", "  ab!x", (0, 5), "cd"),
        ],
    );
}

#[test]
fn a_count_types_a_backspace_again() {
    check(
        "abc|  def",
        &[
            ("j2I<BS><Esc>", "abcdef", (0, 2), ""),
            ("jj2O<BS><Esc>", "abc||  def", (1, 0), ""),
            ("j2ox<BS><BS>y<Esc>", "abc|  def|yy", (2, 1), ""),
            ("jw2i<BS><Esc>", "abcdef", (0, 2), ""),
            ("2S<BS>x<Esc>", "x", (0, 0), "abc|  def"),
            ("2cc<BS><BS>x<Esc>.", "x", (0, 0), "abc|  def"),
            ("j2Ix<BS><BS>y<Esc>", "abc|ydef", (1, 0), ""),
        ],
    );
}

#[test]
fn undo_of_a_block_insert_ended_by_a_move_takes_the_copies() {
    check(
        "abcd|abcd|abcd",
        &[
            ("l<C-v>jIx<Left><Esc>u", "axbcd|abcd|abcd", (0, 0), ""),
            ("l<C-v>jIx<Left><Esc>uu", "abcd|abcd|abcd", (0, 1), ""),
            ("l<C-v>jIx<Left><Esc>u<C-r>", "axbcd|axbcd|abcd", (0, 0), ""),
            ("l<C-v>jjAxy<Right><Esc>u", "abxycd|abcd|abcd", (0, 4), ""),
            ("l<C-v>jcx<Left><Esc>u", "abcd|abcd|abcd", (0, 1), "b|b"),
            ("l<C-v>jIx<Left>y<Esc>u", "axbcd|abcd|abcd", (0, 1), ""),
        ],
    );
}

#[test]
fn a_block_insert_left_of_its_block_minds_tabs() {
    check(
        "a\tb|a\tb",
        &[
            ("ll<C-v>jI<Left>x<Esc>", "ax\tb|a\tb", (0, 1), ""),
            ("ll<C-v>jIx<Left><Left>y<Esc>", "ay\txb|a\txb", (0, 1), ""),
            ("l<C-v>jIx<Left>y<Esc>", "ayx\tb|ayx\tb", (0, 1), ""),
        ],
    );
}

#[test]
fn undo_of_a_line_like_the_next_goes_to_where_it_was_made() {
    check(
        "ab|x||x",
        &[
            ("jo<Esc>u", "ab|x||x", (1, 0), ""),
            ("jox<Esc>u", "ab|x||x", (1, 0), ""),
            ("joy<Esc>u", "ab|x||x", (1, 0), ""),
            ("jO<Esc>u", "ab|x||x", (1, 0), ""),
        ],
    );
}

#[test]
fn control_w_takes_a_word_of_one_script() {
    check(
        "x界 カaあア b|αβ.漢字かな 😀c",
        &[("ea<C-w><Esc>", "x カaあア b|αβ.漢字かな 😀c", (0, 0), "")],
    );
}

#[test]
fn a_char_has_its_marks() {
    check(
        "ae\u{301}b x\u{302}y",
        &[
            ("lx", "ab x\u{302}y", (0, 1), "e\u{301}"),
            ("2x", "b x\u{302}y", (0, 0), "ae\u{301}"),
            ("ldl", "ab x\u{302}y", (0, 1), "e\u{301}"),
            ("lsq<Esc>", "aqb x\u{302}y", (0, 1), "e\u{301}"),
            ("$X", "ae\u{301}b y", (0, 5), "x\u{302}"),
            ("$hrq", "ae\u{301}b qy", (0, 5), ""),
            ("l~", "aE\u{301}b x\u{302}y", (0, 3), ""),
            ("li<Del><Esc>", "ab x\u{302}y", (0, 0), ""),
            ("lla<BS><Esc>", "ae\u{301} x\u{302}y", (0, 1), ""),
            ("laz<Esc>", "ae\u{301}zb x\u{302}y", (0, 3), ""),
            ("lvrq", "aqb x\u{302}y", (0, 1), ""),
            ("lRq<Esc>", "aqb x\u{302}y", (0, 1), ""),
            ("lRq<BS><Esc>", "ae\u{301}b x\u{302}y", (0, 0), ""),
            ("lylp", "ae\u{301}e\u{301}b x\u{302}y", (0, 3), "e\u{301}"),
        ],
    );
}

/// The text and cursor after `first`, a click on byte `at` and `then`.
fn clicked(first: &str, at: u64, then: &str) -> (String, (usize, usize)) {
    let window = Rd(1);
    let mut host = Host::new("abc def\nghi jkl\n");
    host.vim.bind_window(window).unwrap();
    for key in keys(first).unwrap() {
        host.typed(key);
    }
    let position = Position { cursor: at, top: 0, want: 0 };
    host.vim.pointed(window, position, true).unwrap();
    for key in keys(then).unwrap() {
        host.typed(key);
    }
    (host.vim.text().into(), host.vim.position())
}

#[test]
fn a_repeat_after_a_click_types_what_was_typed_since() {
    for (first, at, then, text, cursor) in [
        ("ix", 11, "y<Esc>.", "xabc def\nghyyi jkl\n", (1, 2)),
        ("ix", 11, "y<Esc>gg0.", "yxabc def\nghyi jkl\n", (0, 0)),
        ("ix", 11, "<Esc>.", "xabc def\ngxhi jkl\n", (1, 1)),
        ("Ax", 1, "y<Esc>.", "ayybc defx\nghi jkl\n", (0, 1)),
        ("Ax", 1, "<Esc>.", "abc defxx\nghi jkl\n", (0, 8)),
        ("ox", 1, "y<Esc>.", "ayybc def\nx\nghi jkl\n", (0, 1)),
        ("ix", 1, "y<Esc>.", "xxyyabc def\nghi jkl\n", (0, 2)),
    ] {
        let got = clicked(first, at, then);
        assert_eq!(got, (text.into(), cursor), "{first} {at} {then}");
    }
}

#[test]
fn up_and_down_take_a_char_with_its_mark_for_one_cell() {
    check(
        "abe\u{301}x|abcdef",
        &[
            ("llljix<Esc>", "abe\u{301}x|abcxdef", (1, 3), ""),
            ("jlllkix<Esc>", "abe\u{301}xx|abcdef", (0, 4), ""),
        ],
    );
}

#[test]
fn a_key_that_changed_no_text_is_undone_first() {
    check(
        "abc|def  x|  gh ij",
        &[
            ("jR<BS><Esc>u", "abc|def  x|  gh ij", (1, 0), ""),
            ("jR<BS>x<Esc>u", "abc|def  x|  gh ij", (1, 0), ""),
            ("xjR<BS><Esc>uu", "abc|def  x|  gh ij", (0, 0), "a"),
            ("j2R<BS><Esc>u", "abc|def  x|  gh ij", (1, 0), ""),
            ("A<C-d><Esc>u", "abc|def  x|  gh ij", (0, 0), ""),
            ("wi<C-d><Esc>u", "abc|def  x|  gh ij", (1, 0), ""),
            ("jjwR<BS><BS>z<Esc>u", "abc|def  x|  gh ij", (2, 2), ""),
            ("wRab cd<C-u><C-u><Esc>u", "abc|def  x|  gh ij", (1, 0), ""),
        ],
    );
}

/// A terminal's paste is typed text to the keys after it.
#[test]
fn a_paste_in_an_insert_is_taken_back_and_typed_again() {
    for (before, after, text) in [
        ("A ", "<C-w>z<Esc>", "ab one z\ncd\n"),
        ("A ", "<C-u>z<Esc>", "abz\ncd\n"),
        ("A0", "<C-d><Esc>", "ab0one two\ncd\n"),
        ("A", "<Esc>jA<C-a><Esc>", "abone two\ncdone two\n"),
        ("2A", "<C-w><Esc>", "abone one \ncd\n"),
        ("A", "<C-w><Esc>j.", "abone \ncdone \n"),
    ] {
        let mut host = Host::new("ab\ncd\n");
        for key in keys(before).unwrap() {
            host.typed(key);
        }
        let paste = host.vim.pasted("one two");
        host.typed(paste);
        for key in keys(after).unwrap() {
            host.typed(key);
        }
        assert_eq!(host.vim.text(), text, "{before} {after}");
    }
}
