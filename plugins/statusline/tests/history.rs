//! A view over the shared Buffer exposes the TUI and status line reads
//! on the wire. Vim edits a local draft over that same kind of Buffer.

use std::cell::Cell;
use std::rc::Rc;

use reovim_client::dev::{self, Clip, Table};
use reovim_client::{Host, ROOT};
use reovim_client_api::Key;
use reovim_client_region::bufferlist;
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Op, Rd, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, Stub, buffer_over, frame, typed};
use reovim_sdk::{cell, ops};
use reovim_text_api::{history, seen, text};

fn long_history(host: &Host) -> Rd {
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let source = cell::resolve(ctx, ROOT, "/module/fs/root/one").unwrap();
    let buffer = buffer_over(ctx, Some(source)).unwrap();
    let h = ctx.open(buffer, Rights::WRITE).unwrap();
    for i in 0..3000 {
        let letter = if i % 2 == 0 { "O" } else { "o" };
        let edit = text::Edit { at: 0, len: 1, text: letter.into() };
        text::Call(&mut ctx, h).replace(edit).unwrap();
    }
    ops::close(ctx, h).unwrap();
    buffer
}

#[derive(Default)]
struct Requests {
    trees: Cell<u32>,
    writes: Cell<u64>,
}

fn scene(rig: &Rig, table: Table) -> (Rc<Host>, Tui, Rd, Rc<Requests>) {
    rig.file("one", b"one\ntwo\n");
    let host = rig.utilities();
    let buffer = long_history(&host);
    let dev = dev::boot(&host, table, Clip::none(), "", Some("one"), None, "")
        .unwrap();
    for (name, plugin) in [
        ("minibuffer", reovim_plugin_minibuffer::boot()),
        ("statusline", reovim_plugin_statusline::boot()),
    ] {
        host.load(name, plugin.module, plugin.drivers).unwrap();
    }
    let mut tui = Tui::open(host.clone(), dev).unwrap();
    assert_eq!(frame(&mut tui).status, "one  1:1  r3001[+] All   ");

    let requests = Rc::new(Requests::default());
    let seen = requests.clone();
    rig.observe(move |op| {
        let Op::Call { api, method, .. } = op else { return };
        if *api == history::hash() && *method == 0 {
            seen.trees.set(seen.trees.get() + 1);
        }
        if *api == seen::hash() && *method == 1 {
            seen.writes.set(seen.writes.get() + 1);
        }
    });
    (host, tui, buffer, requests)
}

fn tree(host: &Host, buffer: Rd) -> history::Tree {
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let h = ctx.open(buffer, Rights::READ).unwrap();
    let tree = history::Call(&mut ctx, h).tree().unwrap();
    ops::close(ctx, h).unwrap();
    tree
}

fn check_tree(host: &Host, buffer: Rd, trees: &Cell<u32>, head: u64) {
    let tree = tree(host, buffer);
    assert_eq!(trees.get(), 1, "the explicit tree read was counted");
    assert_eq!((tree.head, tree.published), (head, 1));
    let last = tree.nodes.last().unwrap();
    assert_eq!((last.id, last.parent), (head, head - 1));
    assert_eq!(last.label, "replace");
}

#[test]
fn a_key_over_a_shared_buffer_draws_its_revision_without_reading_the_tree() {
    let rig = Rig::new("shared-key-history");
    let table: Table = Box::new(|_| {
        let edit = Box::new(|mut ctx: &dyn Calls, _: &_, source| {
            let buffer = buffer_over(ctx, source)?;
            let h = ctx.open(buffer, Rights::WRITE)?;
            let edit = text::Edit { at: 0, len: 0, text: "A".into() };
            text::Call(&mut ctx, h).replace(edit)?;
            ops::close(ctx, h)
        });
        let stub = Stub::typing(&Rc::default(), "", edit);
        Some(("shared".into(), stub))
    });
    let (host, mut tui, buffer, requests) = scene(&rig, table);
    let trees = &requests.trees;
    let builds = rig.history_tree_builds(buffer).unwrap();
    assert_eq!(tui.over(), Some(buffer));
    tui.key(Key::Char('A')).unwrap();
    let after = frame(&mut tui);
    assert_eq!(after.lines[0], "Aone");
    assert_eq!(after.status, "one  1:1  r3002[+] All   ");
    assert_eq!(trees.get(), 0);
    assert_eq!(rig.history_tree_builds(buffer), Some(builds));
    check_tree(&host, buffer, trees, 3002);
    assert_eq!(rig.history_tree_builds(buffer), Some(builds + 1));
}

