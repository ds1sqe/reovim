//! Directional focus over decorated windows through the public TUI.
use super::{Rd, Windows, common, read_current};
use reovim_client_tui::Tui;
use reovim_sdk::ops;

fn press(it: &Windows, tui: &mut Tui, keys: &str) -> Rd {
    common::completed(&it.host, tui, keys);
    tui.frame(80, 23).unwrap();
    it.api(read_current).unwrap().window
}

#[test]
fn a_missing_markdown_syntax_payload_keeps_directional_focus_usable() {
    let (it, mut tui) = Windows::with_tui("window-mode-missing-syntax");
    let markdown = reovim_plugin_markdown::boot();
    it.host.load("markdown", markdown.module, markdown.drivers).unwrap();
    markdown_focus(&it, &mut tui);
}

#[test]
fn a_busy_decoration_provider_keeps_directional_focus_usable() {
    let (it, mut tui) = Windows::with_tui("window-mode-busy-looks");
    reovim_rig::looks::pending(&it.host, "pending-looks").unwrap();
    markdown_focus(&it, &mut tui);
}

fn markdown_focus(it: &Windows, tui: &mut Tui) {
    it.rig.file("plan.md", b"# Audit\n\nVerify the plan.\n");
    press(it, tui, ":e plan.md<CR>");
    let left = press(it, tui, "<C-w>v");
    assert_ne!(left, it.first);
    assert_eq!(press(it, tui, "<C-w>l"), it.first);
    assert_eq!(press(it, tui, "<C-w>h"), left);
    let saved = ops::bytes(&it.host.own(), it.view(left).over).unwrap();
    assert_eq!(saved, b"# Audit\n\nVerify the plan.\n");
}
