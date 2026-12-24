//! Changes that find nothing to change: a step for `u`, as in Neovim
//! 0.13.0, and no change of the file. `|` ends a line.
mod common;

use common::{
    host::{Host, check},
    tapped,
};
use reovim_client_api::Key;
use reovim_plugin_vim::{Effect, notation::keys};

#[test]
fn a_change_that_finds_nothing_is_undone_first() {
    check(
        "abc||def",
        &[
            ("xjxu", "bc||def", (1, 0), "a"),
            ("xjxuu", "abc||def", (0, 0), "a"),
            ("xjxuu<C-r>", "bc||def", (0, 0), "a"),
            ("xjXu", "bc||def", (1, 0), "a"),
            ("xjdhu", "bc||def", (1, 0), "a"),
            ("xjdwu", "bc||def", (1, 0), ""),
            ("xj\"_pu", "bc||def", (1, 0), "a"),
            ("xjylpu", "bc||def", (1, 0), ""),
            ("xjyl2Pu", "bc||def", (1, 0), ""),
            ("xj\"apu", "bc||def", (1, 0), "a"),
            ("xjsQ<Esc>uu", "abc||def", (0, 0), "a"),
            ("xjs<Esc>u", "bc||def", (1, 0), "a"),
            ("xjciw<Esc>u", "bc||def", (1, 0), ""),
            ("xjcc<Esc>u", "bc||def", (1, 0), ""),
            ("xjC<Esc>u", "bc||def", (1, 0), ""),
            ("xjxkxuu", "bc||def", (1, 0), "b"),
            ("xjxkxuuu<C-r><C-r>", "bc||def", (1, 0), "b"),
            ("xjx.u", "bc||def", (1, 0), "a"),
            ("xjx.uu", "bc||def", (1, 0), "a"),
            ("xjdiwu", "abc||def", (0, 0), "a"),
            ("xjDu", "abc||def", (0, 0), "a"),
            ("xjguiwu", "bc||def", (1, 0), "a"),
            ("xguuu", "bc||def", (0, 0), "a"),
            ("xguuuu", "abc||def", (0, 0), "a"),
            ("gUUgUUu", "ABC||def", (0, 0), ""),
            ("x~~uu", "bc||def", (0, 0), "a"),
            ("gUU<C-v>lUu", "ABC||def", (0, 0), ""),
            ("gUUvee~~u", "abc||DEF", (0, 0), ""),
            ("ifoo<Esc>jciwbar<Esc>u", "fooabc||def", (1, 0), ""),
        ],
    );
}

#[test]
fn no_redo_goes_past_a_change_that_found_nothing() {
    check(
        "abc||def",
        &[
            ("xujx<C-r>", "abc||def", (1, 0), "a"),
            ("xujxu<C-r>", "abc||def", (1, 0), "a"),
            ("xujxu<C-r><C-r>", "abc||def", (1, 0), "a"),
            ("xujxuu<C-r><C-r><C-r>", "abc||def", (1, 0), "a"),
            ("xujxixy<Esc>uu", "abc||def", (1, 0), "a"),
        ],
    );
}

#[test]
fn a_macro_with_a_change_that_finds_nothing_is_one_step() {
    check(
        "abc||def",
        &[
            ("xjqaxqu", "bc||def", (1, 0), "a"),
            ("xqajxkq@au", "bc||def", (0, 0), "a"),
            ("xqajxkq@auu", "bc||def", (1, 0), "a"),
            ("xqajxkq@auuu", "abc||def", (0, 0), "a"),
            ("xqajxkq1G@aGu", "bc||def", (0, 0), "a"),
            ("xqaguujq2G@aku", "bc||def", (1, 0), "a"),
            ("xqajxkxq@au", "c||def", (0, 0), "c"),
            ("xqajxkxq@auu", "bc||def", (0, 0), "c"),
            ("xqajxkxq@auuuu", "abc||def", (0, 0), "c"),
            ("xqajxjxuxq1G@au", "bc||ef", (0, 0), "b"),
            ("qajxjxq1G@auu", "abc||def", (2, 0), "e"),
        ],
    );
}

