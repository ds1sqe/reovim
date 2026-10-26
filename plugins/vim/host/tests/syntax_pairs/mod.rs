#[path = "burst.rs"]
mod burst;

use super::{
    Editor, Rig, Tui, editor, frame, install, native, subprocess, tree_line,
    typed,
};
use reovim_client::ROOT;
use reovim_client_api::Key;
use reovim_sdk::{cell, ops};

fn setup(
    file: &str,
    text: &str,
) -> (std::rc::Rc<reovim_client::Host>, Tui, std::rc::Rc<Editor>) {
    let rig = Rig::new("pairs-journey");
    rig.file(file, text.as_bytes());
    native(&rig);
    let (host, tui, vim) = editor(&rig, file);
    let pairs = reovim_plugin_pairs::boot();
    host.load("pairs", pairs.module, pairs.drivers).unwrap();
    (host, tui, vim)
}

#[test]
fn native_pairs_follow_the_injected_tree_and_keep_one_undo() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "pairs::native_pairs_follow_the_injected_tree_and_keep_one_undo",
            &install(),
        );
        return;
    }
    fallback_and_ownership();
    python_quotes();
    rust_angles();
    markup();
}

fn fallback_and_ownership() {
    let (host, mut tui, vim) = setup("note.txt", "\n");
    typed(&mut tui, "i(");
    tree_line(&host, &mut tui, &vim, 0, "()");
    typed(&mut tui, ")");
    tree_line(&host, &mut tui, &vim, 0, "()");
    assert_eq!(vim.position(), (0, 2));
    typed(&mut tui, "<Esc>u");
    tree_line(&host, &mut tui, &vim, 0, "");
    typed(&mut tui, "i(");
    tree_line(&host, &mut tui, &vim, 0, "()");
    let bytes = vim.text();
    super::draft_replace(&host, tui.over().unwrap(), bytes.len(), &bytes);
    typed(&mut tui, ")");
    tree_line(&host, &mut tui, &vim, 0, "())");
    typed(&mut tui, "<Esc>u");
    tree_line(&host, &mut tui, &vim, 0, "");
    typed(&mut tui, "i[{");
    tree_line(&host, &mut tui, &vim, 0, "[{}]");
    typed(&mut tui, "<Left>}");
    tree_line(&host, &mut tui, &vim, 0, "[}{ } ]".replace(' ', "").as_str());
    let ctx = host.own();
    let option = cell::resolve(&ctx, ROOT, "/self/pairs/pairs").unwrap();
    ops::put(&ctx, option, b"false".to_vec()).unwrap();
    typed(&mut tui, "(");
    assert!(vim.text().contains('('));
}

fn python_quotes() {
    let (host, mut tui, vim) = setup("note.py", "\n");
    typed(&mut tui, "i'");
    tree_line(&host, &mut tui, &vim, 0, "''");
    assert_eq!(vim.position(), (0, 1));
    typed(&mut tui, "'");
    tree_line(&host, &mut tui, &vim, 0, "''");
    assert_eq!(vim.position(), (0, 2));
    typed(&mut tui, "'");
    tree_line(&host, &mut tui, &vim, 0, "''''''");
    assert_eq!(vim.position(), (0, 3));
    typed(&mut tui, "<Esc>u");
    tree_line(&host, &mut tui, &vim, 0, "");
}

fn rust_angles() {
    for (source, keys, expected) in [
        ("type X = Vec\n", "A<lt>", "type X = Vec<>"),
        ("some_fn\n", "A<lt>", "some_fn<>"),
        ("a\n", "A<lt>10", "a<10"),
        ("a\n", "A<lt>item.field", "a<item.field"),
        ("a\n", "A<lt>item()", "a<item()"),
        ("a\n", "A<lt>\"x\"", "a<\"x\""),
        ("type X = Vec\n", "A<lt>10", "type X = Vec<10>"),
    ] {
        let (host, mut tui, vim) = setup("note.rs", source);
        typed(&mut tui, keys);
        tree_line(&host, &mut tui, &vim, 0, expected);
        typed(&mut tui, "<Esc>u");
        tree_line(&host, &mut tui, &vim, 0, source.trim_end());
    }
}

