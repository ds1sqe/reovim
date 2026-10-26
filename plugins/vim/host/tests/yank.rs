//! Exact source segments and local Host deadlines through the real Vim owner.

use reovim_client::{Host, dev};
use reovim_client_api::{NONE, looks, window};
use reovim_client_tui::{Frame, Tui};
use reovim_kernel_interface::{Calls, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{cell, decode, ops, sgr, walk::ROOT};
use std::{cell::Cell, rc::Rc};

thread_local! {
    static TIME: Cell<u64> = const { Cell::new(1) };
}

fn clock() -> u64 {
    TIME.get()
}

fn scene(name: &str) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    TIME.set(1);
    let rig = Rig::new(name);
    rig.file("one", b"alpha beta\nsecond\nthird\n");
    let host = Rc::new(Host::over(rig.client(), clock));
    reovim_client::bin::boot(&host, reovim_client::Rvm::none()).unwrap();
    let term = reovim_sdk::env::surface();
    host.load("term", term.module, term.drivers).unwrap();
    let fipe = reovim_plugin_fipe::boot();
    host.load("fipe", fipe.module, fipe.drivers).unwrap();
    let booted = reovim_module_coreutils::boot("");
    host.load("coreutils", booted.module, booted.drivers).unwrap();
    let editor = Editor::new();
    let vim = editor.clone();
    let table: dev::Table =
        Box::new(move |_| Some(("vim".into(), vim.booted())));
    let tui =
        opened(&host, table, dev::Clip::none(), "", Some("one"), None).unwrap();
    (rig, host, editor, tui)
}

fn zero(host: &Host) -> reovim_kernel_interface::Rd {
    cell::resolve(&host.own(), ROOT, "/self/dev/windows/0").unwrap()
}

fn runs(host: &Host, window: reovim_kernel_interface::Rd) -> Vec<looks::Look> {
    let ctx = host.own();
    let source = if window != NONE && ops::info(&ctx, window).is_ok() {
        window
    } else {
        zero(host)
    };
    let current = cell::resolve(&ctx, source, "current").unwrap();
    let view: window::View =
        decode(&ops::bytes(&ctx, current).unwrap()).unwrap();
    let name = ops::info(&ctx, view.over).unwrap().name.unwrap();
    let node =
        cell::resolve(&ctx, ROOT, &format!("/self/vim/{name}/looks")).unwrap();
    let h = ctx.open(node, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let answer = looks::Call(&mut calls, h)
        .runs(looks::Range { from: 0, to: 1000, window })
        .unwrap();
    ops::close(&ctx, h).unwrap();
    answer.items
}

fn flashing(shown: &Frame) -> bool {
    shown
        .runs
        .iter()
        .flatten()
        .any(|run| run.style == sgr::look(sgr::INCSEARCH))
}

#[test]
fn char_line_and_visual_block_yanks_keep_their_exact_segments() {
    for (keys, expected) in [
        ("yiw", vec![(0, 5)]),
        ("yy", vec![(0, 11)]),
        ("v2ly", vec![(0, 3)]),
        ("Vjy", vec![(0, 18)]),
        ("<C-v>jly", vec![(0, 2), (11, 13)]),
    ] {
        let (_rig, host, editor, mut tui) = scene(&format!("yank-{keys}"));
        typed(&mut tui, keys);
        let items = runs(&host, zero(&host));
        let segments: Vec<_> = items.iter().map(|v| (v.from, v.to)).collect();
        assert_eq!(segments, expected, "{keys}");
        assert!(items.iter().all(|v| v.style == sgr::INCSEARCH
            && v.priority == 200
            && v.until == 150_000_001));
        assert_eq!(runs(&host, NONE), []);
        assert!(flashing(&frame(&mut tui)));
        TIME.set(80_000_001);
        tui.tick().unwrap();
        assert!(flashing(&frame(&mut tui)));
        TIME.set(200_000_001);
        tui.tick().unwrap();
        assert!(!flashing(&frame(&mut tui)));
        assert_eq!(editor.text(), "alpha beta\nsecond\nthird\n");
    }
}

#[test]
fn replacement_edit_and_macro_execution_obey_flash_lifetime() {
    let (_rig, host, _editor, mut tui) = scene("yank-replacement");
    typed(&mut tui, "yiw");
    TIME.set(50_000_001);
    typed(&mut tui, "wyiw");
    let items = runs(&host, zero(&host));
    assert_eq!(
        (items[0].from, items[0].to, items[0].until),
        (6, 10, 200_000_001)
    );
    TIME.set(150_000_001);
    tui.tick().unwrap();
    assert!(flashing(&frame(&mut tui)));
    typed(&mut tui, "x");
    assert_eq!(runs(&host, zero(&host)), []);
    assert!(!flashing(&frame(&mut tui)));
    typed(&mut tui, "qayiwq");
    assert!(flashing(&frame(&mut tui)));
    TIME.set(400_000_001);
    tui.tick().unwrap();
    frame(&mut tui);
    typed(&mut tui, "@a");
    assert!(!flashing(&frame(&mut tui)));
}

#[test]
fn an_inactive_flash_belongs_to_its_window_and_close_retires_it() {
    let (_rig, host, _editor, mut tui) = scene("yank-window");
    typed(&mut tui, "<C-w>vyiw");
    assert_eq!(runs(&host, zero(&host)), []);
    let ctx = host.own();
    let right = cell::resolve(&ctx, ROOT, "/self/dev/windows/1").unwrap();
    assert_ne!(runs(&host, right), []);
    typed(&mut tui, "<C-w>l");
    let before = frame(&mut tui);
    assert!(flashing(&before));
    TIME.set(150_000_001);
    tui.tick().unwrap();
    assert!(!flashing(&frame(&mut tui)));
    typed(&mut tui, "<C-w>hyiw<C-w>c");
    assert!(!flashing(&frame(&mut tui)));
    assert_eq!(runs(&host, right), []);
}

#[test]
fn expiry_repaints_distinct_buffers_without_rereading_source_or_looks() {
    let (rig, host, editor, mut tui) = scene("yank-two-buffers");
    rig.file("two", b"different buffer\nnext\n");
    let reads = reovim_rig::looks::counted(&host, "read-counter").unwrap();
    typed(&mut tui, ":vsplit two<CR>");
    frame(&mut tui);
    typed(&mut tui, "yy");
    let shown = frame(&mut tui);
    let ctx = host.own();
    let other = cell::resolve(&ctx, ROOT, "/self/dev/windows/1").unwrap();
    assert!(
        flashing(&shown),
        "text={:?}, first={:?}, other={:?}, frame={shown:?}",
        editor.text(),
        runs(&host, zero(&host)),
        runs(&host, other)
    );
    let before = reads.get();
    let messages = host.wire().link().messages;
    TIME.set(150_000_001);
    tui.tick().unwrap();
    let after = frame(&mut tui);
    assert!(!flashing(&after));
    assert!(after.lines.iter().any(|line| line.contains("alpha beta")));
    assert!(after.lines.iter().any(|line| line.contains("different buffer")));
    assert_eq!(reads.get(), before);
    assert_eq!(host.wire().link().messages, messages);
}
