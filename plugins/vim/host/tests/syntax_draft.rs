//! Executable draft-to-server spike, using the real Vim/Client and wire.
//! The Client bridge and word parser are scaffolding, not product wiring.

use reovim_rig::syntax;

use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use reovim_client::dev::{Clip, Table};
use reovim_client::{Host, LOCAL_BASE, SELF};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, lines, opened, typed};
use reovim_sdk::{cell, decode, encode, ops};
use reovim_syntax_api::{CAPTURES, syntax as api, view};
use reovim_text_api::history;

fn editor(host: &Rc<Host>) -> Tui {
    let vim = Editor::new();
    let table: Table = Box::new(move |_| Some(("vim".into(), vim.booted())));
    let mut tui =
        opened(host, table, Clip::none(), "", Some("note"), None).unwrap();
    tui.frame(80, 24).unwrap();
    tui
}

/// Client-side stand-in for the later draft/cache owner: read its own
/// draft, push changed bytes, then query. No server-to-Client reads.
struct Bridge {
    host: Rc<Host>,
    draft: Rd,
    source: Rd,
    rd: Rd,
    h: Handle,
    text: Option<String>,
}

impl Bridge {
    fn open(host: &Rc<Host>) -> Self {
        let ctx = host.own();
        let draft = cell::resolve(&ctx, SELF, "dev/buffers/0").unwrap();
        let over = ops::lookup(&ctx, draft, "over").unwrap();
        let source = decode(&ops::bytes(&ctx, over).unwrap()).unwrap();
        let rd = open(&ctx, source, "rust").unwrap();
        assert!(rd.0 < LOCAL_BASE, "the view is served by the server");
        let h = ctx.open(rd, Rights::READ.union(Rights::WRITE)).unwrap();
        Self { host: host.clone(), draft, source, rd, h, text: None }
    }

    fn nodes(&self, at: u64) -> Result<view::Nodes, Error> {
        let mut ctx: &dyn Calls = &self.host.own();
        view::Call(&mut ctx, self.h).node(at)
    }

    fn edit(&self, edit: view::Edit) -> Result<u64, Error> {
        let mut ctx: &dyn Calls = &self.host.own();
        view::Call(&mut ctx, self.h).edit(edit)
    }

    fn tokens(&mut self, from: u64, to: u64) -> Result<view::Tokens, Error> {
        let ctx = self.host.own();
        let text = String::from_utf8(ops::bytes(&ctx, self.draft)?).unwrap();
        if self.text.as_ref() != Some(&text) {
            // Refresh first: undo/reload may already have moved the source.
            let nodes = self.nodes(0)?;
            let len = nodes.items.last().unwrap().len;
            let edit = view::Edit {
                base: nodes.generation,
                at: 0,
                len,
                text: text.clone(),
            };
            self.edit(edit)?;
            self.text = Some(text);
        }
        let mut calls: &dyn Calls = &ctx;
        view::Call(&mut calls, self.h).tokens(view::Range { from, to })
    }
}

fn open(ctx: &dyn Calls, source: Rd, language: &str) -> Result<Rd, Error> {
    let endpoint = cell::resolve(ctx, Rd(0), "/module/syntax/open").unwrap();
    let args = api::Open { source, language: language.into() };
    let bytes = ops::call_by_name(ctx, endpoint, "open", encode(&args))?;
    decode(&bytes)
}

fn revision(bridge: &Bridge) -> history::Tree {
    let ctx = bridge.host.own();
    let bytes = ops::call_by_name(&ctx, bridge.source, "tree", vec![]).unwrap();
    decode(&bytes).unwrap()
}

fn word(at: u64, len: u64) -> view::Capture {
    view::Capture { at, len, kind: "word".into(), priority: 101 }
}

fn bounded(run: fn()) {
    let (sent, received) = mpsc::channel();
    std::thread::spawn(move || {
        run();
        sent.send(()).unwrap();
    });
    received
        .recv_timeout(Duration::from_secs(10))
        .expect("draft/view journey failed or missed its progress bound");
}

#[test]
fn live_insert_reconciles_once_and_clients_keep_independent_views() {
    bounded(live_insert);
}

