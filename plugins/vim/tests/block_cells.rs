//! A Visual block follows screen cells, including the edges of a tab.
mod common;

use common::{edits, on, typed};
use reovim_client_api::SELECTION;

const WIDE: &str = "gh界éjkl\nmnopqr\n";
const MID: &str = "abcdefgh\nab界cdef\nijklmnop\n";
const TAB: &str = "abcdefghij\nab\tcd\nklmnopqrst\n";

#[test]
fn either_corner_covers_the_whole_wide_character() {
    for keys in ["2l<C-v>2G02l", "2G03l<C-v>k", "2G03l<C-v>1G02l"] {
        let mut vim = on(WIDE);
        typed(&mut vim, &format!("{keys}y"));
        assert_eq!(vim.stored('"'), "界\nop", "{keys}");
        assert_eq!(vim.position(), (0, 2));
    }
}

#[test]
fn a_column_after_a_wide_character_stays_aligned_on_reselection() {
    let mut vim = on(WIDE);
    typed(&mut vim, "3l<C-v>jy");
    assert_eq!(vim.stored('0'), "é\nq");
    assert_eq!(vim.position(), (0, 3));
    typed(&mut vim, "gvd");
    assert_eq!(vim.text(), "gh界jkl\nmnopr\n");
    assert_eq!(vim.stored('1'), "é\nq");
    assert_eq!(vim.position(), (0, 3));
}

#[test]
fn the_prompt_starts_on_the_character_at_the_left_cell() {
    let mut vim = on(WIDE);
    typed(&mut vim, "3l<C-v>2G03l:");
    assert_eq!(vim.position(), (0, 2));
}

#[test]
fn a_combining_mark_goes_with_its_base() {
    for (keys, after) in [
        ("d", "abfg\nhiklm\n"),
        ("sX<Esc>", "abXfg\nhiXklm\n"),
        ("rX", "abXfg\nhiXklm\n"),
        ("AX<Esc>", "abe\u{301}Xfg\nhijXklm\n"),
        ("~", "abE\u{301}fg\nhiJklm\n"),
    ] {
        let mut vim = on("abe\u{301}fg\nhijklm\n");
        typed(&mut vim, &format!("2l<C-v>j{keys}"));
        assert_eq!(vim.text(), after, "{keys}");
        assert_eq!(vim.position(), (0, 2));
    }
}

#[test]
fn either_half_of_a_wide_character_yanks_as_a_space() {
    for (keys, yanked, after, position) in [
        ("3l<C-v>2G03l", " é\npq", "gh jkl\nmnor\n", 3),
        ("l<C-v>2G02l", "h \nno", "g éjkl\nmpqr\n", 1),
    ] {
        let mut vim = on(WIDE);
        typed(&mut vim, &format!("{keys}d"));
        assert_eq!(vim.stored('"'), yanked);
        assert_eq!(vim.text(), after);
        assert_eq!(vim.position(), (0, position));
    }
}

#[test]
fn the_whole_wide_character_is_drawn_but_only_one_cell_changes() {
    let mut vim = on(MID);
    typed(&mut vim, "3l<C-v>2j");
    let view = vim.view(10);
    assert!(view.spans.iter().any(|span| span.style == SELECTION
        && span.from == 11
        && span.to == 14));
    let changes = edits(&mut vim, "cX<Esc>");
    assert_eq!(vim.stored('1'), "d\n \nl");
    assert_eq!(vim.text(), "abcXefgh\nab Xcdef\nijkXmnop\n");
    assert!(!changes[0].join);
    assert!(changes[1..].iter().all(|edit| edit.join));
}

#[test]
fn a_tab_at_either_end_includes_every_cell_to_its_stop() {
    for (stop, expected) in [(8, "\t\nghijkl"), (4, "\t\ngh")] {
        for keys in ["2l<C-v>j", "2G02l<C-v>k"] {
            let mut vim = on("ab\tcd\nefghijklmn\n");
            vim.set(&format!("ts={stop}"));
            typed(&mut vim, &format!("{keys}y"));
            assert_eq!(vim.stored('0'), expected, "{stop} {keys}");
        }
    }
}

