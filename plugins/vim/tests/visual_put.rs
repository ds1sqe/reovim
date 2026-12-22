//! What a Visual put replaces, and what the next put reads.
mod common;

use common::{edit, on, typed};
use reovim_plugin_vim::{Effect, Kind};

#[test]
fn a_backwards_put_owns_the_selected_contents_with_either_ending() {
    let prefix = "  界\nnew\nabove\n";
    for eol in ["", "\n"] {
        let mut vim = on(&format!("{prefix}old\n終{eol}"));
        let effect = typed(&mut vim, "2yyGVkp");
        assert_eq!(vim.text(), format!("{prefix}  界\nnew{eol}"));
        assert_eq!(vim.position(), (3, 2));
        assert_eq!(vim.stored('"'), "old\n終\n");
        assert_eq!(vim.stored('1'), "old\n終\n");
        assert_eq!(vim.stored('0'), "  界\nnew\n");
        assert_eq!(
            effect,
            edit(prefix.len(), "old\n終".len(), "  界\nnew", false)
        );
        typed(&mut vim, "p");
        assert_eq!(vim.text(), format!("{prefix}  界\nold\n終\nnew{eol}"));
        assert_eq!(vim.position(), (4, 0));
    }
}

#[test]
fn a_put_over_the_whole_file_keeps_its_ending() {
    for eol in ["", "\n"] {
        let mut vim = on(&format!("  élan\nold text\nlast{eol}"));
        typed(&mut vim, "yyggVGP");
        assert_eq!(vim.text(), format!("  élan{eol}"));
        assert_eq!(vim.position(), (0, 2));
        assert_eq!(vim.stored('"'), "  élan\n");
        assert_eq!(vim.stored('1'), "");
    }
}

#[test]
fn a_blank_first_line_is_where_the_cursor_lands() {
    let mut vim = on("\nnew\nabove\nold\n");
    typed(&mut vim, "2yyGVp");
    assert_eq!(vim.text(), "\nnew\nabove\n\nnew\n");
    assert_eq!(vim.position(), (3, 0));
}

#[test]
fn a_put_from_a_named_register_keeps_its_source() {
    for (key, held, one, two, next) in [
        ("p", "old\n", "old\n", "hist\n", "old"),
        ("P", "kept\n", "hist\n", "", "kept"),
    ] {
        let mut vim = on("hist\nxsource\nkept\nabove\nold\n");
        typed(&mut vim, &format!("ddx\"ayyjyyGV\"a{key}"));
        assert_eq!(vim.text(), "source\nkept\nabove\nsource\n");
        assert_eq!(vim.stored('a'), "source\n");
        assert_eq!(vim.stored('"'), held);
        assert_eq!(vim.stored('0'), "kept\n");
        assert_eq!(vim.stored('1'), one);
        assert_eq!(vim.stored('2'), two);
        assert_eq!(vim.stored('-'), "x");
        typed(&mut vim, "p");
        assert_eq!(
            vim.text(),
            format!("source\nkept\nabove\nsource\n{next}\n")
        );
    }
}

#[test]
fn the_next_put_keeps_every_blank_line_the_selection_held() {
    let mut vim = on("first\nold\n\n\nend");
    typed(&mut vim, "yy2GVjjp");
    assert_eq!(vim.text(), "first\nfirst\nend");
    assert_eq!(vim.stored('"'), "old\n\n\n");
    assert_eq!(vim.stored('1'), "old\n\n\n");
    typed(&mut vim, "G2p");
    assert_eq!(vim.text(), "first\nfirst\nend\nold\n\n\nold\n\n\n");
    assert_eq!(vim.position(), (3, 0));
}

#[test]
fn an_ordinary_put_keeps_the_yanks_last_empty_lines() {
    let mut vim = on("one\n\n\nend");
    typed(&mut vim, "3yyG2p");
    assert_eq!(vim.text(), "one\n\n\nend\none\n\n\none\n\n\n");
    assert_eq!(vim.position(), (4, 0));
}

