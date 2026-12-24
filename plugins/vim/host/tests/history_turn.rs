//! An actual Vim frame retains keys behind a held source write.

mod common;

use std::{cell::Cell, rc::Rc};

use common::one;
use reovim_client::{Clip, jobs::Work};
use reovim_client_api::{Key, draft};
use reovim_kernel_interface::{Calls, Error, Op, Reply, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, typed};
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_text_api::{history, text};

#[test]
fn ctrl_c_can_stop_a_save_behind_a_held_edit() {
    let rig = Rig::new("quit-held-edit");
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
    typed(&mut tui, "AB<Esc>:w<CR>");
    let running = reovim_rig::save_state(&host).unwrap();
    assert_eq!(running.phase, "running");
    assert_eq!(typed(&mut tui, "<C-c>ZQ"), reovim_client_tui::Step::Quit(0));
    let state = reovim_rig::save_state(&host).unwrap();
    assert_eq!(state.sequence, running.sequence);
    assert_eq!(state.phase, "failed");
    assert_eq!(state.error, "cancelled");
    assert!(editor.take_exit_warning().unwrap().contains("file"));
    rig.hold_flush(false);
    for _ in 0..32 {
        host.poll_owned();
        host.serve();
    }
    assert_eq!(rig.disk("file"), b"before\n");
}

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

#[test]
fn a_refused_queued_save_names_its_file_while_path_replies_are_held() {
    let rig = Rig::new("vim-held-path-reply");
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
    // From here a reply that names a place in the tree never comes: a
    // frame that asks for one fails the case.
    rig.hold_paths(true);
    saved(&host, &editor, &mut tui);
    assert!(editor.message().contains("\"file\" "));
    assert!(editor.message().contains("changed since reading it!!!"));
    assert_eq!(rig.disk("file"), b"outside\n");
}

