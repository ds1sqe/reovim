//! Row continuations preserve input while rejecting stale epochs/positions.

mod common;
use common::{on, tapped};
use reovim_client_api::chrome::rows::Position;
use reovim_plugin_vim::{Effect, RowWant, Vim, notation};

fn request(vim: &mut Vim, keys: &str) -> RowWant {
    let mut effect = Effect::Nothing;
    for key in notation::keys(keys).unwrap() {
        effect = vim.key(tapped(key));
    }
    let Effect::Rows(want) = effect else { panic!("{effect:?}") };
    want
}

#[test]
fn stale_epoch_keeps_operator_then_current_reply_applies_it() {
    let mut vim = on("abcdef\n");
    vim.set("wrap");
    let want = request(&mut vim, "dgj");
    assert!(vim.waiting());
    assert_eq!(want.want, None);
    let position = Position { cursor: 3, top: 0, want: 0 };
    assert_eq!(
        vim.row_found(want.epoch + 1, position.clone()),
        Effect::Nothing
    );
    assert!(vim.waiting());
    assert_eq!(vim.text(), "abcdef\n");
    assert!(matches!(vim.row_found(want.epoch, position), Effect::Edits(_)));
    assert_eq!(vim.text(), "def\n");
    assert!(!vim.waiting());
}

#[test]
fn non_boundary_reply_cancels_without_an_edit() {
    let mut vim = on("界abc\n");
    vim.set("wrap");
    let want = request(&mut vim, "dgj");
    assert_eq!(
        vim.row_found(want.epoch, Position { cursor: 1, top: 0, want: 0 }),
        Effect::Nothing
    );
    assert_eq!(vim.text(), "界abc\n");
    assert!(!vim.waiting());
}

#[test]
fn only_boolean_options_offer_a_no_form() {
    use reovim_plugin_vim::options;
    assert_eq!(options("nowrap"), ["nowrap"]);
    assert_eq!(options("colorcolumn"), ["colorcolumn"]);
    for name in ["nocolorcolumn", "noscrolloff", "nolistchars"] {
        assert_eq!(options(name), Vec::<String>::new());
    }
}