fn live_insert() {
    let rig = Rig::new("syntax-live");
    rig.file("note", b"one\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let first = rig.utilities();
    let second = rig.utilities();
    let mut tui = editor(&first);
    let mut other_tui = editor(&second);
    let mut view = Bridge::open(&first);
    let mut other = Bridge::open(&second);
    let initial = revision(&view).head;
    assert_eq!(view.tokens(0, 4).unwrap().items, [word(0, 3)]);

    typed(&mut tui, "A alpha");
    assert_eq!(lines(&mut tui)[..1], ["one alpha"]);
    assert_eq!(ops::bytes(&first.own(), view.source).unwrap(), b"one\n");
    let live = view.tokens(4, 9).unwrap();
    assert_eq!(live.items, [word(4, 5)]);
    assert!(live.generation > 1);
    assert_eq!(view.nodes(5).unwrap().generation, live.generation);
    assert_eq!(revision(&view).head, initial);
    assert_eq!(other.tokens(0, 4).unwrap().items, [word(0, 3)]);

    typed(&mut other_tui, "A beta");
    let theirs = other.tokens(4, 8).unwrap();
    assert_eq!(theirs.items, [word(4, 4)]);
    assert_eq!(view.tokens(4, 9).unwrap(), live);
    assert_eq!(ops::bytes(&second.own(), other.source).unwrap(), b"one\n");

    typed(&mut tui, "<Esc>");
    assert_eq!(ops::bytes(&first.own(), view.source).unwrap(), b"one alpha\n");
    assert_eq!(view.tokens(4, 9).unwrap(), live, "acknowledged, not replayed");
    let committed = revision(&view);
    let inserted =
        committed.nodes.iter().find(|node| node.id == committed.head).unwrap();
    assert_eq!(inserted.parent, initial, "one insert is one undo step");

    assert_eq!(other.tokens(4, 8), Err(Error::Stale));
    typed(&mut other_tui, "<Esc>");
    assert_eq!(lines(&mut other_tui)[..1], ["one beta"]);
    assert_eq!(
        ops::bytes(&second.own(), other.source).unwrap(),
        b"one alpha\n"
    );

    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui)[..1], ["one"]);
    assert_eq!(revision(&view).head, initial);
    let undone = view.tokens(0, 4).unwrap();
    assert_eq!(undone.items, [word(0, 3)]);
    assert!(undone.generation > live.generation);
    assert_eq!(view.tokens(0, 4).unwrap().generation, undone.generation);

    // A reopen, like the feeding draft's reload, recovers a conflict.
    typed(&mut other_tui, ":e!<CR>");
    ops::close(&second.own(), other.h).unwrap();
    let mut reopened = Bridge::open(&second);
    assert_eq!(reopened.tokens(0, 4).unwrap().items, [word(0, 3)]);
    ops::close(&first.own(), view.h).unwrap();
    assert_eq!(ops::info(&first.own(), view.rd), Err(Error::Invalid));
    ops::close(&second.own(), reopened.h).unwrap();
}

#[test]
fn stale_edits_and_invalid_spans_preserve_the_current_generation() {
    bounded(refusals);
}

fn refusals() {
    let rig = Rig::new("syntax-refusals");
    rig.file("note", "é one\n".as_bytes());
    rig.load("syntax", syntax::boot()).unwrap();
    let host = rig.utilities();
    let mut tui = editor(&host);
    let mut bridge = Bridge::open(&host);
    assert_eq!(
        open(&host.own(), bridge.source, "unknown"),
        Err(Error::Unsupported)
    );
    assert_eq!(
        open(&host.own(), bridge.source, "../rust"),
        Err(Error::Invalid)
    );
    let original = bridge.tokens(0, 7).unwrap();
    assert_eq!(original.items, [word(0, 2), word(3, 3)]);
    assert_eq!(
        bridge.tokens(1, 2).unwrap(),
        view::Tokens {
            generation: original.generation,
            settled: true,
            items: vec![word(0, 2)],
        }
    );
    assert_eq!(bridge.tokens(2, 2).unwrap().items, []);
    assert_eq!(bridge.tokens(5, 2), Err(Error::Invalid));
    assert_eq!(bridge.tokens(0, 8), Err(Error::Invalid));
    let bad = view::Edit { base: 1, at: 1, len: 0, text: "x".into() };
    assert_eq!(bridge.edit(bad), Err(Error::Invalid));
    let overflow =
        view::Edit { base: 1, at: u64::MAX, len: 1, text: "x".into() };
    assert_eq!(bridge.edit(overflow), Err(Error::Invalid));
    assert_eq!(bridge.tokens(0, 7).unwrap(), original);
    let nodes = bridge.nodes(4).unwrap();
    assert_eq!(nodes.items, [node(3, 3, "word"), node(0, 7, "document"),]);
    assert_eq!(bridge.nodes(7).unwrap().items, [node(0, 7, "document"),]);
    assert_eq!(bridge.nodes(8), Err(Error::Invalid));

    typed(&mut tui, "A new");
    let current = bridge.tokens(7, 10).unwrap();
    assert_eq!(current.items, [word(7, 3)]);
    let stale = view::Edit { base: 1, at: 0, len: 0, text: "bad".into() };
    assert_eq!(bridge.edit(stale), Err(Error::Stale));
    assert_eq!(bridge.tokens(7, 10).unwrap(), current);
    let noop = view::Edit {
        base: current.generation,
        at: 0,
        len: 0,
        text: String::new(),
    };
    assert_eq!(bridge.edit(noop), Ok(current.generation));
    let trim = view::Edit {
        base: current.generation,
        at: 10,
        len: 1,
        text: String::new(),
    };
    let generation = bridge.edit(trim).unwrap();
    assert_eq!(
        bridge.nodes(10).unwrap(),
        view::Nodes {
            generation,
            items: vec![node(7, 3, "word"), node(0, 10, "document"),],
        }
    );
}