fn saved(
    host: &reovim_client::Host,
    editor: &Editor,
    tui: &mut reovim_client_tui::Tui,
) {
    let deadline = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < deadline {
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
    // Ctrl-C does not stop an undo, so the row must not offer it.
    let ctx = host.own();
    let pending = "/self/vim/pending";
    let pending = reovim_sdk::cell::resolve(&ctx, reovim_client::ROOT, pending);
    let pending = reovim_sdk::ops::bytes(&ctx, pending.unwrap()).unwrap();
    assert_eq!(pending, b"");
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

#[test]
fn a_refused_history_step_keeps_the_cursor_until_the_next_real_undo() {
    let rig = Rig::new("vim-refused-visual-history");
    let original = "A\nnew\nup\nA\nnew";
    rig.file("file", original.as_bytes());
    let (editor, mut tui) = opened_client(&rig);
    let (_, mut peer) = opened_client(&rig);
    typed(&mut tui, "u");
    assert_eq!(editor.message(), "Already at oldest change");
    assert_eq!(editor.position(), (0, 0));
    typed(&mut peer, "rX");
    typed(&mut tui, "2yyGVkP");
    let stale =
        "W12: changed in another Client. :w! keeps mine, :e! takes theirs";
    assert_eq!(editor.message(), stale);
    typed(&mut tui, "ggu");
    assert_eq!(editor.message(), stale);
    assert_eq!(editor.position(), (0, 0));
    assert_eq!(editor.text(), original);
    typed(&mut tui, ":e!<CR>");
    assert_eq!(editor.text(), "X\nnew\nup\nA\nnew");
    typed(&mut tui, "gg2yyGVkP");
    assert_eq!(editor.text(), "X\nnew\nup\nX\nnew");
    typed(&mut tui, "u");
    assert_eq!(editor.text(), "X\nnew\nup\nA\nnew");
    assert_eq!(editor.position(), (4, 0));
    typed(&mut tui, "<C-r>gg<C-r>");
    assert_eq!(editor.message(), "Already at newest change");
    assert_eq!(editor.position(), (0, 0));
    typed(&mut tui, "u");
    assert_eq!(editor.position(), (4, 0));
}

/// A handle on the Server's Buffer of `file`, for `f` to use.
fn shared<T>(
    host: &reovim_client::Host,
    f: impl FnOnce(&mut &dyn Calls, reovim_kernel_interface::Handle) -> T,
) -> T {
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let path = "/module/fs/root/file";
    let source = cell::resolve(ctx, reovim_client::ROOT, path).unwrap();
    let buffer = reovim_rig::buffer_over(ctx, Some(source)).unwrap();
    let h = ctx.open(buffer, Rights::READ | Rights::WRITE).unwrap();
    let answer = f(&mut ctx, h);
    ops::close(ctx, h).unwrap();
    answer
}

/// One edit of the Server's Buffer: the first letter's case.
fn flip(ctx: &mut &dyn Calls, h: reovim_kernel_interface::Handle, made: u64) {
    let text = if made.is_multiple_of(2) { "A" } else { "a" };
    let edit = text::Edit { at: 0, len: 1, text: text.into() };
    text::Call(ctx, h).replace(edit).unwrap();
}

/// 4,095 states before a key is typed: 2 and 3 on the opened text, a
/// long branch of 4 to 4090 that was undone, and head five edits past
/// 3.
fn nearly_full(host: &reovim_client::Host) {
    shared(host, |ctx, h| {
        (2..=4090).for_each(|made| flip(ctx, h, made));
        history::Call(ctx, h).goto(3).unwrap();
        (4091..=4095).for_each(|made| flip(ctx, h, made));
    });
}

/// Past the history's 4,096 states a person goes on editing, undoing
/// and writing. The oldest states make way: undo steps over them to
/// the closest kept one, here the text as opened, and ends there.
#[test]
fn edits_undo_and_a_write_go_on_past_the_history_bound() {
    let rig = Rig::new("vim-history-bound");
    rig.file("file", b"abcdefgh\n");
    let host = rig.utilities();
    nearly_full(&host);
    let (editor, mut tui) = opened_client_of(&host, &rig);
    tui.frame(80, 24).unwrap();
    for text in ["bcdefgh\n", "cdefgh\n", "defgh\n"] {
        typed(&mut tui, "x");
        assert_eq!((editor.text().as_str(), &*editor.message()), (text, ""));
    }
    let kept = shared(&host, |ctx, h| history::Call(ctx, h).tree().unwrap());
    assert_eq!((kept.head, kept.published), (4098, 1));
    let parents = |id| kept.nodes.iter().find(|node| node.id == id);
    assert_eq!((kept.nodes.len(), kept.nodes[1].id), (4096, 4));
    assert_eq!(parents(4091).map(|node| node.parent), Some(1), "3 went");
    typed(&mut tui, "u:w<CR>");
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(rig.disk("file"), b"cdefgh\n");
    let texts = ["bcdefgh", "abcdefgh", "Abcdefgh", "abcdefgh", "Abcdefgh"];
    let mut said = Vec::new();
    for text in texts.into_iter().chain(["abcdefgh", "abcdefgh"]) {
        typed(&mut tui, "u");
        assert_eq!(editor.text(), format!("{text}\n"));
        said.push(editor.message());
    }
    let (passed, rest) = said.split_last().unwrap();
    assert!(rest.iter().all(String::is_empty), "one step each: {rest:?}");
    assert!(passed.starts_with("several changes in one step"), "{passed}");
    // A step on, as a script takes it, says the same.
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let rd = cell::resolve(ctx, ROOT, "/self/dev/buffers/0").unwrap();
    let h = ctx.open(rd, Rights::READ | Rights::WRITE).unwrap();
    history::Call(&mut ctx, h).redo().unwrap();
    let status = draft::Call(&mut ctx, h).status().unwrap();
    assert_eq!(&status.message, passed);
    ops::close(ctx, h).unwrap();
    typed(&mut tui, "u");
    typed(&mut tui, "u");
    assert_eq!(editor.message(), "Already at oldest change");
    assert_eq!(editor.text(), "abcdefgh\n", "the text as opened");
    typed(&mut tui, "x:w<CR>");
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(rig.disk("file"), b"bcdefgh\n");
    let head = shared(&host, |ctx, h| history::Call(ctx, h).current());
    assert_eq!(head.map(|now| (now.head, now.published)), Ok((4099, 4099)));
}

/// As the app opens one: letters typed go through the pairs plugin.
fn opened_client(rig: &Rig) -> (std::rc::Rc<Editor>, reovim_client_tui::Tui) {
    let host = rig.utilities();
    let pairs = reovim_plugin_pairs::boot();
    host.load("pairs", pairs.module, pairs.drivers).unwrap();
    opened_client_of(&host, rig)
}

fn opened_client_of(
    host: &std::rc::Rc<reovim_client::Host>,
    rig: &Rig,
) -> (std::rc::Rc<Editor>, reovim_client_tui::Tui) {
    let editor = Editor::new();
    let tui = opened(
        host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    (editor, tui)
}

#[test]
fn a_put_anchor_waits_for_redo_to_cross_an_older_clients_edits() {
    let rig = Rig::new("vim-older-history");
    let original = "abc\nA\nnew\nup\nB\nold";
    let first = "Xbc\nA\nnew\nup\nB\nold";
    let changed = "Xbc\nA\nYew\nup\nB\nold";
    let pasted = "Xbc\nA\nYew\nup\nA\nYew";
    rig.file("file", original.as_bytes());
    let (_, mut peer) = opened_client(&rig);
    typed(&mut peer, "rX3GrY");
    let (editor, mut tui) = opened_client(&rig);
    assert_eq!(editor.text(), changed);
    for (keys, text, row) in [
        ("2G2yyGVkP", pasted, 4),
        ("u", changed, 5),
        ("u", first, 2),
        ("u", original, 0),
        ("u", original, 0),
        ("<C-r>", first, 0),
        ("<C-r>", changed, 2),
        ("<C-r>", pasted, 5),
        ("uuu", original, 0),
        ("2G2yyGVkP", "abc\nA\nnew\nup\nA\nnew", 4),
        ("u", original, 5),
        ("<C-r>", "abc\nA\nnew\nup\nA\nnew", 5),
    ] {
        typed(&mut tui, keys);
        assert_eq!(editor.text(), text, "{keys}");
        assert_eq!(editor.position(), (row, 0), "{keys}");
    }
}

#[test]
fn undo_behind_a_later_clients_edit_waits_for_its_reload() {
    let rig = Rig::new("vim-later-history");
    let original = "abc\nA\nnew\nup\nB\nold";
    let pasted = "abc\nA\nnew\nup\nA\nnew";
    let changed = "Xbc\nA\nnew\nup\nA\nnew";
    rig.file("file", original.as_bytes());
    let (editor, mut tui) = opened_client(&rig);
    typed(&mut tui, "2G2yyGVkP");
    let (other, mut peer) = opened_client(&rig);
    typed(&mut peer, "rX");
    assert_eq!(other.text(), changed);
    assert_eq!(editor.text(), pasted);
    typed(&mut tui, "u");
    assert_eq!((editor.text().as_str(), editor.position()), (pasted, (4, 0)));
    assert!(editor.message().starts_with("W12: changed in another Client"));
    typed(&mut tui, ":e!<CR>");
    for (keys, text, row) in [
        ("u", pasted, 0),
        ("<C-r>", changed, 0),
        ("u", pasted, 0),
        ("u", original, 5),
        ("<C-r>", pasted, 5),
        ("<C-r>", changed, 0),
        ("u", pasted, 0),
        ("u", original, 5),
    ] {
        typed(&mut tui, keys);
        assert_eq!(editor.text(), text, "{keys}");
        assert_eq!(editor.position(), (row, 0), "{keys}");
    }
}

#[test]
fn undo_of_a_block_put_behind_a_later_edit_waits_for_its_reload() {
    let rig = Rig::new("vim-later-block-history");
    let original = "xa\nyb\nrest\nlast";
    let pasted = "xa\nxb\nrest\nlast";
    let changed = "xa\nxb\nrest\nzast";
    rig.file("file", original.as_bytes());
    let (editor, mut tui) = opened_client(&rig);
    typed(&mut tui, "yl<C-v>jp");
    let (_, mut peer) = opened_client(&rig);
    typed(&mut peer, "Grz");
    assert_eq!(editor.text(), pasted);
    typed(&mut tui, "u");
    assert_eq!((editor.text().as_str(), editor.position()), (pasted, (0, 0)));
    assert!(editor.message().starts_with("W12: changed in another Client"));
    typed(&mut tui, ":e!<CR>");
    for (keys, text, row) in [
        ("u", pasted, 3),
        ("<C-r>", changed, 3),
        ("u", pasted, 3),
        ("u", original, 0),
    ] {
        typed(&mut tui, keys);
        assert_eq!(editor.text(), text, "{keys}");
        assert_eq!(editor.position(), (row, 0), "{keys}");
    }
}

#[test]
fn a_reloaded_peer_edit_does_not_take_the_visual_anchor() {
    let rig = Rig::new("vim-visual-reload");
    let original = "abc\nA\nnew\nup\nB\nold\n";
    let pasted = "abc\nA\nnew\nup\nA\nnew\n";
    let changed = "Xbc\nA\nnew\nup\nA\nnew\n";
    rig.file("file", original.as_bytes());
    let (editor, mut tui) = opened_client(&rig);
    typed(&mut tui, "2G2yyGVkP");
    let (_, mut peer) = opened_client(&rig);
    typed(&mut peer, "rX");
    typed(&mut tui, ":e!<CR>");
    assert_eq!(editor.text(), changed);
    for (keys, text, row) in [
        ("u", pasted, 0),
        ("u", original, 5),
        ("<C-r>", pasted, 5),
        ("<C-r>", changed, 0),
        ("gg2yyGVkP", "Xbc\nA\nnew\nup\nXbc\nA\n", 4),
        ("u", changed, 5),
        ("<C-r>", "Xbc\nA\nnew\nup\nXbc\nA\n", 5),
    ] {
        typed(&mut tui, keys);
        assert_eq!(editor.text(), text);
        assert_eq!(editor.position(), (row, 0));
    }
}

/// Both type, this one loads the shared text and takes the steps back:
/// each `u` lands where its own step was, whoever made it.
#[test]
fn undo_of_another_clients_step_uses_no_place_of_ones_own() {
    let rows = "abc\nA\nnew\nup\nB\nold\n";
    for (name, own, peer, places) in [
        ("a put on lines", "2GyyjVp", "OQ<Esc>", [(0, 0), (2, 0)]),
        ("beside it", "yyjVp", "OQ<Esc>", [(0, 0), (1, 0)]),
        ("a letter", "3Glx", "OQ<Esc>", [(0, 1), (2, 1)]),
        ("letters typed", "3GlaX<Esc>", "OQ<Esc>", [(0, 2), (2, 1)]),
        ("the last row", "2GyyjVp", "Grz", [(5, 0), (2, 0)]),
        ("two steps", "2GyyjVp", "OQ<Esc>Grz", [(6, 0), (0, 0)]),
        ("the same letter", "3GlrX", "3GllrX", [(2, 1), (2, 1)]),
    ] {
        let rig = Rig::new("undo-anothers-step");
        rig.file("file", rows.as_bytes());
        let (editor, mut tui) = opened_client(&rig);
        typed(&mut tui, own);
        tui.frame(80, 24).unwrap();
        let (_, mut other) = opened_client(&rig);
        typed(&mut other, peer);
        other.frame(80, 24).unwrap();
        typed(&mut tui, ":e!<CR>");
        for (step, place) in places.into_iter().enumerate() {
            typed(&mut tui, "u");
            assert_eq!(editor.position(), place, "{name}: undo {step}");
        }
        typed(&mut tui, "uuuu<C-r>");
        assert_eq!(editor.message(), "", "{name}");
        assert!(editor.text() != rows, "{name}: the first step again");
    }
}

/// Letters go to the draft another way than other changes do.
#[test]
fn undo_and_redo_of_letters_typed_go_to_their_place() {
    let rig = Rig::new("undo-typed-letters");
    rig.file("file", b"abcdef\n");
    let (editor, mut tui) = opened_client(&rig);
    for keys in ["0lliX<Esc>", "0lllli(<Esc>", "0cwnew<Esc>", "$aZ<Esc>"] {
        typed(&mut tui, keys);
        tui.frame(80, 24).unwrap();
    }
    assert_eq!(editor.text(), "new()defZ\n");
    for (keys, text, column) in [
        ("0u", "new()def\n", 7),
        ("$u", "abXc()def\n", 0),
        ("$u", "abXcdef\n", 4),
        ("$u", "abcdef\n", 2),
        ("$<C-r>", "abXcdef\n", 2),
        ("$<C-r>", "abXc()def\n", 4),
        ("$<C-r>", "new()def\n", 0),
        ("0<C-r>", "new()defZ\n", 7),
    ] {
        typed(&mut tui, keys);
        tui.frame(80, 24).unwrap();
        assert_eq!(editor.text(), text, "{keys}");
        assert_eq!(editor.position(), (0, column), "{keys} {text}");
    }
}

/// The marks a change of one's own keeps come back with that change.
#[test]
fn undo_of_another_clients_step_moves_no_mark_of_ones_own() {
    let rig = Rig::new("undo-anothers-marks");
    rig.file("file", b"one\ntwo\nthree\nfour\nfive\n");
    let (editor, mut tui) = opened_client(&rig);
    typed(&mut tui, "3Gma1GrX5Gma");
    tui.frame(80, 24).unwrap();
    let (_, mut other) = opened_client(&rig);
    typed(&mut other, "2GrY");
    other.frame(80, 24).unwrap();
    typed(&mut tui, ":e!<CR>u");
    assert_eq!(editor.text(), "Xne\ntwo\nthree\nfour\nfive\n");
    typed(&mut tui, "`a");
    assert_eq!(editor.position(), (4, 0), "the mark as it was set last");
    typed(&mut tui, "u`a");
    assert_eq!(editor.text(), "one\ntwo\nthree\nfour\nfive\n");
    assert_eq!(editor.position(), (2, 0), "the mark as the change found it");
}

/// An edit that was refused and given up made no step: the step another
/// Client made under that number is not taken back as one's own.
#[test]
fn a_refused_edit_leaves_no_place_for_an_undo() {
    let rig = Rig::new("undo-refused-edit");
    rig.file("file", b"one\ntwo\nthree\nfour\nfive\n");
    let (editor, mut tui) = opened_client(&rig);
    let (_, mut other) = opened_client(&rig);
    typed(&mut other, "4G3J");
    other.frame(80, 24).unwrap();
    typed(&mut tui, "3GlrX");
    tui.frame(80, 24).unwrap();
    assert!(editor.message().starts_with("W12"), "{}", editor.message());
    typed(&mut tui, ":e!<CR>gg");
    assert_eq!(editor.text(), "one\ntwo\nthree\nfour five\n");
    typed(&mut tui, "u");
    assert_eq!(editor.text(), "one\ntwo\nthree\nfour\nfive\n");
    assert_eq!(editor.position().0, 3);
}

/// The undo of a block insert too large for its rows waits for the write
/// before it, which stays, and the row says why there was one.
#[test]
fn a_refused_block_insert_waits_for_the_write_before_it() {
    refused_behind_a_write("history-refused-block", &"Q".repeat(400));
}

/// An arrow key makes it two undos. Both are done, and the row still says
/// why after the second, which waits for a reply of its own.
#[test]
fn a_refused_block_insert_of_two_steps_goes_whole_and_says_why() {
    let letters = format!("Q<Left>{}", "Q".repeat(400));
    refused_behind_a_write("history-refused-steps", &letters);
}

fn refused_behind_a_write(name: &str, letters: &str) {
    let rig = Rig::new(name);
    let old = "x\n".repeat(40_000);
    rig.file("file", old.as_bytes());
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
    typed(&mut tui, "x");
    for _ in 0..8 {
        host.poll_owned();
    }
    typed(&mut tui, &format!("j<C-v>GI{letters}<Esc>"));
    assert!(editor.waiting());
    assert!(editor.message().contains("waiting for write"));
    rig.hold_flush(false);
    for _ in 0..4096 {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
        if !editor.waiting() {
            break;
        }
    }
    assert_eq!(editor.message(), "E: the change is over 15 MiB");
    assert!(editor.text() == old[1..], "the change before stays");
    let own = host.own();
    let rd = cell::resolve(&own, reovim_sdk::walk::ROOT, "/self/vim/messages")
        .unwrap();
    let bytes = ops::bytes(&own, rd).unwrap();
    let last = reovim_client_region::messages::parse(&bytes).unwrap().pop();
    assert_eq!(last.unwrap().level, 3, "an error, or it is not shown");
}

/// As typed in the app: every key has its frame, and nothing is held.
#[test]
fn a_refused_block_insert_leaves_no_letter_typed_before_an_arrow() {
    for letters in ["Q<Left>", "Q<Left>W<Left>"] {
        let rig = Rig::new("history-refused-arrows");
        let old = "x\n".repeat(40_000);
        rig.file("file", old.as_bytes());
        let (editor, mut tui) = opened_client(&rig);
        tui.frame(80, 24).unwrap();
        let typed = format!("j<C-v>GI{letters}{}<Esc>", "Q".repeat(400));
        for key in reovim_plugin_vim::notation::keys(&typed).unwrap() {
            tui.key(key).unwrap();
            tui.tick().unwrap();
            tui.frame(80, 24).unwrap();
        }
        let mut frames = 0;
        while editor.waiting() && frames < 4096 {
            tui.tick().unwrap();
            tui.frame(80, 24).unwrap();
            frames += 1;
        }
        assert_eq!(editor.message(), "E: the change is over 15 MiB");
        assert!(editor.text() == old, "{letters}: {:.12}", editor.text());
    }
}

/// A clipboard tool that fails once the wait has begun.
struct Fails(Rc<Cell<bool>>);

impl Work for Fails {
    fn poll(&mut self) -> Option<Result<Vec<u8>, Error>> {
        self.0.get().then_some(Err(Error::Denied))
    }
}
/// Another caller in this Client undoes the draft while `A after` is on its
/// way to the server. What the row says at first, during it and at the end.
fn waits_for_another(name: &str, keys: &str) -> [String; 3] {
    let rig = Rig::new(name);
    rig.file("file", b"before\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let fails = Rc::new(Cell::new(false));
    let tool = fails.clone();
    let clip = Clip::background(Box::new(move |_, _| {
        Ok(Box::new(Fails(tool.clone())))
    }));
    let table = one(editor.clone());
    let mut tui = opened(&host, table, clip, "", Some("file"), None).unwrap();
    tui.frame(80, 24).unwrap();
    let _frame = host.wire().frame_scope();
    rig.hold_flush(true);
    typed(&mut tui, "A after<Esc>");
    typed(&mut tui, keys);
    let first = editor.message();
    let own = host.own();
    let rights = Rights::READ.union(Rights::WRITE);
    let h = own.open(tui.over().unwrap(), rights).unwrap();
    let api = history::hash();
    let undo = Op::Call { h, api, method: 2, input: Vec::new() };
    let Reply::Pending(token) = own.submit(undo) else { panic!("undone") };
    tui.tick().unwrap();
    assert_eq!(editor.message(), "waiting for write");
    fails.set(true);
    let turn = |tui: &mut reovim_client_tui::Tui| {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
    };
    for _ in 0..8 {
        turn(&mut tui);
    }
    let during = editor.message();
    rig.hold_flush(false);
    for _ in 0..4096 {
        turn(&mut tui);
        let _ = own.submit(Op::Ask { token });
        if !editor.waiting() {
            break;
        }
    }
    assert!(!editor.waiting());
    assert_eq!(editor.text(), "before\n");
    [first, during, editor.message()]
}

#[test]
fn a_wait_gives_the_row_back_to_the_message_that_stood_there() {
    for (at, keys, said) in [
        (0, ":%s/nosuch/x/<CR>", "E486: Pattern not found: nosuch"),
        (1, ":set tabstop?<CR>", "tabstop: 8"),
        (2, "", ""),
    ] {
        let name = format!("history-row-back-{at}");
        let [first, during, last] = waits_for_another(&name, keys);
        assert_eq!(first, said);
        assert_eq!(during, "waiting for write", "{said}");
        assert_eq!(last, said);
    }
}

#[test]
fn a_message_that_comes_during_a_wait_stays() {
    let [_, during, last] = waits_for_another("history-row-new", "\"+yy");
    assert_eq!(during, "clipboard: the tool failed");
    assert_eq!(last, during);
}