#[test]
fn one_blank_line_can_be_put_again() {
    let mut vim = on("new\nabove\n\n");
    typed(&mut vim, "yyGVp");
    assert_eq!(vim.stored('"'), "\n");
    assert_eq!(vim.register().unwrap().kind, Kind::Line);
    typed(&mut vim, "p");
    assert_eq!(vim.text(), "new\nabove\nnew\n\n");
    assert_eq!(vim.position(), (3, 0));

    let mut vim = on("\nabove\nold");
    typed(&mut vim, "yyGVP");
    assert_eq!(vim.text(), "\nabove\n\n");
    assert_eq!(vim.stored('"'), "\n");
    typed(&mut vim, "P");
    assert_eq!(vim.text(), "\nabove\n\n\n");
    assert_eq!(vim.position(), (2, 0));
}

#[test]
fn missing_or_empty_characters_do_not_put_a_line() {
    for (keys, kind) in [
        ("p", None),
        ("P", None),
        ("yi\"p", Some(Kind::Char)),
        ("yi\"P", Some(Kind::Char)),
    ] {
        let mut vim = on("\"\" end");
        assert_eq!(typed(&mut vim, keys), Effect::Nothing);
        assert_eq!(vim.register().map(|r| r.kind), kind);
        assert_eq!(vim.stored('"'), "");
        assert_eq!(vim.text(), "\"\" end");
    }
}

#[test]
fn a_selected_newline_stays_in_the_character_register() {
    for (keys, kind, draft, next, position) in [
        ("yljv$p", Kind::Char, "test\ntcd\n", "test\ntab\ncd\n", (1, 1)),
        ("yljVp", Kind::Line, "test\nt\ncd\n", "test\nt\nab\ncd\n", (2, 0)),
    ] {
        let mut vim = on("test\nab\ncd\n");
        typed(&mut vim, keys);
        assert_eq!(vim.text(), draft);
        assert_eq!(vim.register().unwrap().kind, kind);
        assert_eq!(vim.stored('"'), "ab\n");
        assert_eq!(vim.stored('1'), "ab\n");
        assert_eq!(vim.stored('-'), "");
        typed(&mut vim, "p");
        assert_eq!(vim.text(), next);
        assert_eq!(vim.position(), position);
    }
}

#[test]
fn capital_p_over_characters_leaves_the_small_delete_alone() {
    let mut vim = on("hist\nxone two\nthree\n");
    typed(&mut vim, "ddxyiwwviwP");
    assert_eq!(vim.text(), "one one\nthree\n");
    assert_eq!(vim.position(), (0, 6));
    assert_eq!(vim.stored('"'), "one");
    assert_eq!(vim.stored('-'), "x");
    assert_eq!(vim.stored('1'), "hist\n");
}

#[test]
fn capital_p_over_a_block_keeps_the_yank_and_history() {
    let mut vim = on("hist\nxabc\ndef\nghi\n");
    typed(&mut vim, "ddxylj<C-v>jP");
    assert_eq!(vim.text(), "abc\naef\nahi\n");
    assert_eq!(vim.position(), (1, 0));
    assert_eq!(vim.stored('"'), "a");
    assert_eq!(vim.stored('1'), "hist\n");
    assert_eq!(vim.stored('2'), "");
    assert_eq!(vim.stored('-'), "x");
    typed(&mut vim, "p");
    assert_eq!(vim.text(), "abc\naaef\nahi\n");
}

#[test]
fn a_block_put_of_characters_lands_on_the_last_one_in_the_first_row() {
    let lower = "界éZ\n界édef\n界éghi\n";
    let upper = "界éZ\n界é界éef\n界éhi\n";
    for (key, next) in [("p", lower), ("P", upper)] {
        let mut vim = on("界éZ\ndef\nghi\n");
        typed(&mut vim, &format!("y2lj<C-v>j{key}"));
        assert_eq!(vim.text(), "界éZ\n界éef\n界éhi\n");
        assert_eq!(vim.position(), (1, 1));
        typed(&mut vim, "p");
        assert_eq!(vim.text(), next);
    }
}