#[test]
fn a_case_change_of_nothing_still_sets_its_marks() {
    check(
        "ab|cd",
        &[
            ("jlmakguu`]", "ab|cd", (0, 1), ""),
            ("guu`[", "ab|cd", (0, 0), ""),
            ("guj`]", "ab|cd", (1, 1), ""),
        ],
    );
}

/// How often keys typed over `text` changed the file.
fn changes(text: &str, typed: &str) -> usize {
    let mut host = Host::new(text);
    for key in keys(typed).unwrap() {
        host.typed(key);
    }
    host.changes()
}

#[test]
fn a_change_that_finds_nothing_does_not_change_the_file() {
    for typed in [
        "guu",
        "vu",
        "Vu",
        "<C-v>ju",
        "guiw",
        "jx",
        "jD",
        "jgUU",
        "jgUiw",
        "jciw<Esc>",
        "jylp",
        "jxu",
        "jxu<C-r>",
    ] {
        assert_eq!(changes("abc\n\ndef\n", typed), 0, "{typed}");
    }
    for typed in ["gUU", "guu", "g~~", "gUiw", "vU", "Vu", "x", "~"] {
        assert_eq!(changes("", typed), 0, "{typed}");
    }
    assert_eq!(changes("aBc\n", "guu"), 1);
}

/// A column is of letters, however many bytes each has.
#[test]
fn an_undo_of_nothing_goes_back_to_its_letter() {
    check(
        "가나 다라 x9",
        &[
            ("$\"zpu", "가나 다라 x9", (0, 7), ""),
            ("$guiwu", "가나 다라 x9", (0, 7), ""),
            ("$~~u", "가나 다라 x9", (0, 7), ""),
            ("$vuu", "가나 다라 x9", (0, 7), ""),
            ("$\"zpu<C-r>", "가나 다라 x9", (0, 7), ""),
        ],
    );
    check(
        "가나 다라 x9",
        &[
            ("wAq<Esc>u", "가나 다라 x9", (0, 3), ""),
            ("wIq<Esc>u", "가나 다라 x9", (0, 3), ""),
            ("$aq<Esc>u", "가나 다라 x9", (0, 7), ""),
            ("wAq<Esc>u<C-r>", "가나 다라 x9q", (0, 3), ""),
            ("$r90u", "가나 다라 x9", (0, 7), ""),
            ("wr다$u", "가나 다라 x9", (0, 3), ""),
            ("wr다u<C-r>", "가나 다라 x9", (0, 3), ""),
            ("wcw다라<Esc>0u", "가나 다라 x9", (0, 3), "다라"),
        ],
    );
    check(
        "가나 다라 x9|가나 다라",
        &[
            ("$yiwviwpu", "가나 다라 x9|가나 다라", (0, 6), "x9"),
            ("$yiwviwp0u<C-r>", "가나 다라 x9|가나 다라", (0, 6), "x9"),
        ],
    );
}

#[test]
fn in_an_emptied_text_only_a_delete_is_no_step() {
    check(
        "abc|def",
        &[
            ("ggdGgUUu", "", (0, 0), "abc|def"),
            ("ggdGgUUuu", "abc|def", (0, 0), "abc|def"),
            ("ggdGguwu", "", (0, 0), "abc|def"),
            ("ggdG~u", "abc|def", (0, 0), "abc|def"),
            ("ggdGvUu", "", (0, 0), "abc|def"),
            ("ggdG\"zpu", "", (0, 0), "abc|def"),
            ("ggdGgUUu<C-r>", "", (0, 0), "abc|def"),
            ("ggdGxu", "abc|def", (0, 0), "abc|def"),
            ("ggdGddu", "abc|def", (0, 0), "abc|def"),
            ("ggdGdiwu", "abc|def", (0, 0), "abc|def"),
            ("ggdG.u", "abc|def", (0, 0), "abc|def"),
            ("ggdGvdu", "abc|def", (0, 0), "abc|def"),
        ],
    );
}

