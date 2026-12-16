//! Product draft/cache wiring over the contract spike's word parser.

#[path = "tokens/decorations.rs"]
mod decorations;

use reovim_rig::syntax;

use std::rc::Rc;

use reovim_client::dev::{self, Clip, Table};
use reovim_client::{Host, SELF};
use reovim_client_api::{buffers, draft};
use reovim_kernel_interface::{
    Calls, DriverId, Error, Flags, Handle, Kind, Op, Rd, Rights,
};
use reovim_rig::Rig;
use reovim_sdk::{cell, decode, ops};
use reovim_syntax_api::view;
use reovim_text_api::{history, text};

struct Draft {
    host: Rc<Host>,
    rd: Rd,
    h: Handle,
    over: Rd,
    tokens: Option<Handle>,
}

impl Draft {
    fn open(rig: &Rig, name: &str) -> Self {
        let host = rig.host();
        let table: Table = Box::new(|_| None);
        dev::boot(&host, table, Clip::none(), "", None, None, "").unwrap();
        let own = host.own();
        let mut ctx: &dyn Calls = &own;
        let list = cell::resolve(ctx, SELF, "dev/buffers").unwrap();
        let h = ctx.open(list, Rights::WRITE).unwrap();
        let path = format!("/module/fs/root/{name}");
        let source = cell::resolve(ctx, Rd(0), &path).unwrap();
        let rd = buffers::Call(&mut ctx, h).open(source).unwrap();
        ops::close(ctx, h).unwrap();
        let h = ctx.open(rd, Rights::READ.union(Rights::WRITE)).unwrap();
        let pointer = ops::lookup(ctx, rd, "over").unwrap();
        let over = decode(&ops::bytes(ctx, pointer).unwrap()).unwrap();
        let tokens = ops::lookup(ctx, rd, "tokens")
            .ok()
            .map(|rd| ctx.open(rd, Rights::READ).unwrap());
        Self { host, rd, h, over, tokens }
    }

    fn tokens(&self, from: u64, to: u64) -> Result<view::Tokens, Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        view::Call(&mut ctx, self.tokens.unwrap())
            .tokens(view::Range { from, to })
    }

    fn edit(&self, at: u64, len: u64, text: &str) {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        text::Call(&mut ctx, self.h)
            .replace(text::Edit { at, len, text: text.into() })
            .unwrap();
    }

    fn sync(&self) {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        draft::Call(&mut ctx, self.h).sync().unwrap();
    }

    fn reload(&self) {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        draft::Call(&mut ctx, self.h).reload().unwrap();
    }

    fn poll(&self) {
        ops::since(&self.host.own(), 0).unwrap();
    }
}

// Non-default metadata must survive server replies and local cache hits.
fn word(at: u64, len: u64) -> view::Capture {
    view::Capture { at, len, kind: "word".into(), priority: 101 }
}