#[test]
fn one_blank_line_in_place_of_the_whole_file_is_still_one_line() {
    for original in ["\nold", "\nold\n"] {
        let mut vim = on(original);
        typed(&mut vim, "yyggVGP");
        assert_eq!(vim.text(), "\n");
        assert_eq!(vim.position(), (0, 0));
        assert_eq!(vim.stored('"'), "\n");
        assert_eq!(vim.fixed_eol(), None);
        typed(&mut vim, "p");
        assert_eq!(vim.text(), "\n\n");
        assert_eq!(vim.position(), (1, 0));
    }
}

#[test]
fn undo_and_redo_return_to_the_line_where_visual_began() {
    let original = "abc\nnew\nup\nabc\nold";
    let pasted = "abc\nnew\nup\nabc\nnew";
    for (keys, anchor) in [("2yy4GllVjp", (3, 2)), ("2yyGVkP", (4, 0))] {
        let mut vim = on(original);
        typed(&mut vim, keys);
        assert_eq!(vim.text(), pasted);
        assert_eq!(vim.position(), (3, 0));
        assert!(!vim.loaded(pasted.as_bytes()), "an unchanged reload");
        for _ in 0..2 {
            assert_eq!(typed(&mut vim, "u"), Effect::Undo);
            assert!(vim.loaded(original.as_bytes()));
            assert_eq!(vim.position(), anchor);
            assert_eq!(typed(&mut vim, "<C-r>"), Effect::Redo);
            assert!(vim.loaded(pasted.as_bytes()));
            assert_eq!(vim.position(), anchor);
        }
        typed(&mut vim, "u");
        assert!(vim.loaded(original.as_bytes()));
        typed(&mut vim, "gg0rx");
        assert_eq!(vim.text(), "xbc\nnew\nup\nabc\nold");
        typed(&mut vim, "u");
        assert!(vim.loaded(original.as_bytes()));
        assert_eq!(vim.position(), (0, 0));
    }
}

#[test]
fn redoing_a_shorter_put_keeps_the_anchor_only_as_far_as_the_next_line() {
    let original = "A\nnew\nup\nB\nold\nlast";
    for (keys, pasted, anchor, row) in [
        ("2yyGVkkp", "A\nnew\nup\nA\nnew", 5, 4),
        ("yyGVkkP", "A\nnew\nup\nA", 5, 3),
        ("2yyGVggP", "A\nnew", 5, 0),
        ("yy5GVkp", "A\nnew\nup\nA\nlast", 4, 4),
    ] {
        let mut vim = on(original);
        typed(&mut vim, keys);
        assert_eq!(vim.text(), pasted);
        typed(&mut vim, "u");
        assert!(vim.loaded(original.as_bytes()));
        assert_eq!(vim.position(), (anchor, 0));
        typed(&mut vim, "<C-r>");
        assert!(vim.loaded(pasted.as_bytes()));
        assert_eq!(vim.position(), (row, 0));
    }
}

#[test]
fn two_undos_and_a_redo_restore_the_visual_put_and_its_anchor() {
    let mut vim = on("A\nnew\nup\nA\nold");
    typed(&mut vim, "2yy4GVjpp");
    assert_eq!(vim.text(), "A\nnew\nup\nA\nA\nold\nnew");
    for (key, text) in [
        ("u", "A\nnew\nup\nA\nnew"),
        ("u", "A\nnew\nup\nA\nold"),
        ("<C-r>", "A\nnew\nup\nA\nnew"),
    ] {
        typed(&mut vim, key);
        assert!(vim.loaded(text.as_bytes()));
        assert_eq!(vim.position(), (3, 0));
        assert_eq!(vim.stored('"'), "A\nold\n");
    }
}

/// The engine receives each successful step's bytes from the host.
fn walk_put(
    vim: &mut common::Vim,
    original: &str,
    undo: (usize, usize),
    redo: (usize, usize),
) {
    let pasted = vim.text().to_owned();
    for _ in 0..2 {
        assert_eq!(typed(vim, "u"), Effect::Undo);
        vim.loaded(original.as_bytes());
        assert_eq!(vim.position(), undo);
        assert_eq!(typed(vim, "<C-r>"), Effect::Redo);
        vim.loaded(pasted.as_bytes());
        assert_eq!(vim.position(), redo);
    }
}

