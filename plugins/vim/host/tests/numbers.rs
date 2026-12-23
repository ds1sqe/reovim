//! Number options through the public owner, context and TUI.

use reovim_client::Host;
use reovim_client::dev::{Clip, Table, Want};
use reovim_client_api::chrome::view_options;
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Kind, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{cell, ops, walk::ROOT};
use std::rc::Rc;

fn scene(name: &str, text: &[u8]) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    rig.file("one", text);
    let host = rig.utilities();
    let editor = Editor::new();
    let vim = editor.clone();
    let table: Table = Box::new(move |want| match want {
        Want::Cell => Some(("vim".into(), vim.booted())),
        Want::Container => {
            Some(("explorer".into(), reovim_plugin_explorer::boot()))
        }
        Want::Named(_) => None,
    });
    let tui =
        opened(&host, table, Clip::none(), "", Some("one"), None).unwrap();
    (rig, host, editor, tui)
}

#[test]
fn unsupported_context_hides_numbers_and_returning_restores_editor_options() {
    let (_rig, _host, _editor, mut tui) = scene("number-context", b"one\n");
    typed(&mut tui, ":set nu<CR>");
    assert_eq!(frame(&mut tui).lines[..1], ["  1 one"]);
    typed(&mut tui, ":explore<CR>");
    assert!(frame(&mut tui).lines.iter().any(|s| s == "one"));
    typed(&mut tui, "G<CR>");
    assert_eq!(frame(&mut tui).lines[..1], ["  1 one"]);
}

#[test]
fn narrow_geometry_preserves_one_editing_column() {
    let (_rig, _host, _editor, mut tui) = scene("number-narrow", b"abcdef\n");
    typed(&mut tui, ":set number<CR>");
    let narrow = tui.frame(3, 2).unwrap();
    assert_eq!(narrow.lines[..1], ["1 a"]);
    assert_eq!(narrow.cursor, (0, 2));
    let tiny = tui.frame(1, 1).unwrap();
    assert_eq!(tiny.lines[..1], ["a"]);
    assert_eq!(tiny.cursor, (0, 0));
}

/// A terminal may say it has no size until it is laid out.
#[test]
fn a_terminal_with_no_columns_is_drawn_and_can_grow() {
    let (_rig, _host, _editor, mut tui) = scene("number-no-size", b"ab\n");
    for (cols, rows) in [(0, 0), (0, 24), (80, 0)] {
        tui.frame(cols, rows).unwrap();
        typed(&mut tui, ":explore<CR>");
        tui.frame(cols, rows).unwrap();
        typed(&mut tui, "G<CR>");
    }
    assert_eq!(frame(&mut tui).lines[..1], ["ab"]);
}

fn snapshot(host: &Host) -> view_options::Values {
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let rd = cell::resolve(ctx, ROOT, "/self/vim/options").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let values = view_options::Call(&mut ctx, h).snapshot().unwrap();
    ops::close(ctx, h).unwrap();
    values
}

#[test]
fn absolute_relative_both_and_off_preserve_source_columns() {
    let (_rig, host, editor, mut tui) = scene("numbers", b"one\ntwo\nthree\n");
    assert_eq!(frame(&mut tui).lines[..3], ["one", "two", "three"]);
    assert!(!snapshot(&host).number);
    typed(&mut tui, ":set number<CR>");
    assert_eq!(frame(&mut tui).lines[..3], ["  1 one", "  2 two", "  3 three"]);
    typed(&mut tui, "jl");
    assert_eq!(editor.position(), (1, 1));
    assert_eq!(frame(&mut tui).cursor, (1, 5));
    typed(&mut tui, ":set relativenumber<CR>");
    assert_eq!(frame(&mut tui).lines[..3], ["  1 one", "  2 two", "  1 three"]);
    typed(&mut tui, ":set nonumber<CR>");
    assert_eq!(frame(&mut tui).lines[..3], ["  1 one", "  0 two", "  1 three"]);
    assert!(snapshot(&host).relativenumber);
    typed(&mut tui, ":set norelativenumber<CR>");
    assert_eq!(frame(&mut tui).lines[..3], ["one", "two", "three"]);
    assert_eq!(frame(&mut tui).cursor, (1, 1));
    assert_eq!(editor.position(), (1, 1));
}

#[test]
fn gutter_follows_scroll_and_retains_source_column_with_tabs_and_utf8() {
    let text = "\tαβ\n".repeat(40);
    let (_rig, _host, editor, mut tui) =
        scene("numbers-scroll", text.as_bytes());
    typed(&mut tui, ":set nu rnu<CR>30Gll");
    let shown = tui.frame(20, 6).unwrap();
    assert!(shown.lines[0].starts_with("  4 "), "{:?}", shown.lines);
    let at = usize::from(shown.cursor.0);
    assert!(shown.lines[at].starts_with(" 30 "));
    assert_eq!(editor.position(), (29, 2));
    assert_eq!(shown.cursor.1, 13, "four gutter, eight tab cells, alpha");
}

#[test]
fn width_grows_at_1000_and_10000_as_nvim() {
    for (lines, prefix) in
        [(999, "999 "), (1000, "1000 "), (9999, "9999 "), (10000, "10000 ")]
    {
        let text = "x\n".repeat(lines);
        let (_rig, _host, _editor, mut tui) =
            scene(&format!("number-width-{lines}"), text.as_bytes());
        typed(&mut tui, ":set number<CR>G");
        let shown = frame(&mut tui);
        assert_eq!(
            shown.lines[usize::from(shown.cursor.0)],
            format!("{prefix}x")
        );
        assert_eq!(usize::from(shown.cursor.1), prefix.len());
        if lines == 9999 {
            typed(&mut tui, "o<Esc>");
            let grown = frame(&mut tui);
            assert_eq!(grown.lines[usize::from(grown.cursor.0)], "10000 ");
            assert_eq!(grown.cursor.1, 6);
            typed(&mut tui, "dd");
            let shrunk = frame(&mut tui);
            assert_eq!(shrunk.lines[usize::from(shrunk.cursor.0)], "9999 x");
            assert_eq!(shrunk.cursor.1, 5);
        }
    }
}

#[test]
fn actual_option_changes_notify_the_cell_and_container() {
    let (_rig, host, _editor, mut tui) = scene("number-events", b"one\n");
    let ctx = host.own();
    let root = cell::resolve(&ctx, ROOT, "/self/vim/options").unwrap();
    let number = cell::resolve(&ctx, root, "number").unwrap();
    let watching = ops::watch(&ctx, number).unwrap();
    let container = ops::watch(&ctx, root).unwrap();
    let (_, cursor) = ops::since(&ctx, 0).unwrap();
    typed(&mut tui, ":set nu<CR>");
    let (events, cursor) = ops::since(&ctx, cursor).unwrap();
    assert!(events.iter().any(|e| e.rd == number && e.kind == Kind::Modify));
    assert!(events.iter().any(|e| e.rd == root && e.kind == Kind::Modify));
    assert_eq!(ops::bytes(&ctx, number).unwrap(), b"1\n");
    typed(&mut tui, ":set nu<CR>");
    let (events, _) = ops::since(&ctx, cursor).unwrap();
    assert!(!events.iter().any(|e| e.rd == number && e.kind == Kind::Modify));
    assert!(!events.iter().any(|e| e.rd == root && e.kind == Kind::Modify));
    typed(&mut tui, ":set number=bad<CR>");
    assert!(snapshot(&host).number, "invalid changes preserve the value");
    assert!(ops::put(&ctx, number, b"0\n".to_vec()).is_err());
    ops::shut(&ctx, &[watching, container]);
}