fn markup() {
    let (host, mut tui, vim) = setup("note.html", "<p\n");
    typed(&mut tui, "A>");
    tree_line(&host, &mut tui, &vim, 0, "<p></p>");
    drop((vim, tui, host));
    let (host, mut tui, vim) = setup("note.md", "```html\n\n```\n");
    typed(&mut tui, "ji<lt>");
    tree_line(&host, &mut tui, &vim, 1, "<></>");
    typed(&mut tui, "p");
    tree_line(&host, &mut tui, &vim, 1, "<p></p>");
    typed(&mut tui, ">");
    tree_line(&host, &mut tui, &vim, 1, "<p></p>");
    assert_eq!(vim.position(), (1, 3));
    typed(&mut tui, "<Esc>u");
    tree_line(&host, &mut tui, &vim, 1, "");
    drop((vim, tui, host));
    let (host, mut tui, vim) = setup("note.md", "```rust\nsome_fn\n```\n");
    typed(&mut tui, "jA<lt>");
    tree_line(&host, &mut tui, &vim, 1, "some_fn<>");
    tui.key(Key::Esc).unwrap();
    assert_eq!(frame(&mut tui).lines[0], "```rust");
}

#[test]
#[ignore = "release-only pair input-to-frame measurements"]
fn native_pair_frame_budget() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess("pairs::native_pair_frame_budget", &install());
        return;
    }
    let maximum = [40, 80].map(pair_budget).into_iter().max().unwrap();
    assert!(maximum < 16_000_000, "pair frame maximum {maximum} ns");
}

fn pair_budget(size: usize) -> u128 {
    let corpus =
        include_str!("../../../../../kernel/abi/tests/syntax/corpus/rust.rs");
    let mut text = if size == 80 {
        "```rust\nfn target() {}\n".to_owned()
    } else {
        "fn target() {}\n".to_owned()
    };
    while text.len() < size * 1024 {
        text.push_str(corpus);
    }
    if size == 80 {
        text.push_str("\n```\n");
    }
    println!("pair_fixture,{size},bytes={}", text.len());
    let name = if size == 80 { "note.md" } else { "note.rs" };
    let (host, mut tui, vim) = setup(name, &text);
    let screen = frame(&mut tui);
    super::settle(&mut tui, screen);
    typed(&mut tui, if size == 80 { "j0f{a" } else { "0f{a" });
    let row = usize::from(size == 80);
    let mut maximum = 0;
    for i in 0..200 {
        for (key, expected) in [
            (Key::Char('('), "()"),
            (Key::Char('x'), "(x)"),
            (Key::Char(')'), "(x)"),
            (Key::Backspace, "(x"),
            (Key::Backspace, "("),
            (Key::Backspace, ""),
        ] {
            let work = super::tree_work(&host);
            let schedule = super::scheduled();
            let start = std::time::Instant::now();
            tui.key(key).unwrap();
            let mut screen = frame(&mut tui);
            let elapsed = start.elapsed().as_nanos();
            println!("pair_frame,{size},{i},{key:?},{elapsed}");
            super::tree_schedule(size, "pair_input", i, schedule);
            pair_worked(&host, work, size, "pair_input", i);
            maximum = maximum.max(elapsed);
            screen = pair_ready(
                &host,
                &mut tui,
                &vim,
                screen,
                size,
                i,
                &mut maximum,
            );
            assert_eq!(
                screen.lines[row],
                format!("fn target() {{{expected}}}")
            );
        }
    }
    let ctx = host.own();
    let draft = cell::resolve(&ctx, ROOT, "/self/dev/buffers/0").unwrap();
    assert_eq!(ops::bytes(&ctx, draft).unwrap(), text.as_bytes());
    maximum
}