#[test]
fn swapping_ends_and_switching_modes_keep_where_visual_began() {
    let original = "abc\nnew\nup\nabc\nold\n";
    for (selection, row) in
        [("4GllVjo", 3), ("GllVko", 4), ("4GllvjoV", 3), ("Gll<C-v>koV", 4)]
    {
        for key in ['p', 'P'] {
            let mut vim = on(original);
            typed(&mut vim, &format!("2yy{selection}{key}"));
            assert_eq!(vim.text(), "abc\nnew\nup\nabc\nnew\n");
            assert_eq!(vim.position(), (3, 0));
            walk_put(&mut vim, original, (row, 2), (row, 2));
        }
    }
}

#[test]
fn a_character_put_remembers_the_cursor_before_the_motion() {
    let original = "test\nabcdef\nwide\n";
    for (selection, undo, redo) in
        [("llv$", 2, 2), ("llv$o", 2, 2), ("4lvhh", 4, 3), ("l<C-v>lov", 1, 1)]
    {
        for key in ['p', 'P'] {
            let mut vim = on(original);
            typed(&mut vim, &format!("ylj{selection}{key}"));
            walk_put(&mut vim, original, (1, undo), (1, redo));
        }
    }
}

#[test]
fn a_block_put_remembers_its_first_corner_in_either_direction() {
    for (source, selection, undo, put) in [
        ("xy", "j<C-v>j", (1, 0), (1, 1)),
        ("界é", "j<C-v>j", (1, 0), (1, 1)),
        ("xy", "3G2l<C-v>k", (2, 2), (1, 3)),
        ("xy", "3G3l<C-v>kh", (2, 3), (1, 3)),
        ("xy", "jlVjo<C-v>", (1, 1), (1, 2)),
    ] {
        let original = format!("{source}Z\nabcdef\nghijkl\nmnopqr\n");
        for key in ['p', 'P'] {
            let mut vim = on(&original);
            typed(&mut vim, &format!("y2l{selection}{key}"));
            assert_eq!(vim.position(), put);
            walk_put(&mut vim, &original, undo, undo);
        }
    }
}

#[test]
fn redo_uses_the_original_byte_column_on_a_character_boundary() {
    for (first, old, steps, column) in [
        ("界éz123", "abcdef", 2, 0),
        ("abcdef", "界éz123", 2, 5),
        ("a界é", "abcdef", 3, 1),
        ("xy", "abcdef", 4, 1),
        ("界é", "abcdefg", 6, 1),
        ("", "abcdef", 4, 0),
    ] {
        let original = format!("{first}\nnew\nup\n{old}\nold\n");
        for key in ['p', 'P'] {
            let mut vim = on(&original);
            typed(&mut vim, &format!("2yy4G0{steps}lVj{key}"));
            assert_eq!(vim.text(), format!("{first}\nnew\nup\n{first}\nnew\n"));
            walk_put(&mut vim, &original, (3, steps), (3, column));
        }
    }
}

#[test]
fn a_cancelled_selection_cannot_supply_a_later_puts_cursor() {
    let original = "abc\nnew\nup\nabc\nold\nxyz\nsix\nabc\nend\n";
    for cancel in ["<Esc>", "V"] {
        let mut vim = on(original);
        typed(&mut vim, &format!("2yy4GllVjo{cancel}G0lVkP"));
        assert_eq!(vim.position(), (7, 0));
        walk_put(&mut vim, original, (8, 1), (8, 1));
    }
}

#[test]
fn a_reference_range_starts_at_its_own_fixed_end() {
    let original = "abc\nnew\n  up\nold\nend\n";
    let mut vim = on(original);
    typed(&mut vim, "2yyGllVko<Esc>");
    vim.goto("3-4");
    assert_eq!(vim.position(), (2, 2));
    typed(&mut vim, "P");
    assert_eq!(vim.text(), "abc\nnew\nabc\nnew\nend\n");
    walk_put(&mut vim, original, (3, 0), (3, 0));
}