#[test]
fn delete_leaves_every_cell_outside_the_block_in_place() {
    for (keys, yanked, middle) in [
        ("3l<C-v>2j", "d\n \nn", "ab     cd"),
        ("l<C-v>2jl", "bc\nb \nlm", "a     cd"),
        ("7l<C-v>2jl", "hi\n c\nrs", "ab     d"),
        ("6l<C-v>2G0", "abcdefg\nab     ", " cd"),
    ] {
        let mut vim = on(TAB);
        typed(&mut vim, &format!("{keys}x"));
        assert_eq!(vim.stored('"'), yanked, "{keys}");
        assert_eq!(vim.text().lines().nth(1), Some(middle), "{keys}");
    }
}

#[test]
fn a_partial_tab_is_split_around_the_new_text() {
    for (keys, middle) in [
        ("IX<Esc>", "ab X     cd"),
        ("AX<Esc>", "ab  X    cd"),
        ("cX<Esc>", "ab X    cd"),
        ("rX", "ab X    cd"),
        ("~", "ab\tcd"),
        ("<lt>", "ab cd"),
        (">", "ab\t\tcd"),
    ] {
        let mut vim = on(TAB);
        typed(&mut vim, &format!("3l<C-v>2j{keys}"));
        assert_eq!(vim.text().lines().nth(1), Some(middle), "{keys}");
        assert_eq!(vim.position(), (0, 3));
    }
}

#[test]
fn a_full_tab_or_wide_character_is_replaced_by_cell() {
    for (text, after) in [
        (WIDE, "ghXXéjkl\nmnXXqr\n"),
        ("ab\tcd\nefghijklmn\n", "abXXXXXXcd\nefXXXXXXmn\n"),
    ] {
        let mut vim = on(text);
        typed(&mut vim, "2l<C-v>jrX");
        assert_eq!(vim.text(), after);
    }
}

#[test]
fn a_block_can_insert_before_or_after_part_of_a_wide_character() {
    for (keys, middle) in [
        ("3l<C-v>2jIX<Esc>", "ab X界cdef"),
        ("2l<C-v>2jAX<Esc>", "ab X界cdef"),
        ("3l<C-v>2j<lt>", "ab cdef"),
        ("3l<C-v>2j>", "ab\t界cdef"),
    ] {
        let mut vim = on(MID);
        typed(&mut vim, keys);
        assert_eq!(vim.text().lines().nth(1), Some(middle), "{keys}");
    }
}

#[test]
fn a_shift_or_case_change_uses_the_same_columns_as_a_yank() {
    for (keys, after) in [
        ("~", "gh界Éjkl\nmnopQr\n"),
        (">", "gh界\t    éjkl\nmnop\t    qr\n"),
        ("IX<Esc>", "gh界Xéjkl\nmnopXqr\n"),
        ("AX<Esc>", "gh界éXjkl\nmnopqXr\n"),
    ] {
        let mut vim = on(WIDE);
        typed(&mut vim, &format!("3l<C-v>j{keys}"));
        assert_eq!(vim.text(), after);
        assert_eq!(vim.position(), (0, 3));
    }
}

#[test]
fn a_short_line_yanks_spaces_but_stays_short_on_a_change() {
    let mut vim = on("abcdefgh\nab\nabcdefgh\n");
    typed(&mut vim, "3l<C-v>2j2lcX<Esc>");
    assert_eq!(vim.stored('"'), "def\n   \ndef");
    assert_eq!(vim.text(), "abcXgh\nab\nabcXgh\n");
}

#[test]
fn append_pads_a_short_row_but_dollar_appends_at_its_end() {
    for (keys, middle) in
        [("3l<C-v>2j2lAX<Esc>", "ab    X"), ("3l<C-v>2j$AX<Esc>", "abX")]
    {
        let mut vim = on("abcdefgh\nab\nabcdefgh\n");
        typed(&mut vim, keys);
        assert_eq!(vim.text().lines().nth(1), Some(middle));
    }
}

#[test]
fn dollar_does_not_draw_a_selected_newline() {
    let mut vim = on("abcdefgh\na\nabc\n");
    typed(&mut vim, "2l<C-v>2j$");
    let spans = vim.view(10).spans;
    assert!(spans.iter().any(|s| s.from == 2 && s.to == 8));
    assert!(spans.iter().any(|s| s.from == 13 && s.to == 14));
    assert!(spans.iter().all(|s| s.to <= 8 || s.from == 13 || s.from == s.to));
    typed(&mut vim, "y");
    assert_eq!(vim.stored('"'), "cdefgh\n       \nc");
}

