//! An actual Vim frame retains keys behind a held source write.

mod common;

use common::one;
use reovim_client_api::Key;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, typed};

#[test]
fn a_write_behind_held_b_keeps_later_c_for_the_next_write() {
    let rig = Rig::new("vim-owned-save-capture");
    rig.file("file", b"before\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    let _frame = host.wire().frame_scope();
    rig.hold_flush(true);
    typed(&mut tui, "AB<Esc>");
    for _ in 0..8 {
        host.poll_owned();
    }
    for key in reovim_plugin_vim::notation::keys(":w<CR>AC<Esc>").unwrap() {
        let result = tui.key(key);
        assert!(result.is_ok(), "{key:?}: {result:?}: {}", editor.message());
    }
    assert!(editor.waiting());
    assert_eq!(rig.disk("file"), b"before\n");
    rig.hold_flush(false);
    saved(&host, &editor, &mut tui);
    assert_eq!(rig.disk("file"), b"beforeB\n");
    assert_eq!(editor.text(), "beforeBC\n");
    let own = host.own();
    let h = reovim_client::Calls::open(
        &own,
        tui.over().unwrap(),
        reovim_client::Rights::READ,
    )
    .unwrap();
    let mut ctx = &own as &dyn reovim_client::Calls;
    let first = reovim_text_api::history::Call(&mut ctx, h).tree().unwrap();
    assert_ne!(first.head, first.published);
    typed(&mut tui, ":w<CR>");
    saved(&host, &editor, &mut tui);
    assert_eq!(rig.disk("file"), b"beforeBC\n");
    let second = reovim_text_api::history::Call(&mut ctx, h).tree().unwrap();
    assert_eq!(second.head, second.published);
    reovim_sdk::ops::close(&own, h).unwrap();
}

#[test]
fn a_queued_save_checks_the_file_before_starting_its_writer() {
    let rig = Rig::new("vim-owned-save-outside");
    rig.file("file", b"before\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    let _frame = host.wire().frame_scope();
    rig.hold_flush(true);
    typed(&mut tui, "AB<Esc>:wq<CR>");
    assert!(editor.waiting());
    rig.file("file", b"outside\n");
    rig.hold_flush(false);
    saved(&host, &editor, &mut tui);
    assert!(editor.message().contains("changed since reading it!!!"));
    assert_eq!(editor.text(), "beforeB\n");
    assert_eq!(rig.disk("file"), b"outside\n");
}

fn saved(
    host: &reovim_client::Host,
    editor: &Editor,
    tui: &mut reovim_client_tui::Tui,
) {
    for _ in 0..1024 {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
        if !editor.waiting() {
            return;
        }
    }
    panic!("owned write did not finish: {}", editor.message());
}

#[test]
fn a_pending_undo_keeps_later_keys_and_consumes_one_per_frame() {
    let rig = Rig::new("vim-owned-history");
    rig.file("file", b"before\n");
    let host = rig.host();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    let _frame = host.wire().frame_scope();
    rig.hold_flush(true);
    typed(&mut tui, "A after<Esc>");
    for _ in 0..8 {
        host.poll_owned();
    }
    tui.key(Key::Char('u')).unwrap();
    assert!(editor.waiting());
    for key in
        reovim_plugin_vim::notation::keys("0i0123456789abcdefg<Esc>").unwrap()
    {
        tui.key(key).unwrap();
        assert!(editor.waiting());
    }
    assert!(editor.message().contains("waiting for write"));
    assert_eq!(tui.frame(80, 24).unwrap().lines[0], "before after");
    rig.hold_flush(false);
    for _ in 0..512 {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
        if !editor.message().contains("waiting for write") {
            break;
        }
    }
    assert!(!editor.message().contains("waiting for write"));
    let mut actual = Vec::new();
    for _ in 0..24 {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        actual.push(tui.frame(80, 24).unwrap().lines[0].clone());
    }
    assert!(actual.iter().any(|line| line == "0before"));
    assert!(actual.iter().any(|line| line == "01before"));
    assert_eq!(actual.last().unwrap(), "0123456789abcdefgbefore");
}

#[test]
fn an_existing_macro_tail_is_kept_beyond_the_source_admission_bound() {
    use reovim_sdk::ops;
    use std::collections::VecDeque;
    let rig = Rig::new("vim-macro-history");
    rig.file("file", b"before\n");
    let host = rig.host();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    let body = "M".repeat(1100);
    typed(&mut tui, &format!("qau0i{body}<Esc>q"));
    let draft = tui.over().unwrap();
    let _frame = host.wire().frame_scope();
    rig.hold_flush(true);
    typed(&mut tui, "A after<Esc>@a");
    assert!(editor.waiting());
    assert!(!editor.input_room());
    assert!(editor.message().contains("1103 queued"));
    let mut source: VecDeque<_> =
        reovim_plugin_vim::notation::keys("0iT<Esc>").unwrap().into();
    rig.hold_flush(false);
    for _ in 0..1800 {
        host.poll_owned();
        host.serve();
        admit_key(&editor, &mut tui, &mut source);
        tui.frame(80, 24).unwrap();
        if source.is_empty() && !editor.waiting() {
            break;
        }
    }
    assert_eq!(source, VecDeque::new());
    assert!(!editor.waiting());
    let mut expected = b"T".to_vec();
    expected.extend_from_slice(body.repeat(2).as_bytes());
    expected.extend_from_slice(b"before\n");
    assert_eq!(ops::bytes(&host.own(), draft).unwrap(), expected);
}

fn admit_key(
    editor: &Editor,
    tui: &mut reovim_client_tui::Tui,
    source: &mut std::collections::VecDeque<Key>,
) {
    if !editor.input_room() || source.is_empty() {
        tui.tick().unwrap();
        return;
    }
    tui.key(source.pop_front().unwrap()).unwrap();
}

#[test]
fn a_lost_undo_reply_keeps_twenty_keys_behind_the_unreconciled_model() {
    use reovim_client::{Fault, Rights};
    use reovim_client_api::draft;
    use reovim_sdk::{decode, ops};
    let rig = Rig::new("vim-lost-history");
    rig.file("file", b"before\n");
    let host = rig.host();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    let _frame = host.wire().frame_scope();
    typed(&mut tui, "A after<Esc>");
    rig.lose_history_reply();
    tui.key(Key::Char('u')).unwrap();
    typed(&mut tui, "0i0123456789abcdefg<Esc>");
    let mut fault = None;
    for _ in 0..256 {
        fault = host.poll_owned().or(fault);
        host.serve();
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
    }
    assert_eq!(fault, Some(Fault::Carrier));
    assert!(!host.wire().server_lost());
    assert!(editor.waiting());
    assert!(editor.message().contains("20 queued"));
    let rd = tui.over().unwrap();
    assert_eq!(ops::bytes(&host.own(), rd).unwrap(), b"before after\n");
    let over = ops::lookup(&host.own(), rd, "over").unwrap();
    let over = decode(&ops::bytes(&host.own(), over).unwrap()).unwrap();
    assert_eq!(rig.client().read_all(over).unwrap(), b"before\n");
    let own = host.own();
    let h = reovim_client::Calls::open(&own, rd, Rights::READ).unwrap();
    let mut ctx: &dyn reovim_client::Calls = &own;
    let status = draft::Call(&mut ctx, h).status().unwrap();
    assert!(status.pending);
    assert!(!status.uncertain);
}

#[test]
fn another_callers_undo_retains_and_orders_the_local_keys() {
    use reovim_client::{Calls, Rights};
    use reovim_kernel_interface::{Op, Out, Reply};
    use reovim_text_api::history;
    let rig = Rig::new("vim-peer-history");
    rig.file("file", b"before\n");
    let host = rig.host();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    let _frame = host.wire().frame_scope();
    rig.hold_flush(true);
    typed(&mut tui, "A after<Esc>");
    for _ in 0..8 {
        host.poll_owned();
    }
    let own = host.own();
    let h = own
        .open(tui.over().unwrap(), Rights::READ.union(Rights::WRITE))
        .unwrap();
    let reply = own.submit(Op::Call {
        h,
        api: history::hash(),
        method: 2,
        input: Vec::new(),
    });
    let Reply::Pending(token) = reply else { panic!("undo: {reply:?}") };
    for key in reovim_plugin_vim::notation::keys("0iPEER<Esc>").unwrap() {
        assert!(tui.key(key).is_ok(), "a held model must never exit");
    }
    assert!(editor.waiting());
    assert!(editor.message().contains("7 queued"));
    rig.hold_flush(false);
    let mut done = false;
    let mut frames = Vec::new();
    for _ in 0..512 {
        host.poll_owned();
        host.serve();
        if !done {
            done = matches!(
                own.submit(Op::Ask { token }),
                Reply::Ready(Ok(Out::Bytes(_)))
            );
        }
        tui.tick().unwrap();
        frames.push(tui.frame(80, 24).unwrap().lines[0].clone());
        if done && !editor.waiting() {
            break;
        }
    }
    assert!(done);
    assert!(frames.iter().any(|line| line == "Pbefore"));
    assert!(frames.iter().any(|line| line == "PEbefore"));
    assert_eq!(frames.last().unwrap(), "PEERbefore");
}

#[test]
fn a_queued_save_remakes_a_parent_removed_before_capture() {
    let rig = Rig::new("held-parent");
    let dir = rig.dir().join("sub");
    std::fs::create_dir(&dir).unwrap();
    rig.file("sub/file", b"before\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("sub/file"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    let _frame = host.wire().frame_scope();
    rig.hold_flush(true);
    typed(&mut tui, "AB<Esc>:w<CR>");
    assert!(editor.waiting());
    std::fs::remove_dir_all(dir).unwrap();
    rig.hold_flush(false);
    saved(&host, &editor, &mut tui);
    assert_eq!(editor.message(), "written; made directory sub/");
    assert_eq!(rig.disk("sub/file"), b"beforeB\n");
    assert_eq!(reovim_rig::save_state(&host).unwrap().directory, "sub/");
    typed(&mut tui, ":w<CR>");
    saved(&host, &editor, &mut tui);
    let state = reovim_rig::save_state(&host).unwrap();
    assert_eq!(state.directory, "");
}
