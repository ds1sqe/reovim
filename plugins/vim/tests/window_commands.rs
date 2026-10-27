//! Window keys produce semantic intents before any layout calculation.
mod common;

use common::{Vim, typed};
use reovim_plugin_vim::Effect;
use reovim_plugin_vim::window_command::WindowCommand;

#[test]
fn window_prefix_retains_and_multiplies_both_counts() {
    for (keys, size) in
        [("<C-w>s", 0), ("2<C-w>s", 2), ("<C-w>3s", 3), ("2<C-w>3s", 6)]
    {
        let mut vim = Vim::default();
        assert_eq!(
            typed(&mut vim, keys),
            Effect::Window(WindowCommand::Split { axis: 2, size }),
            "{keys}"
        );
    }
}

#[test]
fn zero_and_escape_abort_the_prefix_without_moving_text() {
    for prefix in ["<C-w>0", "2<C-w>0", "<C-w><Esc>"] {
        let mut vim = Vim::default();
        vim.loaded(b"alpha\n");
        assert_eq!(typed(&mut vim, prefix), Effect::Nothing);
        typed(&mut vim, "l");
        assert_eq!(vim.position(), (0, 1));
        assert_eq!(vim.text(), "alpha\n");
    }
}

#[test]
fn indexed_window_keys_keep_zero_distinct_from_one() {
    for (keys, expected) in [
        ("<C-w>c", WindowCommand::Close { index: 0, quit: false }),
        ("2<C-w>q", WindowCommand::Close { index: 2, quit: true }),
        ("2<C-w>o", WindowCommand::Only(2)),
        ("<C-w>w", WindowCommand::Cycle { backward: false, index: 0 }),
        ("2<C-w>W", WindowCommand::Cycle { backward: true, index: 2 }),
        ("<C-w>_", WindowCommand::Fit { axis: 2, size: 0 }),
        ("2<C-w>|", WindowCommand::Fit { axis: 1, size: 2 }),
    ] {
        let mut vim = Vim::default();
        assert_eq!(typed(&mut vim, keys), Effect::Window(expected), "{keys}");
    }
}

#[test]
fn tab_keys_keep_absolute_forward_and_relative_backward_counts() {
    use reovim_plugin_vim::tab_command::TabCommand;
    for (keys, backward, count) in [
        ("gt", false, 0),
        ("1gt", false, 1),
        ("8gt", false, 8),
        ("gT", true, 0),
        ("1gT", true, 1),
        ("8gT", true, 8),
    ] {
        let mut vim = Vim::default();
        assert_eq!(
            typed(&mut vim, keys),
            Effect::Tab(TabCommand::Cycle { backward, count }),
            "{keys}"
        );
    }
}