#[test]
fn a_character_put_includes_a_line_ending_exactly_at_the_left_edge() {
    for key in ["p", "P"] {
        let mut vim = on("abcdefgh\nab\nZ\n");
        typed(&mut vim, &format!("G0\"aylgg05l<C-v>j\"a{key}"));
        assert_eq!(vim.text(), "abZgh\nabZ\nZ\n", "{key}");
        assert_eq!(vim.position(), (0, 2));
        let held = if key == "p" { "cdef\n" } else { "Z" };
        assert_eq!(vim.stored('"'), held);
    }
}

#[test]
fn a_character_put_splits_a_partial_tab_and_keeps_its_named_source() {
    for key in ["p", "P"] {
        let mut vim = on(&format!("{TAB}Z\n"));
        typed(&mut vim, &format!("G0\"aylgg03l<C-v>2j\"a{key}"));
        assert_eq!(vim.text(), "abcZefghij\nab Z    cd\nklmZopqrst\nZ\n");
        assert_eq!(vim.stored('a'), "Z");
        let held = if key == "p" { "d\n \nn" } else { "Z" };
        assert_eq!(vim.stored('"'), held);
    }
}

#[test]
fn a_normal_put_pads_each_copy_by_cell_width() {
    for (text, keys, expected) in [
        (WIDE, "2l<C-v>jy", "0界界1\n2opop3\n"),
        ("abe\u{301}\nhij\n", "2l<C-v>jy", "0e\u{301}e\u{301}1\n2jj3\n"),
        ("abcdef\nabc\n", "4l<C-v>2G02ly", "0cdecde1\n2c  c  3\n"),
    ] {
        let mut vim = on(&format!("{text}01\n23\n"));
        typed(&mut vim, &format!("{keys}3G02p"));
        assert_eq!(vim.text(), format!("{text}{expected}"));
        assert_eq!(vim.position(), (2, 1));
    }
}

#[test]
fn identical_text_yanked_at_different_tab_columns_keeps_its_width() {
    for (prefix, column, spaces) in [("ab", "2l", "    "), ("a", "l", "     ")]
    {
        let start = format!("{prefix}\tcd\n{prefix}xy\n{prefix}\tgh\n");
        let mut vim = on(&format!("{start}01\n23\n45\n"));
        typed(&mut vim, &format!("{column}<C-v>2j\"by4G0\"b2p"));
        let piece = format!("xy{spaces}");
        assert_eq!(vim.stored('b'), "\t\nxy\n\t");
        assert_eq!(
            vim.text(),
            format!("{start}0\t\t1\n2{piece}{piece}3\n4\t\t5\n")
        );
    }
}

#[test]
fn append_at_a_partial_first_row_copies_only_the_typed_text() {
    let mut vim = on(WIDE);
    typed(&mut vim, "l<C-v>2G02lAX<Esc>");
    assert_eq!(vim.text(), "gh界Xéjkl\nmnoXpqr\n");
    assert_eq!(vim.position(), (0, 1));
}

#[test]
fn insert_at_a_partial_first_character_keeps_the_first_cell_there() {
    let mut vim = on(WIDE);
    typed(&mut vim, "3l<C-v>2G03lIX<Esc>");
    assert_eq!(vim.text(), "ghX界éjkl\nmnopqr\n");
    assert_eq!(vim.position(), (0, 2));
}

#[test]
fn a_wide_replacement_fills_the_last_odd_cell_with_a_space() {
    let mut vim = on(WIDE);
    typed(&mut vim, "2l<C-v>2G04lr界");
    assert_eq!(vim.text(), "gh界 jkl\nmn界 r\n");
}

#[test]
fn a_left_shift_keeps_the_cursor_at_the_first_touched_character() {
    let mut vim = on(WIDE);
    typed(&mut vim, "3l<C-v>2G03l<lt>");
    assert_eq!(vim.text(), "gh éjkl\nmnopqr\n");
    assert_eq!(vim.position(), (0, 2));
}

#[test]
fn a_block_can_move_right_to_the_end_of_a_short_last_row() {
    for keys in ["ll", "<Right><Right>"] {
        let mut vim = on("a\nb\nc\nmnopqr\nmnop\nm\n");
        typed(&mut vim, &format!("<C-v>jjy4G<C-v>jj{keys}"));
        assert_eq!(vim.position(), (5, 1));
        typed(&mut vim, "p");
        assert_eq!(vim.text(), "a\nb\nc\naopqr\nbop\nc\n");
        assert_eq!(vim.stored('"'), "mn\nmn\nm");
    }
}

