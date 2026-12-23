//! A closed fold opens when the cursor is moved into it, as Neovim's
//! default `'foldopen'` has it.
mod common;

use common::{Vim, as_of, typed};
use reovim_client_api::origin;
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim::{Effect, Filled, Goto, Land, Pos};
use reovim_search_api::search::Match;

const TEXT: &str = "a1 (e\nb2 {{{\nc3) {{{\n  d4 in\ne5 }}}\nf6 }}}\ng7 a1\n";
const INDENT: &str = "a1\n\tb2\n\t\tc3\nd4\n";

type Lines = &'static [(u64, u64)];

fn folded(text: &str, method: &str) -> Vim {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, text.as_bytes(), 24, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.set(&format!("sw=8 foldmethod={method}"));
    settled(&mut vim);
    typed(&mut vim, "4GmaggzM");
    vim
}

fn settled(vim: &mut Vim) {
    while vim.advance_folds(Rd(1)).unwrap().pending {}
}

/// Types `text`, a search answered with every match.
fn play(vim: &mut Vim, text: &str) {
    let search = |vim: &mut Vim, effect| {
        let Effect::Search(want) = effect else { return };
        let word = want.pattern.trim_matches(['\\', '<', '>']);
        let text = vim.text().to_string();
        let found: Vec<_> = text
            .match_indices(word)
            .map(|(at, m)| Match {
                over: Rd(0),
                at: at as u64,
                len: m.len() as u64,
            })
            .collect();
        vim.matched(want.epoch, &found, Filled::Whole);
    };
    for key in keys(text).unwrap() {
        let effect = vim.key(common::tapped(key));
        search(vim, effect);
        settled(vim);
    }
}

/// The lines of the folds closed in `window`.
fn closed(vim: &Vim, window: u64) -> Vec<(u64, u64)> {
    let folds = vim.window_folds(Rd(window)).unwrap().1;
    folds.iter().map(|v| (v.line + 1, v.line + v.lines)).collect()
}

const SHUT: Lines = &[(2, 6), (3, 5)];
const INNER: Lines = &[(3, 5)];

/// The line the keys are typed on, the cursor's line after them, and
/// the folds still closed.
#[test]
fn a_move_into_a_closed_fold_opens_it_by_its_kind() {
    let rows: &[(usize, &str, usize, Lines)] = &[
        (1, "3w", 2, INNER),
        (1, "/d4<CR>", 4, &[]),
        (1, "/b2<CR>", 2, INNER),
        (1, "?c3<CR>", 3, &[]),
        (1, "/d4<CR>zMn", 4, &[]),
        (7, "w#", 1, SHUT),
        (2, "*", 2, INNER),
        (2, "/b2<CR>", 2, INNER),
        (1, "%", 3, &[]),
        (1, "'a", 4, &[]),
        (1, "`a", 4, &[]),
        (4, "`a", 4, SHUT),
        (1, "'aGzM<C-o>", 4, &[]),
        (7, "b", 6, INNER),
        (7, "2b", 1, SHUT),
        (2, "l", 2, INNER),
        (2, "0", 2, INNER),
        (2, "^", 2, INNER),
        (2, "$", 2, INNER),
        (2, "f{", 2, INNER),
        (2, "<Right>", 2, INNER),
        // These open none: they did not move, or are no such kind.
        (2, "h", 2, SHUT),
        (2, "<Home>", 2, SHUT),
        (2, "fz", 2, SHUT),
        (4, "%", 4, SHUT),
        (1, "j", 2, SHUT),
        (7, "k", 2, SHUT),
        (7, "4G", 4, SHUT),
        (1, "/zz<CR>", 1, SHUT),
        (7, "ge", 6, SHUT),
        // `zv` opens as it did, and so does a selection's move.
        (4, "zv", 4, &[]),
        (1, "v/d4<CR>", 4, &[]),
        (1, "vj", 6, SHUT),
        (2, "v%", 2, INNER),
        // Not under an operator.
        (1, "y/d4<CR>", 1, SHUT),
    ];
    for &(line, keys, to, left) in rows {
        let mut vim = folded(TEXT, "marker");
        play(&mut vim, &format!("{line}G0zM{keys}"));
        assert_eq!(vim.position().0 + 1, to, "{line} {keys}");
        assert_eq!(closed(&vim, 1), left, "{line} {keys}");
    }
}

