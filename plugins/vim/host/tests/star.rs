//! `*` and `#` from every place in and before a word, as Neovim has them.

mod common;

use common::one;
use reovim_client::dev::Clip;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, typed};

/// The word the cursor is in is not the match before it, nor the word
/// after the cursor the next one: nvim searches from the word's start.
#[test]
fn the_word_searched_from_is_no_match_of_its_own() {
    let text = "zz a zz\nb zz é\n zz\n";
    for (typing, to, left) in [
        ("l#", (2, 1), text),
        ("$#", (0, 0), text),
        ("$2#", (2, 1), text),
        ("$##", (2, 1), text),
        // The largest count, one match more than it included.
        ("l99999999999999999999999#", (1, 2), text),
        ("vl99999999999999999999999#", (1, 2), text),
        ("$#N", (0, 5), text),
        ("jl*", (2, 1), text),
        ("jl2*", (0, 0), text),
        ("jj0*", (0, 0), text),
        ("$d#", (0, 0), "z\nb zz é\n zz\n"),
        ("j3lc#Q<Esc>", (0, 5), "zz a Qz é\n zz\n"),
    ] {
        let rig = Rig::new("star");
        rig.file("note", text.as_bytes());
        let host = rig.searching(None);
        let vim = Editor::new();
        let table = one(vim.clone());
        let mut tui =
            opened(&host, table, Clip::none(), "", Some("note"), None).unwrap();
        typed(&mut tui, typing);
        while vim.waiting() {
            tui.tick().unwrap();
        }
        assert_eq!((vim.position(), &*vim.text()), (to, left), "{typing}");
    }
}

/// A closed fold is passed whole, so a word in it is not on the way. The
/// folds follow in a frame, so one comes after each step.
#[test]
fn a_closed_fold_is_passed_before_the_word_is_counted() {
    let text = "a zz\n\tzz b\n\tc zz zz\nzz\n\t zz x\n";
    let folds = "\tzz\n\tab\nq\n".repeat(4);
    let folds = folds.as_str();
    for (steps, to, left) in [
        (["zR2G0", "zc", "*"], (3, 0), text),
        (["zR2G0", "zc", "2*"], (4, 2), text),
        (["zR2G0", "zc", "d*"], (1, 0), "a zz\nzz\n\t zz x\n"),
        (["zR2G02l", "zc", "#"], (0, 2), text),
        (["zR2G02l", "zc", "2#"], (4, 2), text),
        (["zR2G02l", "zc", "d#"], (0, 2), "a z b\n\tc zz zz\nzz\n\t zz x\n"),
        // A selection of the whole fold is on the way back from its end.
        (["zR7G0", "zc", "v*"], (9, 0), folds),
        (["zR7G0", "zc", "v#"], (0, 0), folds),
        (["zR7G0", "zc", "vo#"], (3, 0), folds),
    ] {
        let rig = Rig::new("star-fold");
        let before = if left == folds { folds } else { text };
        rig.file("note", before.as_bytes());
        let host = rig.searching(None);
        let vim = Editor::new();
        let table = one(vim.clone());
        let mut tui =
            opened(&host, table, Clip::none(), "", Some("note"), None).unwrap();
        typed(&mut tui, ":set foldmethod=indent<CR>");
        for step in steps {
            tui.tick().unwrap();
            tui.tick().unwrap();
            typed(&mut tui, step);
        }
        while vim.waiting() {
            tui.tick().unwrap();
        }
        assert_eq!((vim.position(), &*vim.text()), (to, left), "{steps:?}");
    }
}