#[test]
fn identical_characters_and_blocks_still_have_a_put_cursor() {
    for (text, keys, cursor) in [
        ("abc abc end\n", "yiwwllviwoP", (0, 6)),
        ("abc\nabc\nabc\n", "ylj<C-v>jp", (1, 0)),
        ("abc\nabc\nabc\n", "<C-v>jyj<C-v>jP", (1, 0)),
        ("abc\na\nabc\n", "2lyl<C-v>2jp", (0, 2)),
    ] {
        let mut vim = on(text);
        typed(&mut vim, keys);
        assert_eq!(vim.text(), text);
        typed(&mut vim, "gg0");
        walk_put(&mut vim, text, cursor, cursor);
    }
}

#[test]
fn gv_uses_the_new_cursor_and_the_extent_of_the_replacement() {
    let original = "abc\nnew\nupp\nabc\nold\nxyz\nsix\nabc\nend\n";
    for (keys, undo, redo) in [
        ("2yy4GllVj<Esc>2G0lgvp", 1, 3),
        ("2yy4GllVj<Esc>3G0lgvP", 2, 2),
        ("2yy4GllVj<Esc>6G0lgvp", 5, 5),
        ("yy4GllVj<Esc>6G0lgvP", 5, 3),
        ("2yy5GllVk<Esc>G0lgvop", 8, 3),
        ("yl4Glvl<Esc>G0lgvp", 8, 3),
        ("yl4Gl<C-v>j<Esc>G0lgvP", 8, 3),
    ] {
        let mut vim = on(original);
        typed(&mut vim, keys);
        walk_put(&mut vim, original, (undo, 1), (redo, 1));
    }
}

#[test]
fn a_far_gv_redoes_at_the_entry_screen_column_on_a_wide_row() {
    let chars = "abc\nnew\nup\n界éz\nold\nsix\nseven\n";
    let lines = "abc\n界éz\nup\nxyz\nold\nsix\nseven\n";
    for (original, keys, put, column) in [
        (chars, "gg0y2l4Gllvj<Esc>G0gv", "P", 0),
        (chars, "gg0y2l4Gllvj<Esc>G0llgv", "p", 1),
        (chars, "gg0y2l4Gllvj<Esc>G0lllgv", "P", 2),
        (chars, "gg0y2l4Gllvj<Esc>G0llllgv", "p", 3),
        (lines, "jyy4GllVj<Esc>G0llgv", "p", 1),
    ] {
        let mut vim = on(original);
        typed(&mut vim, &format!("{keys}{put}"));
        let pasted = vim.text().to_owned();
        typed(&mut vim, "u");
        vim.loaded(original.as_bytes());
        assert_eq!(typed(&mut vim, "<C-r>"), Effect::Redo);
        vim.loaded(pasted.as_bytes());
        assert_eq!(vim.position(), (3, column), "{keys}{put}");
    }
}

#[test]
fn a_redo_past_the_end_of_a_shorter_first_row_lands_on_its_last_char() {
    let original = "xy\nnew\nup\nabcdefg\nold\nsix\nseven\n";
    let mut vim = on(original);
    typed(&mut vim, "yy4G0V<Esc>G$gvP");
    walk_put(&mut vim, original, (6, 4), (3, 1));
}

#[test]
fn swapping_the_ends_of_a_shortened_put_keeps_its_first_row() {
    let original = "abc\nnew\nupp\nabc\nold\nxyz\nsix\n";
    let mut vim = on(original);
    typed(&mut vim, "yy6G0llVkkkoP");
    assert_eq!(vim.text(), "abc\nnew\nabc\nsix\n");
    walk_put(&mut vim, original, (5, 2), (2, 2));
}

