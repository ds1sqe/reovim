//! Window identity, size and editing mode through the public TUI.
mod command_sizes;
mod growth;
mod press;
use super::{Rd, Windows, common, read_current, window};
use reovim_client_tui::Tui;
use reovim_sdk::{cell, decode, ops, walk::ROOT};

fn press(it: &Windows, tui: &mut Tui, keys: &str) -> Rd {
    common::completed(&it.host, tui, keys);
    tui.frame(80, 23).unwrap();
    it.api(read_current).unwrap().window
}

fn size(it: &Windows, rd: Rd) -> window::Size {
    let ctx = it.host.own();
    let size = cell::resolve(&ctx, rd, "size").unwrap();
    decode(&ops::bytes(&ctx, size).unwrap()).unwrap()
}

fn mode(it: &Windows) -> Vec<u8> {
    let ctx = it.host.own();
    let mode = cell::resolve(&ctx, ROOT, "/self/vim/mode").unwrap();
    ops::bytes(&ctx, mode).unwrap()
}

#[test]
fn swap_keeps_focus_and_neighbour_identity_on_both_axes() {
    let (it, mut tui) = Windows::with_tui("window-mode-swap");
    let right = press(&it, &mut tui, "<Space>w|");
    assert_ne!(right, it.first);
    assert_eq!(mode(&it), b"window\n");
    let stable = it.api(read_current).unwrap();
    press(&it, &mut tui, "lL");
    assert_eq!(it.api(read_current).unwrap(), stable);
    let below = press(&it, &mut tui, "-");
    assert_ne!(below, right);
    assert_eq!(press(&it, &mut tui, "jH"), below);
    assert_eq!(press(&it, &mut tui, "l"), right);
    assert_eq!(press(&it, &mut tui, "j"), it.first);
    assert_eq!(press(&it, &mut tui, "K"), it.first);
    assert_eq!(press(&it, &mut tui, "j"), right);
    assert_eq!(press(&it, &mut tui, "k"), it.first);
    assert_eq!(press(&it, &mut tui, "J"), it.first);
    assert_eq!(press(&it, &mut tui, "h"), below);
    assert_eq!(press(&it, &mut tui, "L"), below);
    assert_eq!(press(&it, &mut tui, "h"), right);
    assert_eq!(press(&it, &mut tui, "o"), right);
    assert_eq!(size(&it, right).cols, 80);
    assert!(it.api(|call| call.inspect(below)).is_err());
    assert!(it.api(|call| call.inspect(it.first)).is_err());
    assert_eq!(mode(&it), b"window\n");
    press(&it, &mut tui, "<Esc>");
    assert_eq!(mode(&it), b"normal\n");
}

#[test]
fn maximize_then_equalize_restores_both_dimensions() {
    let (it, mut tui) = Windows::with_tui("window-mode-fit");
    let tile = press(&it, &mut tui, "<Space>w|-=");
    let equal = size(&it, tile);
    press(&it, &mut tui, "m");
    let maximum = size(&it, tile);
    assert!(maximum.cols > equal.cols && maximum.rows > equal.rows);
    assert_eq!(press(&it, &mut tui, "klj"), tile);
    press(&it, &mut tui, "m");
    assert_eq!(size(&it, tile), equal);
}

#[test]
fn insert_focus_commits_to_each_buffer_and_backspace_deletes() {
    let (it, mut tui) = Windows::with_tui("window-insert-focus");
    let left = press(&it, &mut tui, ":vsplit b<CR>");
    let right = it.first;
    assert_eq!(press(&it, &mut tui, "<C-l>"), right);
    assert_eq!(press(&it, &mut tui, "iAX<BS><C-h>"), left);
    assert_eq!(mode(&it), b"insert\n");
    press(&it, &mut tui, "B<Esc>l.");
    let bytes = |rd| ops::bytes(&it.host.own(), it.view(rd).over).unwrap();
    assert_eq!(bytes(right), b"Aalpha\nbeta\ngamma\ndelta\n");
    assert_eq!(bytes(left), b"BBother\n");
}

#[test]
fn tool_windows_keep_their_allocation_through_window_mode_commands() {
    let (it, mut tui) = Windows::with_tui("window-mode-output");
    let output = press(&it, &mut tui, ":ls<CR>");
    let listing = it.view(output).over;
    let usual = size(&it, output);
    assert_eq!(press(&it, &mut tui, "<Space>wm"), output);
    assert_eq!(size(&it, output), usual);
    assert_eq!(it.editor.message(), "Not available in a tool window");
    assert_eq!(press(&it, &mut tui, "mo<Esc>"), output);
    assert_eq!(it.view(output).over, listing);
    assert!(it.api(|call| call.inspect(it.first)).is_ok());
    assert_eq!(mode(&it), b"normal\n");
}

#[test]
fn typed_control_j_focuses_but_a_register_line_end_moves_in_the_text() {
    let (it, mut tui) = Windows::with_tui("window-typed-control-j");
    it.rig.file("macro", b"xj\ncde\nfgh\n");
    let top = press(&it, &mut tui, ":split macro<CR>");
    assert_eq!(press(&it, &mut tui, "<C-j>"), it.first);
    assert_eq!(press(&it, &mut tui, "<C-k>"), top);
    assert_eq!(press(&it, &mut tui, "\"ayy@a"), top);
    let view = it.view(top);
    assert_eq!(
        ops::bytes(&it.host.own(), view.over).unwrap(),
        b"j\ncde\nfgh\n"
    );
    assert_eq!(view.cursor, b"j\ncde\n".len() as u64);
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
    let right = press(it, tui, "<Space>w|");
    assert_ne!(right, it.first);
    assert_eq!(press(it, tui, "h"), it.first);
    assert_eq!(press(it, tui, "l<Esc>"), right);
    let saved = ops::bytes(&it.host.own(), it.view(right).over).unwrap();
    assert_eq!(saved, b"# Audit\n\nVerify the plan.\n");
}

/// A selection ends when its tab is left, and only then.
#[test]
fn a_selection_changes_the_tab() {
    let (it, mut tui) = Windows::with_tui("selection-tab");
    press(&it, &mut tui, "vgt");
    assert_eq!(mode(&it), b"visual\n");
    let second = press(&it, &mut tui, "<Esc>:tabnew b<CR>");
    for keys in ["vgt", "VgT", "<C-v>1gt"] {
        assert_eq!(press(&it, &mut tui, keys), it.first, "{keys}");
        assert_eq!(mode(&it), b"normal\n", "{keys}");
        assert_eq!(press(&it, &mut tui, "gt"), second, "{keys}");
    }
}