/// The next command is for the line the move ended on.
#[test]
fn a_command_after_a_move_into_a_closed_fold_takes_a_line() {
    let without = |line: usize| {
        let mut lines: Vec<_> = TEXT.split_inclusive('\n').collect();
        lines.remove(line - 1);
        lines.concat()
    };
    for (keys, line) in
        [("/d4<CR>dd", 4), ("'add", 4), ("%dd", 3), ("Gbdd", 6), ("jldd", 2)]
    {
        let mut vim = folded(TEXT, "marker");
        play(&mut vim, keys);
        assert_eq!(vim.text(), without(line), "{keys}");
    }
    // None opens for a key that a macro or a `.` types.
    for from in [origin::FED, origin::REPEAT] {
        let mut vim = folded(TEXT, "marker");
        for key in keys("'add").unwrap() {
            vim.key(as_of(key, from));
        }
        assert_eq!(vim.text(), "a1 (e\ng7 a1\n");
    }
}

/// `keys`, then an undo on the text they were typed in.
fn undone(method: &str, text: &str, keys: &str) -> Vim {
    let mut vim = folded(text, method);
    typed(&mut vim, "zR");
    play(&mut vim, keys);
    assert_eq!(typed(&mut vim, "u"), Effect::Undo, "{keys}");
    vim.loaded(text.as_bytes());
    vim
}

#[test]
fn an_undo_opens_the_closed_fold_it_changes() {
    let mut vim = undone("marker", TEXT, "4GddzMgg");
    assert_eq!((vim.position().0, closed(&vim, 1)), (3, vec![]));
    // The line a new one was opened from, its fold closed since.
    let vim_ = undone("marker", TEXT, "2GoN<Esc>zMgg");
    assert_eq!((vim_.position().0, closed(&vim_, 1)), (1, INNER.to_vec()));
    // Nothing is undone, and nothing opens.
    typed(&mut vim, "zM2Gu");
    assert_eq!(closed(&vim, 1), SHUT);
    // The folds of an indent are found again after the text is back.
    let mut vim = undone("indent", INDENT, "4G>>zMgg");
    settled(&mut vim);
    assert_eq!((vim.position().0, closed(&vim, 1)), (3, vec![(2, 3)]));
    // Unless it is closed again meanwhile.
    let mut vim = undone("indent", INDENT, "3GddzMgg");
    typed(&mut vim, "zM");
    settled(&mut vim);
    assert_eq!(closed(&vim, 1), [(2, 3)]);
    let mut vim = undone("indent", INDENT, "3GddzMgg");
    settled(&mut vim);
    assert_eq!((vim.position().0, closed(&vim, 1)), (2, vec![]));
}

/// A search from a closed fold is one from its first or last line.
#[test]
fn a_search_leaves_the_closed_fold_it_begins_in() {
    let text = "a1\nb2 {{{\nc3 x\nd4\ne5 x\nf6 }}}\ng7 x\n";
    for (keys, to) in [("4G/x<CR>", 7), ("4G?x<CR>", 7), ("G$?x<CR>", 5)] {
        let mut vim = folded(text, "marker");
        play(&mut vim, keys);
        assert_eq!(vim.position().0 + 1, to, "{keys}");
    }
}

#[test]
fn a_count_that_the_text_ends_opens_nothing() {
    let text = "a1\nb2 {{{\nc3 }}}";
    for (keys, left) in [
        ("w", &[][..]),
        ("9w", &[(2, 3)]),
        ("9e", &[(2, 3)]),
        ("j2$", &[(2, 3)]),
        ("jv2$", &[(2, 3)]),
        ("j9l", &[]),
    ] {
        let mut vim = folded(text, "marker");
        play(&mut vim, keys);
        assert_eq!(closed(&vim, 1), left, "{keys}");
    }
}

#[test]
fn a_move_opens_the_fold_in_its_own_window_only() {
    let mut vim = folded(TEXT, "marker");
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    play(&mut vim, "/d4<CR>");
    assert_eq!((closed(&vim, 1), closed(&vim, 2)), (vec![], SHUT.to_vec()));
}

#[test]
fn a_place_asked_for_from_outside_opens_its_fold() {
    for place in ["4", "4:3"] {
        let mut vim = folded(TEXT, "marker");
        vim.goto(place);
        assert_eq!(closed(&vim, 1), [], "{place}");
        typed(&mut vim, "j");
        assert_eq!(vim.position(), (4, 2), "{place}");
    }
    // The file is opened again at the line it was left at.
    let mut vim = folded(TEXT, "marker");
    typed(&mut vim, "4GzM");
    vim.leave();
    let over = Rd(20);
    let goto = Goto { over, pos: Pos { line: 3, column: 0 }, land: Land::Line };
    let source = Some(over);
    vim.opened(over, source, TEXT.as_bytes(), 24, 0, Some(goto));
    settled(&mut vim);
    assert_eq!((vim.position().0, closed(&vim, 1)), (3, vec![]));
}
