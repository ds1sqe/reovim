//! The text changes from outside while something in it is held open.

mod common;

use common::{Vim, host::Host, typed};
use reovim_plugin_vim::notation::keys;

/// `keys` over `text`, which then becomes `now`.
fn changed(text: &str, keys: &str, now: &str) -> Vim {
    let mut vim = Vim::default();
    vim.loaded(text.as_bytes());
    typed(&mut vim, keys);
    vim.loaded(now.as_bytes());
    vim
}

/// The fixed end of the selection, and its cursor.
fn ends(vim: &Vim) -> ((usize, usize), (usize, usize)) {
    let anchor = vim.visual_anchor().unwrap();
    ((anchor.line, anchor.column), vim.position())
}

#[test]
fn a_selection_stays_inside_a_text_that_got_shorter() {
    let four = "one\ntwo\nthree\nfour\n";
    for keys in ["Gv", "Gvk", "GV", "G<C-v>k$", "G$v", "Gv/o"] {
        let mut vim = changed(four, keys, "one\n");
        assert_eq!(vim.visual_anchor().unwrap().line, 0, "{keys}");
        typed(&mut vim, "<Esc>");
        typed(&mut vim, "gvd");
    }
}

#[test]
fn both_ends_of_a_selection_go_with_its_text() {
    let mut vim = changed("ab\ncd\nef\n", "jlvj", "new\nab\ncd\nef\n");
    assert_eq!(ends(&vim), ((2, 1), (3, 1)));
    typed(&mut vim, "d");
    assert_eq!(vim.text(), "new\nab\nc\n");

    // A search typed from the selection, and left again.
    let mut vim = changed("ab\ncd\nef\n", "jlvj/a", "new\nab\ncd\nef\n");
    typed(&mut vim, "<Esc>");
    assert_eq!(ends(&vim), ((2, 1), (3, 1)));

    let vim = changed("one\nab界\n", "j$v0", "one\naé\n");
    assert_eq!(ends(&vim), ((1, 1), (1, 0)), "on a letter's edge");
}

#[test]
fn an_insert_goes_on_where_its_text_is_now() {
    let mut vim = changed("ab\ncd\n", "jAx", "new\nab\ncdx\n");
    typed(&mut vim, "y<Esc>");
    assert_eq!(vim.text(), "new\nab\ncdxy\n");

    let mut vim = changed("ab\ncd\n", "jAx y", "new\nab\ncdx y\n");
    typed(&mut vim, "<C-u>");
    assert_eq!(vim.text(), "new\nab\ncd\n", "as far as the insert began");
}

#[test]
fn a_block_insert_puts_nothing_in_rows_that_are_others_now() {
    let mut vim = changed("ab\ncd\nef\n", "<C-v>jIx", "xab\nnew\ncd\nef\n");
    typed(&mut vim, "y<Esc>");
    assert_eq!(vim.text(), "xyab\nnew\ncd\nef\n");
}

#[test]
fn an_undo_goes_back_to_where_the_selection_was_started() {
    let mut host = Host::new("ab\ncd\nef\n");
    let type_in = |host: &mut Host, typed: &str| {
        for key in keys(typed).unwrap() {
            host.typed(key);
        }
    };
    type_in(&mut host, "jv");
    host.changed("new\nab\ncd\nef\n");
    type_in(&mut host, "kdu");
    assert_eq!(host.vim.text(), "new\nab\ncd\nef\n");
    assert_eq!(host.vim.position(), (2, 0));
}
