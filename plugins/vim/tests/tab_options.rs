//! Window tab stops and shifts match the captured nvim settings.
mod common;

use common::{Vim, typed};
use reovim_kernel_interface::Rd;

fn vim(text: &str) -> Vim {
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, text.as_bytes(), 10, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.set("ts=4 sw=2");
    vim
}

#[test]
fn shifts_and_wanted_columns_use_window_settings() {
    for (keys, expected) in [
        ("gg3>>", "\talpha\n\t  beta\n\t  gamma\n"),
        ("gg3<lt><lt>", "alpha\n  beta\n  gamma\n"),
    ] {
        let mut vim = vim("  alpha\n\tbeta\n \tgamma\n");
        typed(&mut vim, keys);
        assert_eq!(vim.text(), expected);
    }
    let mut vim = vim("\talpha\n0123456789\n");
    typed(&mut vim, "gg0j");
    assert_eq!(vim.position(), (1, 3));
    typed(&mut vim, "k");
    assert_eq!(vim.position(), (0, 0));
    vim.set("ts=8");
    typed(&mut vim, "j");
    assert_eq!(vim.position(), (1, 7));
}

#[test]
fn zero_shiftwidth_and_visual_blocks_use_effective_width() {
    let mut zero = vim("alpha\n");
    zero.set("sw=0");
    typed(&mut zero, ">>");
    assert_eq!(zero.text(), "\talpha\n");
    let mut block = vim("alpha\nbeta\n");
    typed(&mut block, "<C-v>j>");
    assert_eq!(block.text(), "  alpha\n  beta\n");
    typed(&mut block, "gg0<C-v>j<lt>");
    assert_eq!(block.text(), "alpha\nbeta\n");
}

#[test]
fn option_validation_queries_defaults_and_window_copies_are_coherent() {
    let mut vim = vim("\talpha\n");
    for arg in ["ts=0", "ts=257", "ts=-1", "sw=257", "sw=-1"] {
        vim.set(arg);
        assert_eq!(vim.view_options().tabstop, 4);
        assert_eq!(vim.view_options().shiftwidth, 2);
    }
    vim.set("ts?");
    assert!(vim.notice().2.contains("tabstop: 4"));
    vim.set("sw?");
    assert!(vim.notice().2.contains("shiftwidth: 2"));
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.set("ts& sw&");
    assert_eq!(vim.view_options().tabstop, 8);
    assert_eq!(vim.view_options().shiftwidth, 8);
    assert_eq!(vim.window_options(Rd(2)).unwrap().tabstop, 4);
    assert_eq!(vim.window_options(Rd(2)).unwrap().shiftwidth, 2);
}