#[test]
fn moving_past_the_last_character_in_charwise_visual_takes_the_newline() {
    for key in ["l", "<Right>"] {
        let mut vim = on("abc\nxyz\n");
        typed(&mut vim, &format!("2lv{key}"));
        assert_eq!(vim.position(), (0, 3));
        typed(&mut vim, "y");
        assert_eq!(vim.stored('"'), "c\n");
        assert_eq!(vim.position(), (0, 2));
        typed(&mut vim, key);
        assert_eq!(vim.position(), (0, 2));
    }
}

#[test]
fn a_block_put_after_a_base_goes_after_its_mark() {
    let mut vim = on("x\ny\nabe\u{301}fg\nhijkl\n");
    typed(&mut vim, "<C-v>jy3G02lp");
    assert_eq!(vim.text(), "x\ny\nabe\u{301}xfg\nhijykl\n");
    assert_eq!(vim.position(), (2, 4));
}

#[test]
fn appending_rows_keeps_the_width_of_the_named_block() {
    let mut vim = on("wl\nxy\nABCDE\nFGHIJ\n012345\n678901\n");
    typed(&mut vim, "<C-v>jl\"ay3G0<C-v>j3l\"Ay");
    let held = vim.register().unwrap();
    assert_eq!(held.text, "wl\nxy\nABCD\nFGHI");
    assert_eq!(held.kind, reovim_plugin_vim::Kind::Block(2));
    typed(&mut vim, "5G0\"ap");
    assert_eq!(vim.text().lines().nth(4), Some("0wl12345"));
}

#[test]
fn a_block_of_empty_lines_still_has_one_cell_of_width() {
    let mut vim = on("\n\nx\ny\n");
    typed(&mut vim, "<C-v>j$y");
    let held = vim.register().unwrap();
    assert_eq!(held.text, "\n");
    assert_eq!(held.kind, reovim_plugin_vim::Kind::Block(1));
    typed(&mut vim, "3G0P");
    assert_eq!(vim.text(), "\n\n x\n y\n");
}

#[test]
fn append_pads_the_first_row_before_typing_and_joins_the_other_rows() {
    let mut vim = on("ab\nabcdef\n");
    let changes = edits(&mut vim, "<C-v>j3lAX<Esc>");
    assert_eq!(vim.text(), "ab  X\nabcdXef\n");
    assert_eq!(vim.position(), (0, 0));
    assert!(!changes[0].join);
    assert!(changes[1..].iter().all(|edit| edit.join));
}

#[test]
fn append_inside_the_first_tab_copies_only_the_typed_text() {
    let mut vim = on("ab\tcdef\nabcdefghij\n");
    typed(&mut vim, "l<C-v>2G03lAX<Esc>");
    assert_eq!(vim.text(), "ab\tXcdef\nabcdXefghij\n");
}

#[test]
fn a_put_remains_in_the_selected_column_after_cutting_the_first_tab() {
    for key in ["p", "P", "cX<Esc>"] {
        let mut vim = on("ab\tcd\nabcdefghijklmn\nX\n");
        typed(&mut vim, &format!("G0ylgg04l<C-v>2G03l{key}"));
        assert_eq!(vim.text(), "ab X\nabcXklmn\nX\n");
        assert_eq!(vim.position(), (0, 3));
    }
}

#[test]
fn a_partial_last_cell_does_not_extend_a_short_row_on_replace() {
    let mut vim = on("ab\nabcdef\n");
    typed(&mut vim, "l<C-v>2G02lr界");
    assert_eq!(vim.text(), "a\na界def\n");
    assert_eq!(vim.position(), (0, 0));
    let mut vim = on("abc\nabcdef\n");
    typed(&mut vim, "<C-v>j$r界");
    assert_eq!(vim.text(), "界\n界界界\n");
}

#[test]
fn a_right_shift_skips_empty_rows_and_keeps_the_first_byte_column() {
    let mut vim = on("abc\n\nxyz\n");
    typed(&mut vim, "<C-v>2j>");
    assert_eq!(vim.text(), "\tabc\n\n\txyz\n");
    let mut vim = on("ab \tcd\nabcdefghijklmn\n");
    typed(&mut vim, "3l<C-v>2G03l>");
    assert_eq!(vim.text(), "ab\t\tcd\nabc\t   defghijklmn\n");
    assert_eq!(vim.position(), (0, 3));
}