#[test]
fn capture_overflow_is_an_error_and_a_smaller_range_still_works() {
    bounded(overflow);
}

fn overflow() {
    let rig = Rig::new("syntax-overflow");
    let text = "x ".repeat(CAPTURES as usize + 1);
    rig.file("note", text.as_bytes());
    rig.load("syntax", syntax::boot()).unwrap();
    let host = rig.utilities();
    let _tui = editor(&host);
    let mut bridge = Bridge::open(&host);
    assert_eq!(bridge.tokens(0, text.len() as u64), Err(Error::NoSpace));
    assert_eq!(
        bridge.tokens(0, 1).unwrap(),
        view::Tokens { generation: 1, items: vec![word(0, 1)], settled: true }
    );
}

#[test]
fn live_queries_acknowledge_capacity_flushes_before_later_edits() {
    bounded(capacity_flush);
}

fn capacity_flush() {
    let rig = Rig::new("syntax-capacity");
    rig.file("note", b"one\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let host = rig.utilities();
    let mut tui = editor(&host);
    let mut bridge = Bridge::open(&host);
    let initial = revision(&bridge).head;
    typed(&mut tui, "A");
    let mut text = String::from("one");
    // Cross the draft's 256-edit bound with a query after every key.
    for _ in 0..260 {
        typed(&mut tui, "x");
        text.push('x');
        let tokens = bridge.tokens(0, text.len() as u64).unwrap();
        assert_eq!(tokens.items, [word(0, text.len() as u64)]);
    }
    let flushed = ops::bytes(&host.own(), bridge.source).unwrap();
    assert!(text.as_bytes().starts_with(&flushed[..flushed.len() - 1]));
    assert_ne!(flushed, format!("{text}\n").as_bytes());
    assert_ne!(revision(&bridge).head, initial);
    let live = bridge.tokens(0, text.len() as u64).unwrap();
    typed(&mut tui, "<Esc>");
    assert_eq!(bridge.tokens(0, text.len() as u64).unwrap(), live);
    assert_eq!(
        ops::bytes(&host.own(), bridge.source).unwrap(),
        format!("{text}\n").as_bytes()
    );
    typed(&mut tui, "u");
    assert_eq!(ops::bytes(&host.own(), bridge.source).unwrap(), flushed);
}

#[test]
fn missing_a_sync_boundary_is_stale_until_the_view_is_reopened() {
    bounded(missed_sync);
}

fn missed_sync() {
    let rig = Rig::new("syntax-missed-sync");
    rig.file("note", b"one\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let host = rig.utilities();
    let mut tui = editor(&host);
    let mut bridge = Bridge::open(&host);
    typed(&mut tui, "Ax");
    assert_eq!(bridge.tokens(0, 4).unwrap().items, [word(0, 4)]);
    typed(&mut tui, &"x".repeat(260));
    assert_eq!(bridge.tokens(0, 264), Err(Error::Stale));
    // Only the view missed an acknowledgement; the draft still accepts edits.
    typed(&mut tui, "y");
    let text = format!("one{}y", "x".repeat(261));
    assert_eq!(
        ops::bytes(&host.own(), bridge.draft).unwrap(),
        format!("{text}\n").as_bytes()
    );
    ops::close(&host.own(), bridge.h).unwrap();
    let mut reopened = Bridge::open(&host);
    assert_eq!(
        reopened.tokens(0, text.len() as u64).unwrap().items,
        [word(0, text.len() as u64)]
    );
}

#[test]
fn declared_tree_projections_refuse_without_changing_the_draft() {
    let rig = Rig::new("syntax-projections");
    rig.file("note", b"one\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let host = rig.utilities();
    let mut tui = editor(&host);
    let mut bridge = Bridge::open(&host);
    typed(&mut tui, "A two");
    let before = bridge.tokens(0, 8).unwrap();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let mut call = view::Call(&mut ctx, bridge.h);
    assert_eq!(call.language(0), Err(Error::Unsupported));
    assert_eq!(
        call.objects(view::Range { from: 0, to: 8 }),
        Err(Error::Unsupported),
    );
    assert_eq!(bridge.tokens(0, 8).unwrap(), before);
    assert_eq!(lines(&mut tui)[..1], ["one two"]);
}

fn node(at: u64, len: u64, kind: &str) -> view::Node {
    view::Node {
        at,
        len,
        kind: kind.into(),
        missing: false,
        children: Vec::new(),
        before: view::Expected { available: false, symbols: Vec::new() },
        after: view::Expected { available: false, symbols: Vec::new() },
    }
}