#[test]
fn live_draft_invalidates_and_contained_ranges_make_no_server_call() {
    let rig = Rig::new("tokens-live");
    rig.file("note.rs", b"one two\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    let ctx = draft.host.own();
    // No syntax view was opened while the draft/first frame was prepared.
    assert!(cell::resolve(&ctx, Rd(0), "/module/syntax/0").is_err());
    let original = draft.tokens(0, 8).unwrap();
    assert_eq!(original.items, [word(0, 3), word(4, 3)]);
    let sent = rig.sent();
    assert_eq!(draft.tokens(1, 2).unwrap().items, [word(0, 3)]);
    assert_eq!(draft.tokens(3, 4).unwrap().items, []);
    assert_eq!(draft.tokens(1, 1).unwrap().items, []);
    assert_eq!(rig.sent(), sent, "a cache hit stays entirely local");
    draft.edit(7, 0, " alpha");
    assert_eq!(ops::bytes(&ctx, draft.over).unwrap(), b"one two\n");
    let live = draft.tokens(0, 14).unwrap();
    assert!(live.generation > original.generation);
    assert_eq!(live.items, [word(0, 3), word(4, 3), word(8, 5)]);
    draft.sync();
    assert_eq!(draft.tokens(0, 14).unwrap(), live);
    assert_eq!(ops::bytes(&ctx, draft.over).unwrap(), b"one two alpha\n");
    let mut calls: &dyn Calls = &ctx;
    history::Call(&mut calls, draft.h).undo().unwrap();
    assert_eq!(draft.tokens(0, 8).unwrap().items, original.items);
}

#[test]
fn every_capacity_flush_refreshes_before_the_next_overlay_edit() {
    let rig = Rig::new("tokens-capacity");
    rig.file("note.rs", b"one\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    draft.tokens(0, 4).unwrap();
    for i in 0..260 {
        draft.edit(3 + i, 0, "x");
    }
    let live = draft.tokens(0, 264).unwrap();
    assert_eq!(live.items, [word(0, 263)]);
    // A reopened view would reset its generation and conceal missed flushes.
    assert_eq!(live.generation, 261);
    draft.sync();
    draft.poll();
    assert_eq!(draft.tokens(0, 264).unwrap(), live);
}

#[test]
fn polled_modify_reload_and_overflow_discard_cached_generations() {
    let rig = Rig::new("tokens-events");
    rig.file("note.rs", b"one two\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    draft.poll();
    draft.tokens(0, 8).unwrap();
    let ctx = draft.host.own();
    ops::call_by_name(
        &ctx,
        draft.over,
        "replace",
        reovim_sdk::encode(&text::Edit { at: 0, len: 3, text: "newer".into() }),
    )
    .unwrap();
    draft.poll();
    draft.reload();
    assert_eq!(draft.tokens(0, 10).unwrap().items, [word(0, 5), word(6, 3)]);
    let sent = rig.sent();
    assert_eq!(draft.tokens(0, 8).unwrap().items, [word(0, 5), word(6, 3)]);
    assert_eq!(rig.sent(), sent);
    let noise = ctx.register(DriverId(0), SELF, Some("noise")).unwrap();
    ctx.report(noise, Flags::READ, &[]).unwrap();
    let h = ctx.open(noise, Rights::READ).unwrap();
    ops::ready(ctx.submit(Op::Watch { h, on: true })).unwrap();
    for _ in 0..1100 {
        ctx.changed(noise, Kind::Modify).unwrap();
    }
    assert_eq!(draft.tokens(0, 10).unwrap().items, [word(0, 5), word(6, 3)]);
    assert!(rig.sent() > sent, "overflow cannot reuse the cached generation");
}

#[test]
fn stale_view_reopens_over_the_visible_draft_and_reload_takes_the_source() {
    let rig = Rig::new("tokens-stale");
    rig.file("note.rs", b"one\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    draft.tokens(0, 4).unwrap();
    draft.edit(3, 0, " alpha");
    let ctx = draft.host.own();
    ops::call_by_name(
        &ctx,
        draft.over,
        "replace",
        reovim_sdk::encode(&text::Edit {
            at: 0,
            len: 3,
            text: "changed".into(),
        }),
    )
    .unwrap();
    // A miss refreshes the view even before an event poll.
    assert_eq!(draft.tokens(4, 9).unwrap().items, [word(4, 5)]);
    draft.poll();
    let sent = rig.sent();
    assert_eq!(draft.tokens(4, 9).unwrap().items, [word(4, 5)]);
    assert!(rig.sent() > sent, "Modify invalidates an otherwise cached hit");
    assert_eq!(draft.tokens(0, 10).unwrap().items, [word(0, 3), word(4, 5)]);
    draft.reload();
    assert_eq!(draft.tokens(0, 8).unwrap().items, [word(0, 7)]);
}

#[test]
fn no_language_or_module_leaves_the_draft_without_tokens() {
    let rig = Rig::new("tokens-optional");
    rig.file("note.rs", b"one\n");
    rig.file("note", b"two\n");
    assert!(Draft::open(&rig, "note.rs").tokens.is_none());
    rig.load("syntax", syntax::boot()).unwrap();
    assert!(Draft::open(&rig, "note").tokens.is_none());
}

#[test]
fn syntax_pressure_keeps_the_large_unicode_draft_available() {
    let rig = Rig::new("tokens-large");
    rig.file("note.rs", b"one\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    draft.tokens(0, 4).unwrap();
    // The fixture bounds both snapshots and overlays to 64 KiB.
    let text = format!("{}alpha", "\u{2003}".repeat(22000));
    draft.edit(3, 0, &text);
    let end = 3 + text.len() as u64;
    assert_eq!(draft.tokens(end - 5, end), Err(Error::NoSpace));
    assert_eq!(
        ops::bytes(&draft.host.own(), draft.rd).unwrap(),
        format!("one{text}\n").as_bytes()
    );
}

#[test]
fn gone_view_is_never_served_from_cache_and_close_retires_the_replacement() {
    let rig = Rig::new("tokens-gone");
    rig.file("note.rs", b"one\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    draft.poll();
    draft.tokens(0, 4).unwrap();
    let ctx = draft.host.own();
    let rd = cell::resolve(&ctx, Rd(0), "/module/syntax/0").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    ops::close(&ctx, h).unwrap();
    draft.poll();
    let sent = rig.sent();
    assert_eq!(draft.tokens(0, 4).unwrap().items, [word(0, 3)]);
    assert!(rig.sent() > sent, "Gone cannot answer a cached hit");
    let view = cell::resolve(&ctx, Rd(0), "/module/syntax/1").unwrap();
    let list = cell::resolve(&ctx, SELF, "dev/buffers").unwrap();
    ops::call_by_name(&ctx, list, "close", reovim_sdk::encode(&draft.rd))
        .unwrap();
    assert!(ops::info(&ctx, view).is_err());
}

#[test]
fn saving_a_scratch_as_a_language_file_attaches_tokens_lazily() {
    let rig = Rig::new("tokens-save-as");
    rig.file("note", b"one\n");
    rig.file("new.rs", b"");
    rig.load("syntax", syntax::boot()).unwrap();
    let owner = Draft::open(&rig, "note");
    let own = owner.host.own();
    let mut ctx: &dyn Calls = &own;
    let list = cell::resolve(ctx, SELF, "dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let rd = buffers::Call(&mut ctx, h).scratch().unwrap();
    ops::close(ctx, h).unwrap();
    ops::put(ctx, rd, b"alpha".to_vec()).unwrap();
    let target = cell::resolve(ctx, Rd(0), "/module/fs/root/new.rs").unwrap();
    ops::call_by_name(ctx, rd, "save_as", reovim_sdk::encode(&target)).unwrap();
    let tokens = ops::lookup(ctx, rd, "tokens").unwrap();
    let h = ctx.open(tokens, Rights::READ).unwrap();
    assert_eq!(
        view::Call(&mut ctx, h)
            .tokens(view::Range { from: 0, to: 5 })
            .unwrap()
            .items,
        [word(0, 5)]
    );
}

#[test]
fn an_unpolled_source_generation_cannot_replace_the_visible_drafts_tokens() {
    let rig = Rig::new("tokens-generation");
    rig.file("note.rs", b"one two\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    draft.tokens(0, 3).unwrap();
    let ctx = draft.host.own();
    ops::call_by_name(
        &ctx,
        draft.over,
        "replace",
        reovim_sdk::encode(&text::Edit {
            at: 0,
            len: 7,
            text: "ab cdef".into(),
        }),
    )
    .unwrap();
    assert_eq!(draft.tokens(0, 8).unwrap().items, [word(0, 3), word(4, 3)]);
    draft.reload();
    assert_eq!(draft.tokens(0, 8).unwrap().items, [word(0, 2), word(3, 4)]);
}

#[test]
fn revisiting_viewports_hits_until_the_bounded_cache_evicts_them() {
    let rig = Rig::new("tokens-viewports");
    rig.file("note.rs", b"a b c d e f g h i\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    for at in (0..16).step_by(2) {
        assert_eq!(draft.tokens(at, at + 1).unwrap().items, [word(at, 1)]);
    }
    let sent = rig.sent();
    assert_eq!(draft.tokens(0, 1).unwrap().items, [word(0, 1)]);
    assert_eq!(rig.sent(), sent, "the first viewport is still cached");
    draft.tokens(16, 17).unwrap();
    let sent = rig.sent();
    draft.tokens(0, 1).unwrap();
    assert!(rig.sent() > sent, "a ninth viewport evicts the oldest");
    draft.edit(0, 1, "longer");
    assert_eq!(draft.tokens(2, 3).unwrap().items, [word(0, 6)]);
}

#[test]
fn permanent_open_failure_is_remembered_until_reload() {
    let rig = Rig::new("tokens-refused");
    rig.file("note.py", b"one\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.py");
    assert_eq!(draft.tokens(0, 4), Err(Error::Invalid));
    let sent = rig.sent();
    assert_eq!(draft.tokens(0, 4), Err(Error::Invalid));
    assert_eq!(rig.sent(), sent, "the refused open stays local");
    draft.edit(0, 0, "two ");
    let sent = rig.sent();
    assert_eq!(draft.tokens(0, 8), Err(Error::Invalid));
    assert_eq!(rig.sent(), sent, "typing does not retry a missing parser");
    draft.sync();
    let own = draft.host.own();
    let mut ctx: &dyn Calls = &own;
    history::Call(&mut ctx, draft.h).undo().unwrap();
    let sent = rig.sent();
    assert_eq!(draft.tokens(0, 4), Err(Error::Invalid));
    assert_eq!(rig.sent(), sent, "undo also keeps the refusal memo");
    draft.reload();
    let sent = rig.sent();
    assert_eq!(draft.tokens(0, 4), Err(Error::Invalid));
    assert!(rig.sent() > sent, "reload allows another open attempt");
}

#[test]
fn empty_sync_keeps_cached_viewports_without_a_server_query() {
    let rig = Rig::new("tokens-empty-sync");
    rig.file("note.rs", b"one two\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    let original = draft.tokens(0, 8).unwrap();
    let sent = rig.sent();
    draft.sync();
    assert_eq!(draft.tokens(0, 8).unwrap(), original);
    assert_eq!(rig.sent(), sent, "no source write needs acknowledgement");
}

#[test]
fn a_failed_real_flush_refresh_discards_cache_and_reopens() {
    let rig = Rig::new("tokens-failed-refresh");
    rig.file("note.rs", b"one\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    draft.tokens(0, 4).unwrap();
    draft.edit(3, 0, " alpha");
    let live = draft.tokens(0, 10).unwrap();
    let ctx = draft.host.own();
    let rd = cell::resolve(&ctx, Rd(0), "/module/syntax/0").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    ops::close(&ctx, h).unwrap();
    draft.sync();
    let sent = rig.sent();
    let reopened = draft.tokens(0, 10).unwrap();
    assert_eq!(reopened.items, live.items);
    assert!(rig.sent() > sent, "failed refresh cannot retain cached tokens");
    assert!(cell::resolve(&ctx, Rd(0), "/module/syntax/1").is_ok());
    draft.edit(9, 0, " beta");
    assert_eq!(
        draft.tokens(0, 15).unwrap().items,
        [word(0, 3), word(4, 5), word(10, 4)]
    );
}

#[test]
fn syntax_and_tokens_share_the_draft_generation_and_private_edit_path() {
    let rig = Rig::new("syntax-shared");
    rig.file("note.rs", b"one two\n");
    rig.load("syntax", syntax::boot()).unwrap();
    let draft = Draft::open(&rig, "note.rs");
    let own = draft.host.own();
    let mut ctx: &dyn Calls = &own;
    let rd = ops::lookup(ctx, draft.rd, "syntax").unwrap();
    assert_eq!(ctx.open(rd, Rights::WRITE), Err(Error::Denied));
    let h = ctx.open(rd, Rights::READ).unwrap();
    let first = view::Call(&mut ctx, h).node(1).unwrap();
    assert_eq!(first.generation, draft.tokens(0, 7).unwrap().generation);
    draft.edit(0, 3, "alpha");
    let nodes = view::Call(&mut ctx, h).node(1).unwrap();
    let tokens = draft.tokens(0, 9).unwrap();
    assert_eq!(nodes.generation, tokens.generation);
    assert_eq!(tokens.items[0], word(0, 5));
    assert_eq!(
        view::Call(&mut ctx, h).objects(view::Range { from: 0, to: 1 }),
        Err(Error::Unsupported)
    );
    let folds =
        view::Call(&mut ctx, h).folds(view::Range { from: 0, to: 9 }).unwrap();
    assert_eq!(folds.generation, tokens.generation);
    assert_eq!(
        folds.items,
        [view::Fold { at: 0, len: 5 }, view::Fold { at: 6, len: 3 },]
    );
    assert_eq!(
        view::Call(&mut ctx, draft.tokens.unwrap())
            .folds(view::Range { from: 0, to: 1 }),
        Err(Error::Unsupported)
    );
    assert_eq!(
        view::Call(&mut ctx, h).indent(view::IndentAt {
            line: 0,
            width: 4,
            tabstop: 8
        }),
        Ok(view::Indent { generation: tokens.generation, columns: 0 })
    );
    assert_eq!(
        view::Call(&mut ctx, draft.tokens.unwrap()).indent(view::IndentAt {
            line: 0,
            width: 4,
            tabstop: 8
        }),
        Err(Error::Unsupported)
    );
    assert_eq!(
        view::Call(&mut ctx, draft.tokens.unwrap()).node(1),
        Err(Error::Unsupported)
    );
    ops::close(ctx, h).unwrap();
}

#[test]
fn out_of_source_tokens_are_rejected_before_publication_and_cache() {
    let reply = reovim_sdk::encode(&view::Tokens {
        generation: 1,
        items: vec![word(0, 9)],
        settled: true,
    });
    let (rig, draft) =
        reply_draft("tokens-malformed-source-span", 0, reply, b"one two\n");
    let initial = draft.tokens(0, 8);
    let sent = rig.sent();
    let contained = draft.tokens(1, 2);
    let cached = rig.sent() == sent;
    assert_eq!(ops::whole(&draft.host.own(), draft.h).unwrap(), b"one two\n");
    assert!(
        matches!(initial, Err(Error::Invalid))
            && matches!(contained, Err(Error::Invalid)),
        "initial={initial:?}, contained={contained:?}, cached={cached}"
    );
}

type SyntaxAnswer = dyn Fn(&[u8]) -> reovim_kernel_interface::Reply<Vec<u8>>;

struct SyntaxReply {
    inner: reovim_kernel_interface::Booted,
    method: u16,
    answer: Box<SyntaxAnswer>,
}

impl reovim_kernel_interface::Module for SyntaxReply {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.inner.module.start(ctx, home)
    }
}

impl reovim_kernel_interface::Driver for SyntaxReply {
    fn open(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        rights: Rights,
    ) -> reovim_kernel_interface::Reply<u64> {
        self.inner.drivers[0].open(ctx, rd, rights)
    }

    fn close(
        &self,
        ctx: &dyn Calls,
        h: u64,
    ) -> reovim_kernel_interface::Reply<()> {
        self.inner.drivers[0].close(ctx, h)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: reovim_kernel_interface::Hash,
        method: u16,
        input: &[u8],
    ) -> reovim_kernel_interface::Reply<Vec<u8>> {
        if api == view::hash() && method == self.method {
            return (self.answer)(input);
        }
        self.inner.drivers[0].call(ctx, h, api, method, input)
    }
}

fn reply_draft(
    name: &str,
    method: u16,
    bytes: Vec<u8>,
    source: &[u8],
) -> (Rig, Draft) {
    scripted_draft(name, method, source, move |_| {
        reovim_kernel_interface::Reply::ok(bytes.clone())
    })
}

fn scripted_draft(
    name: &str,
    method: u16,
    source: &[u8],
    answer: impl Fn(&[u8]) -> reovim_kernel_interface::Reply<Vec<u8>> + 'static,
) -> (Rig, Draft) {
    let rig = Rig::new(name);
    rig.file("note.rs", source);
    let reply = Rc::new(SyntaxReply {
        inner: syntax::boot(),
        method,
        answer: Box::new(answer),
    });
    rig.load(
        "syntax",
        reovim_kernel_interface::Booted {
            module: reply.clone(),
            drivers: vec![reply],
        },
    )
    .unwrap();
    let draft = Draft::open(&rig, "note.rs");
    (rig, draft)
}

fn span_replies(at: u64, len: u64, generation: u64) -> [(u16, Vec<u8>); 4] {
    use reovim_sdk::encode;
    [
        (
            0,
            encode(&view::Tokens {
                generation,
                items: vec![word(at, len)],
                settled: true,
            }),
        ),
        (
            4,
            encode(&view::Objects {
                generation,
                items: vec![view::Object { at, len, kind: "word".into() }],
            }),
        ),
        (
            5,
            encode(&view::Folds {
                generation,
                items: vec![view::Fold { at, len }],
            }),
        ),
        (
            7,
            encode(&view::Decorations {
                generation,
                items: vec![view::Decoration { at, len, kind: "word".into() }],
                settled: true,
            }),
        ),
    ]
}

fn query_spans(
    draft: &Draft,
    method: u16,
    range: view::Range,
) -> Result<Vec<(u64, u64)>, Error> {
    let own = draft.host.own();
    let rd = ops::lookup(&own, draft.rd, "syntax").unwrap();
    let h = own.open(rd, Rights::READ).unwrap();
    let mut ctx: &dyn Calls = &own;
    let mut call = view::Call(&mut ctx, h);
    let answer = match method {
        0 => call.tokens(range).map(|answer| {
            answer.items.into_iter().map(|item| (item.at, item.len)).collect()
        }),
        4 => call.objects(range).map(|answer| {
            answer.items.into_iter().map(|item| (item.at, item.len)).collect()
        }),
        5 => call.folds(range).map(|answer| {
            answer.items.into_iter().map(|item| (item.at, item.len)).collect()
        }),
        7 => call.decorations(range).map(|answer| {
            answer.items.into_iter().map(|item| (item.at, item.len)).collect()
        }),
        _ => panic!("unexpected span method"),
    };
    ops::close(&own, h).unwrap();
    answer
}

#[test]
fn geometry_families_reject_overflow_source_and_viewport_violations() {
    for (at, len, from, to) in
        [(u64::MAX, 2, 1, 3), (0, 9, 1, 3), (6, 1, 1, 3), (0, 8, 2, 2)]
    {
        for (method, reply) in span_replies(at, len, 1) {
            let (_rig, draft) =
                reply_draft("reply-spans", method, reply, b"one two\n");
            assert_eq!(
                query_spans(&draft, method, view::Range { from, to }),
                Err(Error::Invalid),
                "method={method}, span=({at},{len})"
            );
            assert_eq!(
                ops::whole(&draft.host.own(), draft.h).unwrap(),
                b"one two\n"
            );
        }
    }
}

#[test]
fn whole_spans_crossing_the_viewport_are_kept_and_tokens_cache_them() {
    for (method, reply) in span_replies(0, 8, 1) {
        let (rig, draft) =
            reply_draft("reply-whole", method, reply, b"one two\n");
        assert_eq!(
            query_spans(&draft, method, view::Range { from: 2, to: 4 }),
            Ok(vec![(0, 8)])
        );
        if method == 0 {
            let sent = rig.sent();
            assert_eq!(draft.tokens(3, 4).unwrap().items, [word(0, 8)]);
            assert_eq!(draft.tokens(3, 3).unwrap().items, []);
            assert_eq!(rig.sent(), sent);
        }
    }
}

#[test]
fn stale_generation_takes_precedence_over_bad_geometry() {
    for (method, reply) in span_replies(0, 9, 2) {
        let (_rig, draft) =
            reply_draft("reply-stale", method, reply, b"one two\n");
        assert_eq!(
            query_spans(&draft, method, view::Range { from: 0, to: 8 }),
            Err(Error::Stale),
            "method={method}"
        );
    }
}

fn node_reply(at: u64, len: u64, missing: bool) -> view::Node {
    view::Node {
        at,
        len,
        missing,
        kind: "node".into(),
        children: vec![],
        before: view::Expected { available: false, symbols: vec![] },
        after: view::Expected { available: false, symbols: vec![] },
    }
}

fn query_node(draft: &Draft, at: u64) -> Result<view::Nodes, Error> {
    let own = draft.host.own();
    let rd = ops::lookup(&own, draft.rd, "syntax").unwrap();
    let h = own.open(rd, Rights::READ).unwrap();
    let result = view::Call(&mut (&own as &dyn Calls), h).node(at);
    ops::close(&own, h).unwrap();
    result
}

#[test]
fn node_selection_and_child_geometry_are_checked_at_the_public_boundary() {
    let mut child_outside = node_reply(1, 6, false);
    child_outside.children.push(view::Child {
        at: 0,
        len: 2,
        missing: false,
        kind: "child".into(),
    });
    for (items, at) in [
        (vec![child_outside], 3),
        (vec![node_reply(0, 2, false)], 2),
        (vec![node_reply(0, 5, false), node_reply(2, 6, false)], 3),
    ] {
        let reply = view::Nodes { generation: 1, items };
        let (_rig, draft) = reply_draft(
            "reply-node",
            1,
            reovim_sdk::encode(&reply),
            b"one two\n",
        );
        assert_eq!(query_node(&draft, at), Err(Error::Invalid));
    }
}

#[test]
fn eof_and_missing_zero_length_nodes_keep_their_public_meaning() {
    for (source, item, at) in [
        (b"one two\n".as_slice(), node_reply(0, 8, false), 8),
        (b"".as_slice(), node_reply(0, 0, false), 0),
        (b"one two\n".as_slice(), node_reply(3, 0, true), 3),
    ] {
        let reply = view::Nodes { generation: 1, items: vec![item] };
        let (_rig, draft) =
            reply_draft("reply-eof", 1, reovim_sdk::encode(&reply), source);
        assert_eq!(query_node(&draft, at), Ok(reply));
    }
}

#[test]
fn negative_indentation_advice_is_preserved() {
    for columns in [-1, -4, i64::MIN] {
        let reply = view::Indent { generation: 1, columns };
        let (_rig, draft) = reply_draft(
            "reply-indent",
            6,
            reovim_sdk::encode(&reply),
            b"one two\n",
        );
        let own = draft.host.own();
        let rd = ops::lookup(&own, draft.rd, "syntax").unwrap();
        let h = own.open(rd, Rights::READ).unwrap();
        let result = view::Call(&mut (&own as &dyn Calls), h)
            .indent(view::IndentAt { line: 0, width: 4, tabstop: 8 });
        ops::close(&own, h).unwrap();
        assert_eq!(result, Ok(reply));
    }
}