fn pair_ready(
    host: &reovim_client::Host,
    tui: &mut Tui,
    vim: &Editor,
    mut screen: super::Frame,
    size: usize,
    sample: usize,
    maximum: &mut u128,
) -> super::Frame {
    for i in 0..1000 {
        if !vim.waiting() {
            return screen;
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
        let work = super::tree_work(host);
        let schedule = super::scheduled();
        let start = std::time::Instant::now();
        vim.poll_pairs(&host.own()).unwrap();
        tui.tick().unwrap();
        screen = frame(tui);
        let elapsed = start.elapsed().as_nanos();
        println!("pair_continue,{size},{sample},{i},{elapsed}");
        super::tree_schedule(size, "pair_continue", i, schedule);
        pair_worked(host, work, size, "pair_continue", i);
        *maximum = (*maximum).max(elapsed);
    }
    panic!("pair decision failed to settle");
}

#[test]
fn native_pair_wait_cancels_and_rejects_external_changes() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "pairs::native_pair_wait_cancels_and_rejects_external_changes",
            &install(),
        );
        return;
    }
    let text = format!("```rust\n\n{}\n```\n", "fn item() {}\n".repeat(6500));
    let (host, mut tui, vim) = setup("note.md", &text);
    typed(&mut tui, "ji(");
    assert!(vim.waiting(), "cold large fence must defer the decision");
    tui.key(Key::Esc).unwrap();
    assert!(!vim.waiting());
    assert_eq!(vim.state().mode, reovim_client_api::mode::NORMAL);
    assert_eq!(frame(&mut tui).lines[1], "(");
    typed(&mut tui, "u");
    tree_line(&host, &mut tui, &vim, 1, "");

    drop((vim, tui, host));
    let (host, mut tui, vim) = setup("note.md", &text);
    typed(&mut tui, "ji(");
    assert!(vim.waiting());
    let changed = text.replacen("\n\n", "\n!\n", 1);
    let old_len = vim.text().len();
    super::draft_replace(&host, tui.over().unwrap(), old_len, &changed);
    vim.poll_pairs(&host.own()).unwrap();
    tui.tick().unwrap();
    assert!(!vim.waiting());
    assert_eq!(vim.text(), changed);
    assert_eq!(frame(&mut tui).lines[1], "!");

    drop((vim, tui, host));
    let (host, mut tui, vim) = setup("note.md", &text);
    typed(&mut tui, "ji(");
    let accepted = vim.text();
    super::draft_replace(&host, tui.over().unwrap(), accepted.len(), &accepted);
    vim.poll_pairs(&host.own()).unwrap();
    assert!(!vim.waiting(), "same-byte foreign writes cancel provenance");
    assert_eq!(vim.text(), accepted);
    typed(&mut tui, ")");
    tree_line(&host, &mut tui, &vim, 1, "()");
    typed(&mut tui, ")");
    tree_line(&host, &mut tui, &vim, 1, "())");
}

#[test]
fn fallback_ownership_survives_draft_capacity_flushes() {
    let rig = Rig::new("pair-capacity");
    rig.file("note.txt", b"\n");
    let (host, mut tui, vim) = editor(&rig, "note.txt");
    let pairs = reovim_plugin_pairs::boot();
    host.load("pairs", pairs.module, pairs.drivers).unwrap();
    typed(&mut tui, "i");
    for _ in 0..100 {
        typed(&mut tui, "(x)");
        assert_eq!(vim.text(), "(x)\n");
        typed(&mut tui, "<BS><BS><BS>");
        assert_eq!(vim.text(), "\n");
    }
}

#[test]
fn a_pair_keeps_one_undo_at_the_draft_capacity_boundary() {
    let rig = Rig::new("pair-capacity-undo");
    rig.file("note.txt", b"\n");
    let (host, mut tui, vim) = editor(&rig, "note.txt");
    let pairs = reovim_plugin_pairs::boot();
    host.load("pairs", pairs.module, pairs.drivers).unwrap();
    typed(&mut tui, "i");
    for _ in 0..255 {
        typed(&mut tui, "x");
    }
    typed(&mut tui, "(");
    assert!(vim.text().ends_with("()\n"));
    typed(&mut tui, "<Esc>u");
    assert!(!vim.text().contains('('), "undo must remove both halves");
}

#[test]
fn reloading_the_same_pair_provider_drops_owned_closers() {
    let rig = Rig::new("pair-provider-reload");
    rig.file("note.txt", b"\n");
    let (host, mut tui, vim) = editor(&rig, "note.txt");
    let pairs = reovim_plugin_pairs::boot();
    host.load("pairs", pairs.module.clone(), pairs.drivers.clone()).unwrap();
    typed(&mut tui, "i(");
    assert_eq!(vim.text(), "()\n");
    host.unload("pairs").unwrap();
    host.load("pairs", pairs.module, pairs.drivers).unwrap();
    typed(&mut tui, ")");
    assert_eq!(vim.text(), "())\n");
}