#[test]
fn a_left_shift_that_fits_in_the_blanks_keeps_the_wide_character() {
    let mut vim = on("abcdef\nab界\tg\nabcdef\n");
    vim.set("ts=4 sw=2");
    typed(&mut vim, "3l<C-v>2j<lt>");
    assert_eq!(vim.text(), "abcdef\nab界  g\nabcdef\n");
}

#[test]
fn a_supplied_block_can_derive_its_width_from_the_rows() {
    use reovim_plugin_vim::{Kind, Register};

    let mut vim = on("ab\ncd\n");
    let register = Register { text: "界\nx".into(), kind: Kind::Block(0) };
    vim.yank_point(register, false);
    typed(&mut vim, "p");
    assert_eq!(vim.text(), "a界b\ncx d\n");
}

#[test]
fn the_view_sends_tab_edges_but_leaves_wide_characters_whole() {
    use reovim_sdk::sgr::selection_edges;

    for (stop, keys, edges) in [
        (8, "3l<C-v>2j", (1, 4)),
        (8, "l<C-v>2j3l", (0, 3)),
        (4, "3l<C-v>2j", (1, 0)),
    ] {
        let mut vim = on(TAB);
        vim.set(&format!("ts={stop}"));
        typed(&mut vim, keys);
        let view = vim.view(3);
        let middle = &view.spans[1];
        assert_eq!(selection_edges(middle.style), Some(edges));
        assert_eq!(middle.to, 14);
        assert_eq!(view.spans[0].style, SELECTION);
    }
    let mut vim = on(MID);
    typed(&mut vim, "2l<C-v>2j");
    assert_eq!(vim.view(3).spans[1].style, SELECTION);
}

/// The selected cells of each shown row, as byte ends.
fn drawn(vim: &mut common::Vim, height: usize) -> Vec<(u64, u64)> {
    vim.view(height).spans.iter().map(|s| (s.from, s.to)).collect()
}

#[test]
fn a_charwise_shift_stops_at_the_line_its_newline_ends() {
    for (text, keys, after) in [
        ("abc\ndef\nghi\n", "2lvl>", "\tabc\ndef\nghi\n"),
        ("abc\ndef\nghi\n", "v3l>", "\tabc\ndef\nghi\n"),
        ("abc\ndef\nghi\n", "v$>", "\tabc\ndef\nghi\n"),
        ("abc\ndef\nghi\n", "vj$2>", "\t\tabc\n\t\tdef\nghi\n"),
        ("\tabc\n\tdef\nghi\n", "3lvl<lt>", "abc\n\tdef\nghi\n"),
        ("\tabc\n\n\tghi\n", "jvk<lt>", "abc\n\n\tghi\n"),
    ] {
        let mut vim = on(text);
        typed(&mut vim, keys);
        assert_eq!(vim.text(), after, "{keys}");
    }
}

#[test]
fn a_line_ending_at_the_left_edge_shows_a_cell_only_at_a_corner() {
    for (text, keys, expected) in [
        ("abcd\nab\nabcd\n", "2l<C-v>2jl", vec![(2, 4), (7, 7), (10, 12)]),
        ("abc\n\nabc\n", "<C-v>2jl", vec![(0, 2), (4, 4), (5, 7)]),
        ("ab\nab\nabcd\n", "2G2l<C-v>kj", vec![(4, 5)]),
        ("ab\nab\nabcd\n", "3G2l<C-v>2k", vec![(2, 3), (5, 5), (8, 9)]),
        ("ab\nab\nabcd\n", "3G2l<C-v>2ko", vec![(2, 3), (5, 5), (8, 9)]),
        ("abcd\nab\na\n", "2l<C-v>jl", vec![(2, 3), (7, 8)]),
        ("\n\n\n", "<C-v>2j", vec![(0, 1), (1, 1), (2, 3)]),
        ("ab\nabcd\n", "2G2l<C-v>k$", vec![(2, 3), (5, 7)]),
        ("ab\na\nabcd\n", "3G2l<C-v>2kjj", vec![(7, 8)]),
        ("abcd\na\nabcd\n", "2l<C-v>2j", vec![(2, 3), (6, 6), (9, 10)]),
    ] {
        let mut vim = on(text);
        typed(&mut vim, keys);
        assert_eq!(drawn(&mut vim, 10), expected, "{text:?} {keys}");
    }
}

