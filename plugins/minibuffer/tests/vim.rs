//! Vim retains editing policy while the minibuffer owns its line.

use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::{self, Clip};
use reovim_client_api::{Key, mode, window};
use reovim_client_tui::Tui;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, typed};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

fn scene(
    name: &str,
    text: &[u8],
    bars: bool,
) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    rig.file("one", text);
    rig.file("two", b"second\n");
    let host = rig.searching(None);
    let editor = Editor::new();
    let vim = editor.clone();
    let dev = dev::boot(
        &host,
        Box::new(move |_| Some(("vim".into(), vim.booted()))),
        Clip::none(),
        "",
        Some("one"),
        None,
        "",
    )
    .unwrap();
    let plugin = reovim_plugin_minibuffer::boot();
    host.load("minibuffer", plugin.module, plugin.drivers).unwrap();
    if bars {
        let plugin = reovim_plugin_statusline::boot();
        host.load("statusline", plugin.module, plugin.drivers).unwrap();
        let plugin = reovim_plugin_bufferline::boot();
        host.load("bufferline", plugin.module, plugin.drivers).unwrap();
    }
    let mut tui = Tui::open(host.clone(), dev).unwrap();
    frame(&mut tui);
    (rig, host, editor, tui)
}

#[test]
fn minibuffer_only_preserves_the_legacy_row_and_returns_focus() {
    let (_rig, _host, editor, mut tui) =
        scene("minibuffer-legacy", b"first\n", false);
    assert_eq!(frame(&mut tui).status, "one  1:1  r1   ");
    typed(&mut tui, ":");
    let opened = frame(&mut tui);
    assert_eq!(opened.lines[22].trim_end(), "one  1:1  r1");
    assert_eq!(opened.lines[23], ":");
    assert_eq!(opened.cursor, (23, 1));
    typed(&mut tui, "e two<CR>iX<Esc>");
    assert_eq!(editor.text(), "Xsecond\n");
    assert_eq!(editor.state().mode, mode::NORMAL);
    assert_eq!(frame(&mut tui).status, "two  1:1  r2[+]   ");
}

#[test]
fn preview_cancel_operator_and_count_stay_in_vim() {
    let (_rig, _host, editor, mut tui) =
        scene("minibuffer-preview", b"first\npat\npat\npat\n", true);
    let origin = editor.position();
    typed(&mut tui, "/pat");
    assert_eq!(editor.position(), (1, 0));
    assert_eq!(frame(&mut tui).lines.last().unwrap(), "/pat");
    typed(&mut tui, "<Esc>");
    assert_eq!(editor.position(), origin);
    typed(&mut tui, "3/pat<CR>");
    assert_eq!(editor.position(), (3, 0));
    typed(&mut tui, "ggd/pat<CR>");
    assert_eq!(editor.text(), "pat\npat\npat\n");
    typed(&mut tui, ".");
    assert_eq!(editor.text(), "pat\npat\n");
}

#[test]
fn a_recorded_ex_and_search_replay_through_focus_with_one_undo() {
    let (_rig, host, editor, mut tui) =
        scene("minibuffer-macro", b"x x x\npat\nend\n", true);
    typed(&mut tui, "qa:1s/x/y/<CR>/pat<CR>q");
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/registers/a").unwrap();
    let recorded = ops::bytes(&ctx, rd).unwrap();
    assert!(
        String::from_utf8(recorded.clone())
            .unwrap()
            .contains(":1s/x/y/\r/pat\r")
    );
    typed(&mut tui, "@a@@");
    assert_eq!(editor.text(), "y y y\npat\nend\n");
    assert_eq!(editor.position(), (1, 0));
    assert_eq!(ops::bytes(&ctx, rd).unwrap(), recorded);
    typed(&mut tui, "u");
    assert_eq!(editor.text(), "y y x\npat\nend\n");
}

