//! The keys a selection takes, beside Neovim. Every row is what Neovim
//! 0.13.0 leaves: the text, the cursor and the unnamed register.
mod common;

use common::{Vim, as_of, on, typed};
use reovim_client_api::resolver::Reply;
use reovim_client_api::{Key, origin, reply};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::{BETWEEN_LINES, Effect, Mode, Visual};

const TEXT: &str = "aB cd ef\n  gh ab\nij kl m\nop\n";

type Row = (&'static str, &'static str, (usize, usize), &'static str);

fn after(keys: &str) -> Vim {
    let mut vim = on(TEXT);
    typed(&mut vim, keys);
    vim
}

fn check(rows: &[Row]) {
    for (keys, text, cursor, register) in rows {
        let vim = after(keys);
        assert_eq!(vim.text(), *text, "{keys}");
        assert_eq!(vim.position(), *cursor, "{keys}");
        let held = vim.stored('"');
        let held = held.strip_suffix('\n').unwrap_or(&held);
        assert_eq!(held, *register, "{keys}");
    }
}

/// `gu`, `gU` and `g~` are `u`, `U` and `~`, and `g?` moves letters.
#[test]
fn the_g_forms_change_case_and_letters() {
    check(&[
        ("lvlgU", "aB cd ef\n  gh ab\nij kl m\nop\n", (0, 1), ""),
        ("lvlgu", "ab cd ef\n  gh ab\nij kl m\nop\n", (0, 1), ""),
        ("lvlg~", "ab cd ef\n  gh ab\nij kl m\nop\n", (0, 1), ""),
        ("lvlg?", "aO cd ef\n  gh ab\nij kl m\nop\n", (0, 1), ""),
        ("Vjg?", "nO pq rs\n  tu no\nij kl m\nop\n", (0, 0), ""),
        ("jwVkgU", "AB CD EF\n  GH AB\nij kl m\nop\n", (0, 2), ""),
        ("jjjVg?", "aB cd ef\n  gh ab\nij kl m\nbc\n", (3, 0), ""),
        ("wvjg?", "aB pq rs\n  tu ab\nij kl m\nop\n", (0, 3), ""),
        ("<C-v>jlg~", "Ab cd ef\n  gh ab\nij kl m\nop\n", (0, 0), ""),
        ("<C-v>jlg?j.", "nO cd ef\n  gh ab\nvw kl m\nop\n", (1, 0), ""),
        ("lvlgUj.", "aB cd ef\n  Gh ab\nij kl m\nop\n", (1, 1), ""),
        ("Vjg~.", "aB cd ef\n  gh ab\nij kl m\nop\n", (0, 0), ""),
    ]);
}

/// In Normal mode with a count, and over a selection.
#[test]
fn gj_joins_and_leaves_the_blanks() {
    check(&[
        ("gJ", "aB cd ef  gh ab\nij kl m\nop\n", (0, 8), ""),
        ("3gJ", "aB cd ef  gh abij kl m\nop\n", (0, 15), ""),
        ("gJ.", "aB cd ef  gh abij kl m\nop\n", (0, 15), ""),
        ("2gJ3.", "aB cd ef  gh abij kl mop\n", (0, 22), ""),
        ("9gJ", "aB cd ef  gh abij kl mop\n", (0, 22), ""),
        ("jgJ", "aB cd ef\n  gh abij kl m\nop\n", (1, 7), ""),
        ("vgJ", "aB cd ef  gh ab\nij kl m\nop\n", (0, 8), ""),
        ("VjgJ", "aB cd ef  gh ab\nij kl m\nop\n", (0, 8), ""),
        ("wvjjgJ", "aB cd ef  gh abij kl m\nop\n", (0, 15), ""),
        ("<C-v>jgJ", "aB cd ef  gh ab\nij kl m\nop\n", (0, 8), ""),
        ("V3gJ", "aB cd ef  gh ab\nij kl m\nop\n", (0, 8), ""),
        ("VgJj.", "aB cd ef  gh ab\nij kl mop\n", (1, 7), ""),
    ]);
}

#[test]
fn gv_changes_places_with_the_last_selection() {
    check(&[
        ("wvl<Esc>jVgvd", "aB  ef\n  gh ab\nij kl m\nop\n", (0, 3), "cd"),
        ("wvl<Esc>jVgvgvd", "aB cd ef\nij kl m\nop\n", (1, 4), "  gh ab"),
        ("wv$<Esc>jvlgvd", "aB   gh ab\nij kl m\nop\n", (0, 3), "cd ef"),
        ("wv$<Esc>jvlgvgvd", "aB cd ef\n  gh aij kl m\nop\n", (1, 6), "b"),
        ("<C-v>jl<Esc>wvgvd", " cd ef\ngh ab\nij kl m\nop\n", (0, 0), "aB\n  "),
        ("wvl<Esc>jVgvdj.", "aB  ef\n  gab\nij kl m\nop\n", (1, 3), "h "),
        ("vgvd", "B cd ef\n  gh ab\nij kl m\nop\n", (0, 0), "a"),
        ("wvh<Esc>jvlgvx", "aBd ef\n  gh ab\nij kl m\nop\n", (0, 2), " c"),
        (
            "wvl<Esc>jVgv<Esc>gvd",
            "aB  ef\n  gh ab\nij kl m\nop\n",
            (0, 3),
            "cd",
        ),
    ]);
}

/// With no last selection it is no part of what `.` does.
#[test]
fn gv_with_nothing_selected_yet_is_refused() {
    let lines = "  gh ab\nop\n";
    let chars = "B cd ef\n gh ab\nij kl m\nop\n";
    check(&[
        ("gvd.", TEXT, (0, 0), ""),
        ("Vgvdj0.", lines, (1, 0), "ij kl m"),
        ("vgvdj0.", chars, (1, 0), " "),
        ("<C-v>gvdj.", chars, (1, 0), " "),
        ("xgvj.", chars, (1, 0), " "),
    ]);
    assert!(after("gv").rung() && after("Vgv").rung());
}

/// No key after `m` is taken for a command of its own.
#[test]
fn m_sets_a_mark_and_the_selection_stays() {
    check(&[
        ("wvlmadj0.G`ax", "aB  ef\ng ab\nij kl m\nop\n", (1, 1), "h"),
        ("wvlmad`ax", "aB  f\n  gh ab\nij kl m\nop\n", (0, 4), "e"),
        ("wvlmAd", "aB  ef\n  gh ab\nij kl m\nop\n", (0, 3), "cd"),
        ("wvlmajd.", "aB  m\nop\n", (0, 3), "ab\nij kl"),
        ("wvm1ld", "aB  ef\n  gh ab\nij kl m\nop\n", (0, 3), "cd"),
        ("wvm<Esc>ld", "aB  ef\n  gh ab\nij kl m\nop\n", (0, 3), "cd"),
        ("wvmald0.", "  ef\n  gh ab\nij kl m\nop\n", (0, 0), "aB"),
    ]);
}

/// The marked lines are rewritten, or taken, by one change.
#[test]
fn a_mark_stays_where_the_text_changes_in_place() {
    check(&[
        // Its own change only: a later one takes the marked line.
        ("jlmzggV2jyV2jUV2jp`z", TEXT, (0, 0), "AB CD EF\n  GH AB\nIJ KL M"),
        ("mzVj~G`z", "Ab CD EF\n  GH AB\nij kl m\nop\n", (0, 0), ""),
        ("jlmzgg0V2j~G`z", "Ab CD EF\n  GH AB\nIJ KL M\nop\n", (1, 1), ""),
        ("jlmzgg0V2jguG`z", "ab cd ef\n  gh ab\nij kl m\nop\n", (1, 1), ""),
        ("jmzv$g?G`z", "aB cd ef\n  tu no\nij kl m\nop\n", (1, 0), ""),
        ("jjlmzgg0Vj>G`z", "\taB cd ef\n\t  gh ab\nij kl m\nop\n", (2, 1), ""),
        ("jlmzgg0V2jrxG`z", "xxxxxxxx\nxxxxxxx\nxxxxxxx\nop\n", (1, 1), ""),
        ("jlmzgg0v2jrxG`z", "xxxxxxxx\nxxxxxxx\nxj kl m\nop\n", (1, 1), ""),
        (
            "jlmzgg0V2j3>G`z",
            "\t\t\taB cd ef\n\t\t\t  gh ab\n\t\t\tij kl m\nop\n",
            (1, 1),
            "",
        ),
        ("jlmzgg0VGgJG`z", "aB cd ef  gh abij kl mop\n", (0, 9), ""),
        ("jlmzgg3>>G`z", "\taB cd ef\n\t  gh ab\n\tij kl m\nop\n", (1, 1), ""),
        ("jlmzgggUGG`z", "AB CD EF\n  GH AB\nIJ KL M\nOP\n", (1, 1), ""),
        ("jlmzggVjdG`z", "ij kl m\nop\n", (1, 1), "aB cd ef\n  gh ab"),
        ("mzjVjdG`z", "aB cd ef\nop\n", (0, 0), "  gh ab\nij kl m"),
        ("Vj~jj`>", "Ab CD EF\n  GH AB\nij kl m\nop\n", (1, 6), ""),
        ("Vj~gvd", "ij kl m\nop\n", (0, 0), "Ab CD EF\n  GH AB"),
    ]);
}

/// `.` types the lower-case key over as much text.
#[test]
fn a_capital_takes_whole_lines_or_to_their_ends() {
    check(&[
        ("wvlD", "  gh ab\nij kl m\nop\n", (0, 4), "aB cd ef"),
        ("wvjD", "ij kl m\nop\n", (0, 3), "aB cd ef\n  gh ab"),
        ("wvlDj.", "  gh ab\nij km\nop\n", (1, 4), "l "),
        ("wvlX", "  gh ab\nij kl m\nop\n", (0, 4), "aB cd ef"),
        ("<C-v>jlX", " cd ef\ngh ab\nij kl m\nop\n", (0, 0), "aB\n  "),
        ("w<C-v>jlD", "aB \n  g\nij kl m\nop\n", (0, 2), "cd ef\nh ab"),
        ("w<C-v>jlDj.", "aB \n  \nijl m\nop\n", (1, 1), "g\n k"),
        ("w<C-v>jlDgvd", "aB \n  g\nij kl m\nop\n", (0, 2), ""),
        ("wvlDgvd", "  gab\nij kl m\nop\n", (0, 3), "h "),
        (
            "wvlYP",
            "aB cd ef\naB cd ef\n  gh ab\nij kl m\nop\n",
            (0, 0),
            "aB cd ef",
        ),
        ("<C-v>jlYP", "aBaB cd ef\n    gh ab\nij kl m\nop\n", (0, 0), "aB\n  "),
        ("wvlCxy<Esc>", "xy\n  gh ab\nij kl m\nop\n", (0, 1), "aB cd ef"),
        ("wvlSxy<Esc>", "xy\n  gh ab\nij kl m\nop\n", (0, 1), "aB cd ef"),
        ("wvlRxy<Esc>", "xy\n  gh ab\nij kl m\nop\n", (0, 1), "aB cd ef"),
        (
            "w<C-v>jlCxy<Esc>0",
            "aB xy\n  gxy\nij kl m\nop\n",
            (0, 0),
            "cd ef\nh ab",
        ),
        ("<C-v>jlSxy<Esc>", "xy\nij kl m\nop\n", (0, 1), "aB cd ef\n  gh ab"),
        ("<C-v>jlRxy<Esc>", "xy\nij kl m\nop\n", (0, 1), "aB cd ef\n  gh ab"),
        ("jVSxy<Esc>", "aB cd ef\n  xy\nij kl m\nop\n", (1, 3), "  gh ab"),
        ("wvlCxy<Esc>j.", "xy\n xyh ab\nij kl m\nop\n", (1, 2), " g"),
    ]);
}

#[test]
fn a_capital_is_repeated_by_its_size_as_whole_lines() {
    check(&[
        ("wvl<Esc>gvDj0.", "  gh ab\nop\n", (1, 0), "ij kl m"),
        ("wvlDj1vd", "  gh ab\nop\n", (1, 1), "ij kl m"),
        ("wvl<Esc>gvCxy<Esc>j0.", "xy\n  xy\nij kl m\nop\n", (1, 3), "  gh ab"),
        ("w<C-v>jl<Esc>gvSxy<Esc>j0.", "xy\nxy\n", (1, 1), "ij kl m\nop"),
        ("w<C-v>jl<Esc>gvDj0.", "aB \n\n\nop\n", (1, 0), "  g\nij kl m"),
        ("w<C-v>jlDj01vd", "aB \n\n\nop\n", (1, 0), "  g\nij kl m"),
    ]);
}

#[test]
fn capital_o_goes_to_the_other_side_of_a_block() {
    check(&[
        ("wvlOd", "aB  ef\n  gh ab\nij kl m\nop\n", (0, 3), "cd"),
        ("wvlOhd", "aB ef\n  gh ab\nij kl m\nop\n", (0, 2), " cd"),
        ("w<C-v>jlOhd", "aB ef\n  ab\nij kl m\nop\n", (0, 2), " cd\ngh "),
        ("w<C-v>jhOld", "aB ef\n  ab\nij kl m\nop\n", (0, 2), " cd\ngh "),
        ("w<C-v>j$Od", "aB \n  g\nij kl m\nop\n", (0, 2), "cd ef\nh ab"),
        ("w<C-v>jlOjd", "aB  ef\n  gab\nij  m\nop\n", (0, 3), "cd\nh \nkl"),
        ("w<C-v>jlOohd", "aB d ef\n  g ab\nij kl m\nop\n", (0, 3), "c\nh"),
    ]);
}

#[test]
fn a_count_puts_that_many_over_a_selection() {
    check(&[
        ("ywwvl2p", "aB aB aB  ef\n  gh ab\nij kl m\nop\n", (0, 8), "cd"),
        ("ywwvl3P", "aB aB aB aB  ef\n  gh ab\nij kl m\nop\n", (0, 11), "aB "),
        (
            "yyjV2p",
            "aB cd ef\naB cd ef\naB cd ef\nij kl m\nop\n",
            (1, 0),
            "  gh ab",
        ),
        (
            "yyjwvl2p",
            "aB cd ef\n  \naB cd ef\naB cd ef\n ab\nij kl m\nop\n",
            (2, 0),
            "gh",
        ),
        ("ylj<C-v>jl2p", "aB cd ef\naagh ab\naa kl m\nop\n", (1, 1), "  \nij"),
        (
            "<C-v>jlywv2p",
            "aB aBaBd ef\n  g    h ab\nij kl m\nop\n",
            (0, 3),
            "c",
        ),
        (
            "<C-v>jlyV2p",
            "aB\n  \naB\n  \n  gh ab\nij kl m\nop\n",
            (0, 0),
            "aB cd ef",
        ),
        ("ylV2p", "a\na\n  gh ab\nij kl m\nop\n", (0, 0), "aB cd ef"),
        ("ylw<C-v>jl2p", "aB aa ef\n  gaaab\nij kl m\nop\n", (0, 4), "cd\nh "),
        (
            "<C-v>jlyww<C-v>jl2p",
            "aB cd aBaB\n  gh a    \nij kl m\nop\n",
            (0, 6),
            "ef\nb",
        ),
        (
            "<C-v>jlyww<C-v>jl3P",
            "aB cd aBaBaB\n  gh a      \nij kl m\nop\n",
            (0, 6),
            "aB\n  ",
        ),
        ("ywwvl2pj0.", "aB aB aB  ef\ncdcdgh ab\nij kl m\nop\n", (1, 3), "  "),
    ]);
}

#[test]
fn a_quote_or_a_bracket_is_chars_in_whole_lines() {
    for (keys, left) in [
        ("fcVi\"d", "a \"\" (ef)\ngh\n"),
        ("fcVa\"d", "a (ef)\ngh\n"),
        ("feVi(d", "a \"cd\" ()\ngh\n"),
        ("feVabd", "a \"cd\" \ngh\n"),
    ] {
        let mut vim = on("a \"cd\" (ef)\ngh\n");
        typed(&mut vim, keys);
        assert_eq!(vim.text(), left, "{keys}");
    }
}

#[test]
fn the_key_after_an_unknown_first_one_runs_nothing() {
    check(&[
        ("lv]>ld", "acd ef\n  gh ab\nij kl m\nop\n", (0, 1), "B "),
        ("lv[<lt>ld", "acd ef\n  gh ab\nij kl m\nop\n", (0, 1), "B "),
        ("lvZZld", "acd ef\n  gh ab\nij kl m\nop\n", (0, 1), "B "),
        ("lv]xld", "acd ef\n  gh ab\nij kl m\nop\n", (0, 1), "B "),
    ]);
}

/// `<C-\\><C-n>` leaves a selection; another key after `<C-\\>` is lost.
#[test]
fn the_key_after_ctrl_backslash_runs_nothing() {
    let chars = " cd ef\n  gh ab\nij kl m\nop\n";
    let one = "B cd ef\n  gh ab\nij kl m\nop\n";
    let lines = "aB cd ef\n gh ab\nij kl m\nop\n";
    check(&[
        ("vl<C-\\>Dx", chars, (0, 0), "aB"),
        ("vl<C-\\>dx", chars, (0, 0), "aB"),
        ("Vj<C-\\>Cx", "ij kl m\nop\n", (0, 0), "aB cd ef\n  gh ab"),
        ("<C-\\>dx", one, (0, 0), "a"),
        ("d<C-\\>wx", one, (0, 0), "a"),
        ("vl<C-\\><C-n>x", "a cd ef\n  gh ab\nij kl m\nop\n", (0, 1), "B"),
        ("Vj<C-\\><C-g>x", lines, (1, 0), " "),
        // As a terminal sends it.
        ("vl<C-4>Dx", chars, (0, 0), "aB"),
        ("d<C-4>wx", one, (0, 0), "a"),
    ]);
    assert_eq!(after("v<C-\\>xd").text(), one);
}

#[test]
fn a_jump_reaches_past_the_last_char() {
    check(&[
        ("wwvggd", "aB cd f\n  gh ab\nij kl m\nop\n", (0, 6), "e"),
        ("jj$vggd", "aB cd ef\nop\n", (0, 7), "\n  gh ab\nij kl m"),
        ("wvHd", "aB d ef\n  gh ab\nij kl m\nop\n", (0, 3), "c"),
    ]);
}

/// The keys but the last one, and then an undo.
#[test]
fn an_undo_goes_back_to_where_the_selection_was_started() {
    for (keys, cursor) in [
        ("wvhd", (0, 3)),
        ("wvjd", (0, 3)),
        ("jwvkd", (1, 2)),
        ("jwVkgU", (1, 2)),
        ("VjGd", (0, 0)),
        ("jwdk", (1, 2)),
        ("wvlD", (0, 3)),
        ("wvl<Esc>jgvx", (1, 4)),
        ("wvjrx", (0, 3)),
        ("jwv>", (1, 2)),
        ("wvlg?", (0, 3)),
        ("vgJ", (0, 0)),
        ("wvl<Esc>jvlgvx", (1, 4)),
    ] {
        let mut vim = after(keys);
        assert_eq!(typed(&mut vim, "u"), Effect::Undo);
        vim.loaded(TEXT.as_bytes());
        assert_eq!(vim.position(), cursor, "{keys}");
    }
}

/// A counted start that had no room is repeated by its size, but a put
/// as in Normal mode.
#[test]
fn a_put_after_a_start_with_no_room_is_a_normal_put() {
    check(&[
        (
            "yyG03Vp2G0.",
            "aB cd ef\n  gh ab\nop\nij kl m\naB cd ef\n",
            (2, 0),
            "op",
        ),
        (
            "yyG03VP2G0.",
            "aB cd ef\naB cd ef\n  gh ab\nij kl m\naB cd ef\n",
            (1, 0),
            "aB cd ef",
        ),
        (
            "yyG03V2p2G0.",
            "aB cd ef\n  gh ab\nop\nop\nij kl m\naB cd ef\naB cd ef\n",
            (2, 0),
            "op",
        ),
        ("yyG03Vd2G0.", "aB cd ef\nij kl m\n", (1, 0), "  gh ab"),
    ]);
}

/// The cursor goes back to where the line was typed.
#[test]
fn an_undo_of_a_colon_line_goes_to_the_cursor() {
    let mut vim = after("jl:1,2d<CR>");
    vim.ran(|vim| vim.delete((0, 1), ""));
    assert_eq!(vim.text(), "ij kl m\nop\n");
    assert_eq!(typed(&mut vim, "u"), Effect::Undo);
    vim.loaded(TEXT.as_bytes());
    assert_eq!(vim.position(), (1, 1));
}

/// Undone and done again, lines changed in place keep their marks.
#[test]
fn a_mark_stays_through_undo_and_redo() {
    let mut vim = after("jlmzggV2j~");
    let changed = vim.text().to_string();
    typed(&mut vim, "u");
    vim.loaded(TEXT.as_bytes());
    typed(&mut vim, "<C-r>");
    vim.loaded(changed.as_bytes());
    typed(&mut vim, "G`z");
    assert_eq!(vim.position(), (1, 1));
}

/// Another window's cursor and jumps, too.
#[test]
fn a_change_in_place_moves_no_other_window() {
    let mut vim = Vim::default();
    vim.opened(Rd(20), Some(Rd(30)), TEXT.as_bytes(), 10, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    typed(&mut vim, "jlGggjl");
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.activate_window(Rd(2)).unwrap();
    let jumps = vim.window_jumps(Rd(1)).unwrap();
    typed(&mut vim, "ggV2jU");
    assert_eq!(vim.window_position(Rd(1)), Ok((1, 2)));
    assert_eq!(vim.window_jumps(Rd(1)).unwrap(), jumps);
}

/// With a line of another writer among them they are not the lines
/// that were marked, and the mark goes as with any lines taken.
#[test]
fn a_redo_that_brings_a_line_is_not_in_place() {
    let mut vim = after("jlmzggV2jU");
    let changed = ["new\n", vim.text()].concat();
    typed(&mut vim, "u");
    vim.loaded(TEXT.as_bytes());
    typed(&mut vim, "<C-r>");
    vim.loaded(changed.as_bytes());
    typed(&mut vim, "G`z");
    assert_eq!(vim.position().0, 4);
}

#[test]
fn ctrl_c_leaves_a_selection() {
    let mut vim = after("wvl<C-c>");
    assert_eq!((vim.mode(), vim.position()), (Mode::Normal, (0, 4)));
    typed(&mut vim, "gvd");
    assert_eq!(vim.stored('"'), "cd");
}

/// A recording starts or ends in a selection, which goes on.
#[test]
fn q_records_in_a_selection() {
    for keys in ["wqbvlqd", "wvqblqd", "wvlqbqd"] {
        let mut vim = after(keys);
        assert_eq!(vim.text(), "aB  ef\n  gh ab\nij kl m\nop\n", "{keys}");
        assert_eq!(vim.recording(), None, "{keys}");
        typed(&mut vim, "j0.");
        assert_eq!(vim.text(), "aB  ef\ngh ab\nij kl m\nop\n", "{keys}");
    }
    // No name: `.` types neither key.
    let mut vim = after("vq$ld");
    typed(&mut vim, "j0.");
    assert_eq!(vim.text(), " cd ef\ngh ab\nij kl m\nop\n");
    assert_eq!(after("wqbvlqd").stored('b'), "vl");
    let vim = after("Vqbjqd");
    assert_eq!((vim.text(), vim.stored('b')), ("ij kl m\nop\n", "j".into()));
}

/// `.` types what the macro typed. Its name is no key of it.
#[test]
fn a_macro_runs_in_a_selection() {
    let mut vim = on(TEXT);
    vim.recorded_keys('a', &[Key::Char('l').code()]);
    let Effect::Fed(fed) = typed(&mut vim, "wv@a") else { panic!() };
    assert_eq!(fed.keys, [Key::Char('l').code()]);
    assert_eq!(vim.mode(), Mode::Visual(Visual::Char));
    vim.key(as_of(Key::Char('l'), origin::FED));
    typed(&mut vim, "dj0.");
    assert_eq!(vim.text(), "aB  ef\ngh ab\nij kl m\nop\n");
    let block = typed(&mut vim, "0<C-v>j@a");
    assert_eq!(block, Effect::Fed(fed));
}

/// The host asks for the keys of each line: only it knows when those of
/// the line before are done.
#[test]
fn a_macro_over_whole_lines_waits_for_its_first_line() {
    let mut vim = on(TEXT);
    vim.recorded_keys('a', &[Key::Char('x').code()]);
    let Effect::Fed(fed) = typed(&mut vim, "Vj@a") else { panic!() };
    assert_eq!((fed.keys, fed.repeat), (vec![BETWEEN_LINES], false));
    assert!(!vim.rung());
    assert_eq!((vim.mode(), vim.position().0), (Mode::Normal, 1));
    let Some(Effect::Fed(fed)) = vim.next_line() else { panic!() };
    assert_eq!(fed.keys, [Key::Char('x').code()]);
    assert_eq!(vim.position(), (0, 0));
    // A key a person types ends the run.
    typed(&mut vim, "l");
    assert_eq!(vim.next_line(), None);
}

/// A line's error is said again at the end of its own run only.
#[test]
fn a_run_that_a_key_ends_leaves_no_error_behind() {
    let mut vim = on(TEXT);
    vim.recorded_keys('a', &[Key::Char('x').code()]);
    typed(&mut vim, "Vj@a");
    assert!(vim.next_line().is_some());
    for key in ['\'', 'q'] {
        vim.key(as_of(Key::Char(key), origin::FED));
    }
    assert_eq!(vim.notice().2, "E20: Mark not set");
    typed(&mut vim, "V@a");
    assert!(vim.next_line().is_some());
    assert_eq!(vim.next_line(), None);
    assert_eq!(vim.notice().2, "");
}

/// The clipboard's text is put over a selection as many times.
#[test]
fn a_count_puts_the_clipboard_that_many_times() {
    for (keys, clip, text) in [
        ("wv\"+3p", "aB", "aB aBaBaBd ef\n  gh ab\nij kl m\nop\n"),
        ("wvl\"+3P", "aB", "aB aBaBaB ef\n  gh ab\nij kl m\nop\n"),
        ("jV\"+2p", "Q\n", "aB cd ef\nQ\nQ\nij kl m\nop\n"),
    ] {
        let mut vim = on(TEXT);
        let Effect::Clipboard(continuation) = typed(&mut vim, keys) else {
            panic!("{keys}")
        };
        vim.reply(&Reply {
            continuation,
            kind: reply::PASTED,
            text: String::from(clip),
            error: 0,
        });
        assert_eq!(vim.text(), text, "{keys}");
    }
}

/// `*` looks for the text itself, whatever it means in a pattern.
#[test]
fn a_star_over_signs_looks_for_the_signs() {
    for (text, pattern) in
        [("a.b", "a\\.b"), ("a*\\", "a\\*\\\\"), ("[x]", "\\[x\\]")]
    {
        let mut vim = on(text);
        let effect = typed(&mut vim, "v$h*");
        let Effect::Search(want) = effect else { panic!("{effect:?}") };
        assert_eq!(want.pattern, pattern, "{text}");
    }
}