#[test]
fn the_view_sends_only_the_rows_it_shows() {
    let mut vim = on("ab\nab\nab\nab\nab\n");
    typed(&mut vim, "<C-v>4jgg");
    assert_eq!(drawn(&mut vim, 3).len(), 1);
    typed(&mut vim, "4j");
    typed(&mut vim, "o");
    assert_eq!(drawn(&mut vim, 3), [(0, 1), (3, 4), (6, 7)]);
    let mut vim = on("abc\nab\nab\nab\nabc\n");
    typed(&mut vim, "2l<C-v>4j");
    assert_eq!(drawn(&mut vim, 3), [(9, 9), (12, 12), (15, 16)]);
}

#[test]
fn moving_back_over_text_typed_before_a_tab_copies_what_is_after_it() {
    let mut vim = on("e\ta\nabcdefghijkl\n");
    typed(&mut vim, "2G3l<C-v>1G02lIwxyz<Left><Left><Left><Esc>");
    assert_eq!(vim.text(), "ewxyz\ta\nabcyzdefghijkl\n");
}

#[test]
fn a_block_operator_leaves_the_cursor_on_the_last_character() {
    for (keys, after) in [
        ("y", "a\nabcd\n"),
        ("~", "a\nabCD\n"),
        ("u", "a\nabcd\n"),
        ("U", "a\nabCD\n"),
        ("<lt>", "a\nabcd\n"),
    ] {
        for start in ["2G3l<C-v>k", "2G3l<C-v>1G0ll"] {
            let mut vim = on("ab\nabcd\n");
            typed(&mut vim, &format!("{start}{keys}"));
            assert_eq!(vim.position(), (0, 1), "{start}{keys}");
            typed(&mut vim, "x");
            assert_eq!(vim.text(), after, "{start}{keys}");
        }
    }
    let mut vim = on("ab\nabcd\n");
    typed(&mut vim, "2G2l<C-v>1G0llyiX<Esc>");
    assert_eq!(vim.text(), "aXb\nabcd\n");
}

#[test]
fn a_put_counts_each_tab_of_a_piece_as_a_full_stop() {
    let text = "a\tb\nc\tdef\n12345\n67890\n";
    let mut vim = on(text);
    typed(&mut vim, "<C-v>j$y3G0p");
    assert_eq!(vim.text(), "a\tb\nc\tdef\n1a\tb 2345\n6c\tdef7890\n");
    let mut vim = on(text);
    typed(&mut vim, "<C-v>j$d1G02P");
    assert_eq!(vim.text(), "a\tb a\tb\nc\tdefc\tdef\n12345\n67890\n");
}

#[test]
fn a_put_gives_a_mark_no_cell_of_its_own() {
    let mut vim = on("e\u{301}\nabc\n12\n34\n");
    typed(&mut vim, "<C-v>j$y3G0p");
    assert_eq!(vim.text(), "e\u{301}\nabc\n1e\u{301}  2\n3abc4\n");
}

#[test]
fn a_left_shift_keeps_the_blanks_it_does_not_take() {
    let blanks = |n| " ".repeat(n);
    for (text, keys, line) in [
        (format!("x{}b", blanks(20)), "l", format!("x{}b", blanks(12))),
        (format!("{}b", blanks(16)), "", format!("{}b", blanks(8))),
        ("\t\t\tb".into(), "", "\t\tb".into()),
        ("x \t\t  b".into(), "l", "x \t  b".into()),
    ] {
        let mut vim = on(&format!("{text}\n{text}\n"));
        typed(&mut vim, &format!("{keys}<C-v>j<lt>"));
        assert_eq!(vim.text(), format!("{line}\n{line}\n"), "{text:?}");
    }
}