#[test]
fn one_keyboard_write_can_cross_prompt_focus_and_a_buffer_stay() {
    let (_rig, host, editor, mut tui) =
        scene("minibuffer-batch", b"first\n", true);
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let keys =
        reovim_client_api::notation::keys(":s/first/one/<CR>:e two<CR>iX<Esc>")
            .unwrap();
    let bytes =
        keys.into_iter().flat_map(|key| key.code().to_le_bytes()).collect();
    ops::put(&ctx, rd, bytes).unwrap();
    tui.tick().unwrap();
    assert_eq!(editor.text(), "Xsecond\n");
    assert_eq!(editor.state().mode, mode::NORMAL);
    assert!(frame(&mut tui).status.starts_with("two  1:1"));
}

#[test]
fn focused_line_wins_tiny_heights_and_scrolls_to_its_cursor() {
    let (_rig, _host, _editor, mut tui) =
        scene("minibuffer-tiny", b"first\n", true);
    typed(&mut tui, ":");
    for rows in 1..=4 {
        let shown = tui.frame(20, rows).unwrap();
        assert_eq!(shown.lines.last().unwrap(), ":");
        assert_eq!(shown.cursor, (rows - 1, 1));
        assert_eq!(shown.status, "");
    }
    for _ in 0..30 {
        tui.key(Key::Char('界')).unwrap();
    }
    let shown = tui.frame(20, 2).unwrap();
    assert_eq!(shown.lines.last().unwrap(), "界".repeat(9).as_str());
    assert_eq!(shown.cursor, (1, 18));
    typed(&mut tui, "<Esc>");
    let idle = tui.frame(20, 1).unwrap();
    assert_eq!(idle.lines[0], "first");
}

#[test]
fn a_rejected_search_edit_keeps_the_focused_session_usable() {
    let (_rig, host, editor, mut tui) =
        scene("minibuffer-limit", b"first\n", true);
    typed(&mut tui, "/");
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let bytes =
        (0..1024).flat_map(|_| Key::Char('x').code().to_le_bytes()).collect();
    ops::put(&ctx, rd, bytes).unwrap();
    tui.tick().unwrap();
    assert!(
        tui.key(Key::Char('x')).is_ok(),
        "a refused edit must leave the editor running"
    );
    assert_eq!(editor.state().mode, mode::COMMAND);
    let shown = frame(&mut tui);
    assert!(shown.lines[22].contains("refused"));
    typed(&mut tui, "<BS><Esc>ix<Esc>");
    assert_eq!(editor.text(), "xfirst\n");
}

#[test]
fn removing_the_focused_provider_leaves_the_pending_key_for_the_window() {
    let (_rig, host, editor, mut tui) =
        scene("minibuffer-removed", b"first\n", false);
    typed(&mut tui, ":");
    host.unload("minibuffer").unwrap();
    typed(&mut tui, "ix<Esc>");
    assert_eq!(editor.text(), "xfirst\n");
    assert_eq!(editor.state().mode, mode::NORMAL);
}

#[test]
fn rendering_the_minibuffer_never_consumes_queued_input() {
    let (_rig, host, _editor, mut tui) =
        scene("minibuffer-pure-view", b"first\n", true);
    typed(&mut tui, ":se");
    let ctx = host.own();
    let board = cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let view = cell::resolve(&ctx, ROOT, "/self/minibuffer/view").unwrap();
    ops::put(&ctx, board, Key::Char('t').code().to_le_bytes().to_vec())
        .unwrap();
    for _ in 0..2 {
        let value: window::View =
            decode(&ops::bytes(&ctx, view).unwrap()).unwrap();
        assert_eq!(ops::bytes(&ctx, value.over).unwrap(), b":se");
    }
    tui.tick().unwrap();
    let value: window::View = decode(&ops::bytes(&ctx, view).unwrap()).unwrap();
    assert_eq!(ops::bytes(&ctx, value.over).unwrap(), b":set");
}