fn pair_worked(
    host: &reovim_client::Host,
    before: [u64; 3],
    size: usize,
    phase: &str,
    index: usize,
) {
    let after = super::tree_work(host);
    println!(
        "pair_work,{size},{phase},{index},slices={},slice_ns={},query_ns={}",
        after[0] - before[0],
        after[1] - before[1],
        after[2] - before[2]
    );
}

#[test]
fn exhausting_pair_slots_retains_the_accepted_opener() {
    let rig = Rig::new("pair-slots");
    rig.file("note.txt", b"\n");
    let (host, mut tui, vim) = editor(&rig, "note.txt");
    let pairs = reovim_plugin_pairs::boot();
    host.load("pairs", pairs.module, pairs.drivers).unwrap();
    typed(&mut tui, "i");
    typed(&mut tui, &"(".repeat(65));
    assert_eq!(vim.text(), format!("{}{}\n", "(".repeat(65), ")".repeat(64)));
    assert!(!vim.waiting());
    typed(&mut tui, ")");
    assert_eq!(vim.text(), format!("{}{}\n", "(".repeat(65), ")".repeat(65)));
    typed(&mut tui, "<Esc>u");
    assert_eq!(vim.text(), "\n");
}
#[test]
fn pending_decisions_keep_their_draft_identity() {
    use reovim_client_api::{buffers, draft, pairs};
    use reovim_kernel_interface::{Calls, Error, Rights};
    use reovim_text_api::text;

    let rig = Rig::new("pair-draft-identity");
    rig.file("left", b"\n");
    let (host, tui, _vim) = editor(&rig, "left");
    let plugin = reovim_plugin_pairs::boot();
    host.load("pairs", plugin.module, plugin.drivers).unwrap();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let bh = ctx.open(list, Rights::WRITE).unwrap();
    let left = tui.over().unwrap();
    let right = buffers::Call(&mut ctx, bh).scratch().unwrap();
    let rights = Rights::READ.union(Rights::WRITE);
    let lh = ctx.open(left, rights).unwrap();
    let rh = ctx.open(right, rights).unwrap();
    let provider = cell::resolve(ctx, ROOT, "/self/pairs/resolve").unwrap();
    let ph = ctx.open(provider, Rights::READ).unwrap();
    text::Call(&mut ctx, lh)
        .replace(text::Edit { at: 0, len: 0, text: "x".into() })
        .unwrap();
    let mut key = pairs::PairKey {
        draft: right,
        generation: draft::Call(&mut ctx, rh).generation().unwrap(),
        at: 0,
        cursor: 0,
        scalar: u64::from('('),
    };
    let before = pairs::Call(&mut ctx, ph).before(key.clone()).unwrap();
    assert!(before.active && !before.handled);
    text::Call(&mut ctx, rh)
        .replace(text::Edit { at: 0, len: 0, text: "(".into() })
        .unwrap();
    key.cursor = 1;
    key.generation = draft::Call(&mut ctx, rh).generation().unwrap();
    assert!(pairs::Call(&mut ctx, ph).accepted(key.clone()).unwrap());
    assert_eq!(draft::Call(&mut ctx, lh).generation().unwrap(), key.generation);
    assert_eq!(pairs::Call(&mut ctx, ph).poll(left), Err(Error::Stale));
    pairs::Call(&mut ctx, ph).clear(left).unwrap();
    let reply = pairs::Call(&mut ctx, ph).poll(right).unwrap();
    assert!(reply.handled && reply.edit);
    assert_eq!(reply.generation, key.generation);
    assert_eq!((reply.at, reply.len, reply.cursor), (1, 0, 1));
    assert_eq!(reply.text, ")");
    assert_eq!(ops::bytes(ctx, left).unwrap(), b"x\n");
    assert_eq!(ops::bytes(ctx, right).unwrap(), b"(");
    pairs::Call(&mut ctx, ph).clear(right).unwrap();
    for h in [ph, rh, lh, bh] {
        ops::close(ctx, h).unwrap();
    }
}