#[test]
fn vim_keys_after_three_thousand_edits_do_not_fetch_the_tree() {
    let rig = Rig::new("vim-key-history");
    let vim = Editor::new();
    let editor = vim.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), vim.booted())));
    let (host, mut tui, buffer, requests) = scene(&rig, table);
    let trees = &requests.trees;
    let draft = tui.over().unwrap();
    assert_ne!(draft, buffer);
    typed(&mut tui, ":set wrap<CR>");
    let before = host.draft_tree_reads().unwrap();
    let builds = rig.history_tree_builds(buffer).unwrap();
    let copies = host.draft_tree_copies(draft).unwrap();
    let mut writes = 0;
    for (key, cursor, line, revision) in [
        (Key::Char('j'), (1, 0), "one", "r3001[+]"),
        (Key::Char('k'), (0, 0), "one", "r3001[+]"),
        (Key::Char('i'), (0, 0), "one", "r3001[+]"),
        (Key::Char('f'), (0, 1), "fone", "r3002[+]"),
        (Key::Char('o'), (0, 2), "foone", "r3002[+]"),
        (Key::Char('o'), (0, 3), "fooone", "r3002[+]"),
        (Key::Esc, (0, 2), "fooone", "r3002[+]"),
        (Key::Char('x'), (0, 2), "foone", "r3003[+]"),
        (Key::Char('g'), (0, 2), "foone", "r3003[+]"),
        (Key::Char('j'), (1, 2), "foone", "r3003[+]"),
    ] {
        assert!(host.poll_owned().is_none());
        tui.key(key).unwrap();
        host.serve();
        let after = frame(&mut tui);
        assert_eq!(after.cursor, cursor, "{key:?}");
        assert_eq!(after.lines[0], line, "{key:?}");
        assert!(after.status.contains(revision), "{}", after.status);
        assert_eq!(trees.get(), 0, "{key:?}");
        assert_eq!(host.draft_tree_reads(), Some(before), "{key:?}");
        assert_eq!(rig.history_tree_builds(buffer), Some(builds), "{key:?}");
        // A completed edit keeps one prediction. Reads need no copies.
        writes += u64::from(matches!(key, Key::Esc | Key::Char('x')));
        assert_eq!(requests.writes.get(), writes, "{key:?}");
        assert_eq!(
            host.draft_tree_copies(draft),
            Some(copies + writes),
            "{key:?}"
        );
    }
    assert!(bufferlist::modified(&host.own(), draft).unwrap());
    for command in [":e<CR>", ":q<CR>"] {
        typed(&mut tui, command);
        assert!(editor.message().starts_with("E37:"), "{command}");
        assert_eq!(trees.get(), 0, "{command}");
        assert_eq!(host.draft_tree_reads(), Some(before), "{command}");
        assert_eq!(rig.history_tree_builds(buffer), Some(builds), "{command}");
        assert_eq!(
            host.draft_tree_copies(draft),
            Some(copies + writes),
            "{command}"
        );
    }
    check_tree(&host, buffer, trees, 3003);
    assert_eq!(rig.history_tree_builds(buffer), Some(builds + 1));
    assert_eq!(tree(&host, draft).head, 3003);
    assert_eq!(host.draft_tree_reads(), Some(before + 1));
    assert_eq!(host.draft_tree_copies(draft), Some(copies + writes + 1));
}