#[test]
fn ordinary_block_puts_align_each_piece_to_the_first_screen_cell() {
    for (lower, after) in [
        ("mnopqr", "mnopiqr"),
        ("m界opqr", "m界oipqr"),
        ("mn界pqr", "mn界ipqr"),
        ("mno界qr", "mno i界qr"),
        ("mnop界r", "mnopi界r"),
        ("m界", "m界 i"),
        ("m", "m   i"),
        ("", "    i"),
    ] {
        for keys in ["llp", "lllP"] {
            let mut vim = on(&format!("c\ni\ngh界éjkl\n{lower}\n"));
            typed(&mut vim, &format!("<C-v>jy3G0{keys}"));
            assert_eq!(vim.text(), format!("c\ni\ngh界céjkl\n{after}\n"));
            assert_eq!(vim.position(), (2, 3));
            assert_eq!(vim.stored('"'), "c\ni");
        }
    }
}

#[test]
fn replacing_a_block_puts_each_piece_where_its_row_selection_began() {
    for keys in ["<C-v>jp", "<C-v>jP"] {
        let mut vim = on("c\ni\ngh界éjkl\nmnopqr\n");
        typed(&mut vim, &format!("<C-v>jy3G0lll{keys}"));
        assert_eq!(vim.text(), "c\ni\ngh界cjkl\nmnopir\n");
        assert_eq!(vim.position(), (2, 3));
        let held = if keys.ends_with('p') { "é\nq" } else { "c\ni" };
        assert_eq!(vim.stored('"'), held);
    }
}

#[test]
fn a_row_with_nothing_selected_keeps_the_first_rows_cell() {
    for key in ["p", "P"] {
        let mut vim = on("c\ni\nk\ngh界éjkl\nm\ngh界éjkl\n");
        typed(&mut vim, &format!("<C-v>jjy4G0lll<C-v>jj{key}"));
        let after = "c\ni\nk\ngh界cjkl\nm   i\ngh界kjkl\n";
        assert_eq!(vim.text(), after, "{key}");
    }
}

#[test]
fn a_block_piece_is_filled_only_where_text_follows_it() {
    for (key, after) in [("p", "abcc\nabi\n"), ("P", "accb\nai b\n")] {
        let mut vim = on("cc\ni\nab\nab\n");
        typed(&mut vim, &format!("<C-v>ljy3G${key}"));
        assert_eq!(vim.text(), format!("cc\ni\n{after}"), "{key}");
    }
}

#[test]
fn an_appended_block_row_gets_padding_in_cells_with_either_ending() {
    for ending in ["", "\n"] {
        for keys in ["llp", "lllP"] {
            let mut vim = on(&format!("c\ni\ngh界éjkl{ending}"));
            typed(&mut vim, &format!("<C-v>jy3G0{keys}"));
            assert_eq!(vim.text(), format!("c\ni\ngh界céjkl\n    i{ending}"));
            assert_eq!(vim.position(), (2, 3));
        }
    }
}

#[test]
fn a_block_put_only_splits_a_tab_crossing_the_inserted_cell() {
    for (first, lower, after) in [
        ("gh界", "\tXYZ", "    i    XYZ"),
        ("gh界", "mn\t", "mn  i    "),
        ("gh界", "mnop\tXYZ", "mnopi\tXYZ"),
        ("gh\t", "mn\tXYZ", "mn\tiXYZ"),
        ("gh\t", "mnopqr", "mnopqr  i"),
    ] {
        for keys in ["llp", "lllP"] {
            let mut vim = on(&format!("c\ni\n{first}éjkl\n{lower}\n"));
            typed(&mut vim, &format!("<C-v>jy3G0{keys}"));
            assert_eq!(vim.text(), format!("c\ni\n{first}céjkl\n{after}\n"));
            assert_eq!(vim.position(), (2, 3));
        }
    }
    let mut vim = on("c\ni\nghXéjkl\nm\tXYZ\n");
    vim.set("ts=4");
    typed(&mut vim, "<C-v>jy3G0llp");
    assert_eq!(vim.text(), "c\ni\nghXcéjkl\nm  i XYZ\n");
}