#[test]
fn a_new_case_of_a_block_marks_its_rows_that_stay_the_same_too() {
    let rows = [
        // The first row the same, the last one, or both.
        ("ab|  c|def", "xj<C-v>j", [(1, 0), (2, 0), (1, 0)]),
        ("ab|def|  c", "xj<C-v>j", [(1, 0), (2, 0), (1, 0)]),
        ("ab|  1|22", "xj<C-v>jl", [(1, 0), (2, 1), (1, 0)]),
        // A row too short for the block, and a blank one.
        ("ab|defg|x", "xjl<C-v>j", [(1, 1), (2, 0), (1, 1)]),
        ("ab||def", "xj<C-v>j", [(1, 0), (2, 0), (1, 0)]),
        ("ab|def|", "xj<C-v>j", [(1, 0), (2, 0), (1, 0)]),
        // A letter that takes fewer bytes in its new case.
        ("ab|ıd|", "xj<C-v>j", [(1, 0), (2, 0), (1, 0)]),
        // A block that starts inside a tab.
        ("ab|\tc|def", "xjl<C-v>jl", [(1, 0), (2, 2), (1, 1)]),
    ];
    let ops = ["~", "u", "U", "g?"];
    for (row, op) in rows.iter().flat_map(|row| ops.map(|op| (row, op))) {
        let (text, block, places) = row;
        for (then, place) in ["`[", "`]", "u"].iter().zip(places) {
            let mut host = Host::new(&(text.replace('|', "\n") + "\n"));
            let typed = format!("{block}{op}{then}");
            keys(&typed).unwrap().into_iter().for_each(|key| host.typed(key));
            assert_eq!(host.vim.position(), *place, "{text} {typed}");
        }
    }
}

#[test]
fn the_last_change_is_a_block_of_which_a_row_got_a_new_case() {
    check(
        "ab|  c|def",
        &[
            ("xj<C-v>j~`.", "b|  c|Def", (1, 0), "a"),
            ("xj<C-v>jgu`.", "b|  c|def", (0, 0), "a"),
            ("xj<C-v>jgU`.", "b|  c|Def", (1, 0), "a"),
            ("xj<C-v>jg?`.", "b|  c|qef", (1, 0), "a"),
            ("xj<C-v>j~u", "b|  c|def", (1, 0), "a"),
            ("xj<C-v>jguu", "b|  c|def", (1, 0), "a"),
            ("xj<C-v>jguuu", "ab|  c|def", (0, 0), "a"),
        ],
    );
    check(
        "ab||def",
        &[
            ("xj<C-v>j~`.", "b||Def", (1, 0), "a"),
            ("xj<C-v>jgU`.", "b||Def", (1, 0), "a"),
        ],
    );
}

/// As a host newer than this engine may send: dropped in every mode,
/// and what was begun goes on.
#[test]
fn a_key_this_engine_does_not_know_is_dropped() {
    for (before, after) in
        [("", "x"), ("i", "x<Esc>"), ("d", "w"), ("v", "d"), ("R", "q<Esc>")]
    {
        let [mut plain, mut newer] = [(); 2].map(|()| Host::new("abc def\n"));
        for key in keys(before).unwrap() {
            plain.typed(key);
            newer.typed(key);
        }
        let mut unknown = tapped(Key::Esc);
        unknown.press.key = 0x11_ffff;
        assert_eq!(Key::of(unknown.press.key), None);
        assert_eq!(newer.vim.key(unknown), Effect::Nothing, "{before}");
        assert_eq!(newer.vim.mode(), plain.vim.mode(), "{before}");
        for key in keys(after).unwrap() {
            plain.typed(key);
            newer.typed(key);
        }
        assert_eq!(newer.vim.text(), plain.vim.text(), "{before}{after}");
    }
}