#[test]
fn insert_copies_what_was_typed_from_the_left_edge_on() {
    let wide = ("ab界cd\nabcdefghijkl\n", "2G3l<C-v>1G03l", 3);
    let tab = ("e\ta\nabcdefghijkl\n", "2G3l<C-v>1G02l", 3);
    let far = ("e\ta\nabcdefghijkl\n", "2G5l<C-v>1G02l", 5);
    let end = ("\tabc\nabcdefghijkl\n", "2G2l<C-v>1G0$", 2);
    for ((text, select, column), typing, copied) in [
        (wide, "éa", "a"),
        (wide, "界a", "界a"),
        (wide, "ae\u{301}b", "e\u{301}b"),
        (tab, "foo", "o"),
        (tab, "é", ""),
        (tab, "éabc", "bc"),
        (tab, "a界bc", "界bc"),
        (tab, "<Tab>b", "\tb"),
        (far, "ééééé", "é"),
        (far, "界界界", "界"),
        (end, "QRS", "QRS"),
    ] {
        let mut vim = on(text);
        typed(&mut vim, &format!("{select}I{typing}<Esc>"));
        let (before, after) = "abcdefghijkl".split_at(column);
        let expected = format!("{before}{copied}{after}");
        assert_eq!(vim.text().lines().nth(1), Some(&*expected), "{typing}");
    }
}

#[test]
fn a_block_of_one_empty_line_puts_its_one_cell() {
    for (keys, after, position) in [
        ("p", "\na bc\n", (1, 1)),
        ("P", "\n abc\n", (1, 0)),
        ("3p", "\na   bc\n", (1, 1)),
        ("$p", "\nabc\n", (1, 2)),
    ] {
        let mut vim = on("\nabc\n");
        typed(&mut vim, &format!("<C-v>yj0{keys}"));
        assert_eq!(vim.text(), after, "{keys}");
        assert_eq!(vim.position(), position, "{keys}");
    }
    let mut vim = on("ab\n");
    let kind = reovim_plugin_vim::Kind::Block(0);
    let empty = reovim_plugin_vim::Register { text: String::new(), kind };
    vim.yank_point(empty, false);
    assert_eq!(typed(&mut vim, "p"), reovim_plugin_vim::Effect::Nothing);
}

#[test]
fn a_corner_on_a_mark_takes_the_cell_of_its_base() {
    let mut vim = on("abe\u{301}fg\nhijklm\n");
    typed(&mut vim, "3l<C-v>1G03ly");
    assert_eq!(vim.stored('"'), "e\u{301}");
}

#[test]
fn a_half_covered_wide_letter_keeps_its_case() {
    let mut vim = on("bｂ\nxyz\n");
    typed(&mut vim, "2G2l<C-v>1GlU");
    assert_eq!(vim.text(), "bｂ\nxyZ\n");
}

#[test]
fn a_cut_wide_character_takes_its_mark_with_it() {
    let mut vim = on("ab界\u{301}cd\nabcdefgh\n");
    typed(&mut vim, "2G3l<C-v>1G05lx");
    assert_eq!(vim.stored('"'), " cd\ndef");
    assert_eq!(vim.text(), "ab \nabcgh\n");
}

#[test]
fn a_character_put_leaves_the_cursor_on_the_base_of_a_mark() {
    let mut vim = on("abcd\nabcd\nxe\u{301}\n");
    typed(&mut vim, "3Gyy0v2lygg0l<C-v>jp");
    assert_eq!(vim.text(), "axe\u{301}cd\naxe\u{301}cd\nxe\u{301}\n");
    assert_eq!(vim.position(), (0, 2));
}

#[test]
fn a_block_yank_flashes_every_character_it_touches() {
    let mut vim = on(MID);
    typed(&mut vim, "3l<C-v>2jy");
    assert_eq!(vim.take_yank(), Some(vec![(3, 4), (11, 14), (22, 23)]));
}

#[test]
fn a_word_past_the_end_of_the_text_keeps_the_selection() {
    for select in ["$vliw", "$v$iw", "$vliW", "$v5liw", "$v$2iw"] {
        for (op, after) in [("d", "ab"), ("~", "abC"), ("y", "abc")] {
            let mut vim = on("abc");
            typed(&mut vim, &format!("{select}{op}"));
            assert_eq!(vim.text(), after, "{select}{op}");
        }
    }
    // Backwards from there it takes the word.
    for (op, after) in [("d", "\n"), ("~", "ABC"), ("y", "abc")] {
        let mut vim = on("abc");
        typed(&mut vim, &format!("$vloiwo{op}"));
        assert_eq!(vim.text(), after, "{op}");
    }
    let mut vim = on("abé");
    typed(&mut vim, "$<C-v>liwd");
    assert_eq!(vim.text(), "ab");
    let mut vim = on("");
    typed(&mut vim, "viw~");
    assert_eq!(vim.text(), "");
    // Past a line's end the next object is the empty line below.
    let mut vim = on("aB x\n\n");
    typed(&mut vim, "$<C-v>liwd");
    assert_eq!(vim.text(), "\n\n");
    let mut vim = on("");
    typed(&mut vim, "vipy");
    assert_eq!(vim.stored('"'), "\n", "whole lines, though empty");
    // nvim: an object with nothing in it leaves the selection.
    let mut vim = on("a()b\n");
    typed(&mut vim, "lvi(rX");
    assert_eq!(vim.text(), "aX)b\n");
}

