//! Row continuations preserve input while rejecting stale epochs/positions.

mod common;
use common::{on, tapped};
use reovim_client_api::chrome::rows::Position;
use reovim_plugin_vim::{Effect, Key, RowWant, Vim, notation};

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

#[test]
fn scroll_continuation_keeps_its_epoch_and_remembers_the_half_page_count() {
    let mut vim = on(&"abcdefghij\n".repeat(100));
    vim.resized(22, 80);
    let want = request(&mut vim, "2<C-d>");
    assert_eq!(want.delta, 2);
    assert_eq!(want.scroll, Some(reovim_plugin_vim::Scroll::Half));
    let position = Position { cursor: 22, top: 22, want: 0 };
    vim.row_found(want.epoch + 1, position.clone());
    assert_eq!(vim.row_wants(), Some(want.clone()));
    vim.row_found(want.epoch, position);
    assert_eq!(vim.position(), (2, 0));
    assert_eq!(vim.view(22).top, 22);
    let repeated = request(&mut vim, "<C-d>");
    assert_eq!(repeated.delta, 2);
}

#[test]
fn visual_scroll_keeps_the_anchor_until_yank() {
    let text = "abcdefghij\n".repeat(100);
    let mut vim = on(&text);
    vim.resized(22, 80);
    let want = request(&mut vim, "v2<C-d>");
    vim.row_found(want.epoch, Position { cursor: 22, top: 22, want: 0 });
    assert_eq!(
        vim.mode(),
        reovim_plugin_vim::Mode::Visual(reovim_plugin_vim::Visual::Char)
    );
    vim.key(tapped(reovim_plugin_vim::Key::Char('y')));
    assert_eq!(vim.stored('"'), text[..23]);
}

#[test]
fn a_refused_row_motion_rings_and_dot_leaves_it_out() {
    let mut vim = on("ab\ncd\n");
    vim.set("wrap");
    let want = request(&mut vim, "Vgk");
    let here = Position { cursor: 0, top: 0, want: 0 };
    assert_eq!(vim.row_found(want.epoch, here), Effect::Nothing);
    assert!(vim.rung());
    vim.key(tapped(Key::Char('>')));
    let effect = vim.key(tapped(Key::Char('.')));
    assert_eq!(effect, common::fed(&[Key::Char('V'), Key::Char('>')], true));
}