#[test]
fn a_repeat_after_an_empty_line_takes_one_character() {
    for (text, keys, after) in [
        ("\nabc\ndef\n", "v5lx.", "bc\ndef\n"),
        ("\nab\ndef\nghi\n", "v5lxj.", "ab\nef\nghi\n"),
        ("\nabc\ndef\n", "v5lcX<Esc>.", "Xabc\ndef\n"),
        ("\nab\ncdef\n", "v5l~j.", "\nAb\ncdef\n"),
        ("abc\ndef\nghi\njkl\n", "v5lxj.", "def\njkl\n"),
        ("abc\ndefghijk\nz\n", "v5lx.", "jk\nz\n"),
        ("\ndefg\nz\n", "v5lxvly.", "efg\nz\n"),
        // A change of a line with text forgets it.
        ("\n\nabcdefgh\nz\n", "v5lxjv2lx.", "\ngh\nz\n"),
        ("\nabcd\nz\n", "v$x.", "z\n"),
        ("abcdefgh\nz\n", "jv5lxgg.", "gh\n\n"),
        ("\nabc\nd\n", "v5lrXj.", "\nXbc\nd\n"),
        ("xy\n\nabc\ndefg\n", "ylj0v5lpj0.", "xy\nxabc\n\nefg\n"),
    ] {
        let mut vim = on(text);
        typed(&mut vim, keys);
        assert_eq!(vim.text(), after, "{text:?} {keys}");
    }
}

#[test]
fn a_block_put_over_characters_stays_a_block() {
    for (text, keys, after, position, taken) in [
        ("\nabc\n", "<C-v>yjvp", "\n bc\n", (1, 0), "a"),
        ("\nabc\n", "<C-v>yj$vp", "\nab\n", (1, 1), "c"),
        ("\nabc\n", "<C-v>yj$vP", "\nab\n", (1, 1), ""),
        (
            "abcd\nefgh\nijkl\n",
            "<C-v>jlyjjlvp",
            "abcd\nefgh\niabkl\n ef\n",
            (2, 1),
            "j",
        ),
        (
            "abcd\nefgh\nijkl\nmnop\n",
            "<C-v>jlyjVp",
            "abcd\nab\nef\nijkl\nmnop\n",
            (1, 0),
            "efgh\n",
        ),
        ("abcd\n", "<C-v>yv2lp", "ad\n", (0, 0), "abc"),
    ] {
        let mut vim = on(text);
        let made = edits(&mut vim, keys);
        assert_eq!(vim.text(), after, "{keys}");
        assert_eq!(vim.position(), position, "{keys}");
        assert_eq!(vim.stored('"'), taken, "{keys}");
        assert_eq!(made.iter().filter(|e| !e.join).count(), 1, "one undo");
    }
}

#[test]
fn deleting_a_block_with_nothing_in_it_keeps_the_register() {
    for (keys, after) in [
        ("<C-v>dP", "x\nx\nabc\n"),
        ("<C-v>$dP", "x\nx\nabc\n"),
        ("\"a<C-v>dP", "x\nx\nabc\n"),
        ("<C-v>cY<Esc>jP", "x\nY\n abc\n"),
    ] {
        let mut vim = on("x\n\nabc\n");
        typed(&mut vim, &format!("ylj{keys}"));
        assert_eq!(vim.text(), after, "{keys}");
    }
    let mut vim = on("x\n\n\nabc\n");
    typed(&mut vim, "ylj<C-v>jd");
    assert_eq!(vim.stored('"'), "\n", "two empty lines");
    let mut vim = on("x\na\n");
    typed(&mut vim, "ylj<C-v>lold");
    assert_eq!(vim.stored('"'), "", "a line with text on it");
}

#[test]
fn a_block_with_no_letters_changes_nothing() {
    let mut vim = on("abc\n\n");
    assert_eq!(edits(&mut vim, "2lj<C-v>~"), []);
    assert_eq!(edits(&mut vim, "gg2l<C-v>jU").len(), 1);
}
