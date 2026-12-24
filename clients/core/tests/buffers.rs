//! `/self/dev/buffers` on a Kernel with fs and text: what a draft
//! holds, the cost of an edit, and what one flush leaves on the server.
//!
//! Nothing in tree opens a draft yet, so each case is the caller a
//! Plugin will be: it holds a handle on what it opened and runs the
//! declared apis on it, the `text` one being the same a server Buffer
//! offers, and reads the Buffer behind the draft through a Client of
//! its own.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use reovim_client::dev::{self, Table};
use reovim_client::{
    Carrier, Client, Clip, Error, Fault, Handle, Host, HostCalls, Rd, Rights,
};
use reovim_client_api::{buffers, draft};
use reovim_host::clock;
use reovim_kernel_interface::wire::{self, Message};
use reovim_kernel_interface::{Calls, Hash, Op, Out, Reply, Token};
use reovim_kernel_runtime::{Connection, Heap, Kernel, Limits, NoLoader};
use reovim_rig::Rig;
use reovim_sdk::{cell, decode, encode, ops};
use reovim_text_api::{SAVE_STATUS_BYTES, bytes, history, publish, seen, text};

mod cancel;
mod current;

/// A draft's rd and the handle its caller holds.
#[derive(Clone, Copy)]
struct Draft {
    rd: Rd,
    h: Handle,
}

/// The api and method the link refuses, where it refuses one.
type Refusal = Rc<Cell<Option<(Hash, u16)>>>;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Entry {
    #[default]
    Normal,
    Withdrawn,
    Committed,
}

const HELD: reovim_kernel_interface::Token =
    reovim_kernel_interface::Token(123_456);

/// One Kernel with text alone, and a link that may refuse one call:
/// what a draft does when the server answers no is what the cases
/// below judge, and a scratch Buffer is all they stand on.
struct Server {
    kernel: Rc<Kernel>,
    refuse: Refusal,
    hold: Rc<Cell<bool>>,
    owned: Rc<RefCell<Vec<Op>>>,
    entry: Rc<Cell<Entry>>,
}

impl Server {
    fn new() -> Self {
        Self::holding(64 << 20)
    }

    fn holding(limit: usize) -> Self {
        let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
        let text = Rc::new(reovim_module_text::Text::with_limit(limit));
        kernel.load("text", text.clone(), vec![text]).unwrap();
        Self {
            kernel: Rc::new(kernel),
            refuse: Refusal::default(),
            hold: Rc::default(),
            owned: Rc::default(),
            entry: Rc::default(),
        }
    }

    /// The one call the link refuses from here on, `None` being a link
    /// that carries everything.
    fn refuses(&self, call: Option<(Hash, u16)>) {
        self.refuse.set(call);
    }

    fn client(&self) -> Client {
        let link = Link {
            kernel: self.kernel.clone(),
            connection: Connection::new(),
            refuse: self.refuse.clone(),
            hold: self.hold.clone(),
            owned: self.owned.clone(),
            queued: None,
            ready: None,
            entry: self.entry.clone(),
            pending: false,
        };
        Client::connect(Box::new(link), Vec::new(), None, clock::now).unwrap()
    }

    /// A Client of its own behind the one door, as the rig makes one.
    fn host(&self) -> Rc<Host> {
        Rc::new(Host::over(self.client(), clock::now))
    }
}

/// The link to that Kernel: every message but the one the case named
/// reaches the server, and that one is `Denied` here.
struct Link {
    kernel: Rc<Kernel>,
    connection: Connection,
    refuse: Refusal,
    hold: Rc<Cell<bool>>,
    owned: Rc<RefCell<Vec<Op>>>,
    queued: Option<Vec<u8>>,
    ready: Option<Vec<u8>>,
    entry: Rc<Cell<Entry>>,
    pending: bool,
}

impl Carrier for Link {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        self.handled(bytes)
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        assert!(self.queued.is_none() && self.ready.is_none());
        let (_, Message::Request(op)) = wire::decode(&bytes).unwrap() else {
            panic!("owned request")
        };
        self.owned.borrow_mut().push(op);
        self.queued = Some(bytes);
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        if let Some(bytes) = self.queued.take() {
            self.ready = Some(self.handled(&bytes)?);
        }
        if self.hold.get() {
            return Ok(None);
        }
        Ok(self.ready.take())
    }
}

impl Link {
    fn handled(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        if let Some(reply) = self.observation(bytes)? {
            return Ok(reply);
        }
        self.dispatched(bytes)
    }

    fn observation(&mut self, bytes: &[u8]) -> Result<Option<Vec<u8>>, Fault> {
        let Some((seq, Message::Request(op))) = wire::decode(bytes) else {
            return Ok(None);
        };
        if self.pending && op == (Op::Cancel { token: HELD }) {
            self.pending = false;
            return Ok(Some(wire::encode(
                seq,
                &Message::Reply(Reply::ok(reovim_kernel_interface::Out::Unit)),
            )));
        }
        if self.pending && op == (Op::Ask { token: HELD }) {
            return Ok(Some(wire::encode(
                seq,
                &Message::Reply(Reply::Pending(HELD)),
            )));
        }
        if self.entry.get() == Entry::Normal
            || !matches!(op,
            Op::Call { api, method, .. }
                if (api == seen::hash() && method == 1)
                    || (api == bytes::hash() && method == 2))
        {
            return Ok(None);
        }
        if self.entry.get() == Entry::Committed {
            self.dispatched(bytes)?;
        }
        self.pending = true;
        Ok(Some(wire::encode(seq, &Message::Reply(Reply::Pending(HELD)))))
    }

    fn dispatched(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        if let Some((seq, Message::Request(Op::Call { api, method, .. }))) =
            wire::decode(bytes)
            && self.refuse.get() == Some((api, method))
        {
            let denied = Message::Reply(Reply::err(Error::Denied));
            return Ok(wire::encode(seq, &denied));
        }
        self.connection
            .handle(&self.kernel, bytes, &mut NoLoader)
            .ok_or(Fault::Wire)
    }
}

/// How many handles `/sys/core` says are open on `rd`, read by another
/// Client: what a handle nobody closed shows up in.
fn handles_on(other: &mut Client, rd: Rd) -> usize {
    let core = other.resolve("/sys/core").unwrap();
    let text = String::from_utf8(other.read_all(core).unwrap()).unwrap();
    let on = format!(" rd={} ", rd.0);
    let held = |line: &&str| line.starts_with("handle ") && line.contains(&on);
    text.lines().filter(held).count()
}

/// A Client with `dev` loaded over a rig, and its list of drafts.
struct Drafts {
    host: Rc<Host>,
    list: Rd,
    /// The handle on the list, opened once as a Plugin opens one.
    h: Handle,
}

impl Drafts {
    /// Only the draft list and its Buffers, with no Plugin holding
    /// the region.
    fn over(rig: &Rig) -> Self {
        Self::hosted(rig.host())
    }

    /// The same over a Host of any rig's making.
    fn hosted(host: Rc<Host>) -> Self {
        let table: Table = Box::new(|_| None);
        let dev =
            dev::boot(&host, table, Clip::none(), "", None, None, "").unwrap();
        let list = cell::resolve(&host.own(), dev, "buffers").unwrap();
        let h = host.own().open(list, Rights::WRITE).unwrap();
        Self { host, list, h }
    }

    /// The one door, taken for the statement that makes an op.
    fn calls(&self) -> HostCalls<'_> {
        self.host.own()
    }

    /// `f` over that door, which is what a declared api's caller side
    /// runs on: every call below is one of these.
    fn on<T>(&self, f: impl FnOnce(&mut &dyn Calls) -> T) -> T {
        let own = self.calls();
        let mut ctx: &dyn Calls = &own;
        f(&mut ctx)
    }

    /// A draft over `source`, held as a Plugin holds one.
    fn open(&self, source: Rd) -> Draft {
        let rd = self.on(|ctx| buffers::Call(ctx, self.h).open(source));
        self.held(rd.unwrap())
    }

    /// A draft over nothing.
    fn scratch(&self) -> Draft {
        self.held(self.scratching().unwrap())
    }

    /// The same as the caller sees it, a refused one included.
    fn scratching(&self) -> Result<Rd, Error> {
        self.on(|ctx| buffers::Call(ctx, self.h).scratch())
    }

    /// That draft out of the tree, and what the close answered.
    fn close(&self, draft: Draft) -> Result<(), Error> {
        self.on(|ctx| buffers::Call(ctx, self.h).close(draft.rd))
    }

    /// The rd with a handle on it, as every case below holds one.
    fn held(&self, rd: Rd) -> Draft {
        let rights = Rights::READ.union(Rights::WRITE);
        Draft { rd, h: self.calls().open(rd, rights).unwrap() }
    }

    /// One edit into the draft, which is what an operator makes.
    fn edit(
        &self,
        draft: Draft,
        at: u64,
        len: u64,
        text: &str,
    ) -> Result<(), Error> {
        let edit = text::Edit { at, len, text: String::from(text) };
        self.on(|ctx| text::Call(ctx, draft.h).replace(edit))
    }

    fn reserve(&self, draft: Draft, edits: u32) -> Result<(), Error> {
        self.on(|ctx| draft::Call(ctx, draft.h).reserve(edits))
    }

    /// The flush.
    fn sync(&self, draft: Draft) -> Result<(), Error> {
        self.synced(draft)
    }

    /// The same as the caller sees it, a refused one included.
    fn synced(&self, draft: Draft) -> Result<(), Error> {
        self.on(|ctx| draft::Call(ctx, draft.h).sync())
    }

    /// The other way out of `Stale`: the server's head, whole,
    /// whatever was pending dropped.
    fn reload(&self, draft: Draft) -> Result<(), Error> {
        self.on(|ctx| draft::Call(ctx, draft.h).reload())
    }

    /// What the draft answers `history.tree` with.
    fn tree(&self, draft: Draft) -> history::Tree {
        self.on(|ctx| history::Call(ctx, draft.h).tree()).unwrap()
    }

    /// Head one revision back, or on.
    fn walk(&self, draft: Draft, back: bool) -> Result<(), Error> {
        let own = self.calls();
        let mut ctx: &dyn Calls = &own;
        let mut call = history::Call(&mut ctx, draft.h);
        if back { call.undo() } else { call.redo() }
    }

    /// The head written back to the source, or to `target`.
    fn save(&self, draft: Draft, target: Option<Rd>) {
        self.on(|ctx| {
            let mut call = publish::Call(ctx, draft.h);
            match target {
                Some(target) => call.save_as(target),
                None => call.save(),
            }
        })
        .unwrap();
    }

    /// What the cell `rd` holds.
    fn bytes(&self, rd: Rd) -> Vec<u8> {
        ops::bytes(&self.calls(), rd).unwrap()
    }

    /// The rd an `over` or a `source` child names.
    fn points(&self, draft: Draft, name: &str) -> Rd {
        let child = cell::resolve(&self.calls(), draft.rd, name).unwrap();
        decode(&self.bytes(child)).unwrap()
    }

    /// The names under `rd`, as `ls` shows them.
    fn names(&self, rd: Rd) -> Vec<String> {
        let own = self.calls();
        let ctx: &dyn Calls = &own;
        let mut names: Vec<String> = ops::children(ctx, rd)
            .unwrap()
            .into_iter()
            .filter_map(|child| ops::info(ctx, child).ok()?.name)
            .collect();
        names.sort();
        names
    }
}

/// The history of the server Buffer `over`, read by another Client.
fn history_of(other: &mut Client, over: Rd) -> history::Tree {
    let out = other.call_by_name(over, "tree", encode(&())).unwrap();
    decode(&out).unwrap()
}

fn flush_status(it: &Drafts, draft: Draft) -> draft::Status {
    it.on(|ctx| draft::Call(ctx, draft.h).status()).unwrap()
}

fn settle(it: &Drafts, draft: Draft) {
    for _ in 0..128 {
        it.host.poll_owned();
        it.sync(draft).unwrap();
        if !flush_status(it, draft).pending {
            return;
        }
    }
    panic!("owned draft did not finish its finite schedule")
}

#[test]
fn an_owned_flush_keeps_new_typing_while_its_reply_is_held() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    let mut other = server.client();
    let _frame = it.host.wire().frame_scope();
    server.hold.set(true);
    it.edit(draft, 0, 0, "A").unwrap();
    it.sync(draft).unwrap();
    assert!(flush_status(&it, draft).pending);
    for _ in 0..8 {
        it.host.poll_owned();
    }
    it.edit(draft, 1, 0, "B").unwrap();
    it.sync(draft).unwrap();
    assert_eq!(it.bytes(draft.rd), b"AB");
    assert_eq!(other.read_all(over).unwrap(), b"A");
    let first = history_of(&mut other, over);
    assert_eq!(it.tree(draft).nodes.last().unwrap().parent, first.head);
    server.hold.set(false);
    settle(&it, draft);
    assert_eq!(it.bytes(draft.rd), b"AB");
    assert_eq!(other.read_all(over).unwrap(), b"AB");
    let serial = serial_ab(&mut other);
    assert_eq!(history_of(&mut other, over), serial);
    assert_eq!(it.tree(draft), serial);
    assert_eq!(flush_status(&it, draft).error, "");
    assert!(!flush_status(&it, draft).uncertain);
}

fn serial_ab(client: &mut Client) -> history::Tree {
    serial_steps(client, &["A", "B"])
}

fn serial_steps(client: &mut Client, steps: &[&str]) -> history::Tree {
    let opener = client.resolve("/module/text/open").unwrap();
    let serial: Rd =
        decode(&client.call_by_name(opener, "new", vec![]).unwrap()).unwrap();
    let h = client.open(serial, Rights::READ.union(Rights::WRITE)).unwrap();
    let mut at = 0;
    for step in steps {
        let head = history::Call(client.tree(), h).tree().unwrap().head;
        text::Call(client.tree(), h)
            .replace_many(text::Many {
                expected: head,
                edits: vec![text::Edit { at, len: 0, text: (*step).into() }],
            })
            .unwrap();
        at += step.len() as u64;
    }
    history::Call(client.tree(), h).tree().unwrap()
}

#[test]
fn every_requested_flush_keeps_its_undo_boundary_behind_a_held_reply() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    let mut other = server.client();
    let _frame = it.host.wire().frame_scope();
    server.hold.set(true);
    it.edit(draft, 0, 0, "A").unwrap();
    it.sync(draft).unwrap();
    for _ in 0..8 {
        it.host.poll_owned();
    }
    it.edit(draft, 1, 0, "B").unwrap();
    it.sync(draft).unwrap();
    it.edit(draft, 2, 0, "C").unwrap();
    it.sync(draft).unwrap();
    server.hold.set(false);
    settle(&it, draft);
    assert_eq!(other.read_all(over).unwrap(), b"ABC");
    assert_eq!(
        history_of(&mut other, over),
        serial_steps(&mut other, &["A", "B", "C"])
    );
}

#[test]
fn queued_metadata_acknowledgements_advance_without_another_sync() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    let mut other = server.client();
    let _frame = it.host.wire().frame_scope();
    server.hold.set(true);
    for (at, key) in ["A", "B", "C"].into_iter().enumerate() {
        it.edit(draft, at as u64, 0, key).unwrap();
        it.sync(draft).unwrap();
    }
    let before = it.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap();
    server.hold.set(false);
    for _ in 0..128 {
        it.host.poll_owned();
    }
    assert!(!flush_status(&it, draft).pending);
    assert_eq!(it.bytes(draft.rd), b"ABC");
    let after = it.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap();
    assert_eq!(after, before, "acknowledgements changed visible bytes");
    assert_eq!(other.read_all(over).unwrap(), b"ABC");
    assert_eq!(
        history_of(&mut other, over),
        serial_steps(&mut other, &["A", "B", "C"])
    );
}

#[test]
fn a_full_fifo_keeps_overflow_typing_across_invalid_source_bytes() {
    overflow_raw_journey(32, false);
}

#[test]
fn a_large_raw_overflow_uses_ordered_bounded_history_steps() {
    overflow_raw_journey(70_000, false);
}

#[test]
fn a_cancelled_raw_step_reconciles_its_intermediate_state_before_the_next_step()
{
    overflow_raw_journey(70_000, true);
}

fn overflow_raw_journey(span: usize, cancel: bool) {
    let root = format!(
        "{}/../../tmp/tcx/08-t2/raw-{span}-{cancel}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::create_dir_all(&root).unwrap();
    let path = std::path::Path::new(&root).join("out");
    std::fs::write(&path, []).unwrap();
    let server = Server::holding(512 << 20);
    let fs = reovim_module_fs::boot(&root);
    server.kernel.load("fs", fs.module, fs.drivers).unwrap();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    let mut other = server.client();
    let mut initial = vec![b'.'; 256 * 1024];
    let from = 90_000;
    let mid = from + span / 2;
    initial[mid..mid + 2].copy_from_slice("é".as_bytes());
    let h = other.open(over, Rights::WRITE).unwrap();
    other.write(h, 0, initial.clone()).unwrap();
    other.close(h).unwrap();
    it.reload(draft).unwrap();
    let frame = it.host.wire().frame_scope();
    server.hold.set(true);
    for at in 0..current::BATCHES {
        it.edit(draft, (initial.len() + at) as u64, 0, "q").unwrap();
        it.sync(draft).unwrap();
    }
    let mut expected = initial.clone();
    expected.resize(initial.len() + current::BATCHES, b'q');
    for i in 0..1200 {
        let at = if i % 2 == 0 { from } else { from + span - 1 };
        it.edit(draft, at as u64, 1, "").unwrap();
        it.edit(draft, at as u64, 0, "x").unwrap();
        expected[at] = b'x';
    }
    // Half of a character: the last edit such a text can take.
    it.edit(draft, mid as u64 + 1, 1, "q").unwrap();
    expected[mid + 1] = b'q';
    assert_eq!(it.edit(draft, 0, 0, "x"), Err(Error::Denied));
    assert_eq!(it.bytes(draft.rd), expected);
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    assert!(flush_status(&it, draft).pending);
    server.hold.set(false);
    let mut cancellation = cancel;
    for _ in 0..64 * current::BATCHES {
        it.host.poll_owned();
        match it.sync(draft) {
            Ok(()) | Err(Error::NoSpace) => {}
            other => panic!("overflow flush: {other:?}"),
        }
        if cancellation && raw_sent(&server) {
            cancel_raw_step(&it, draft, &server);
            cancellation = false;
        }
        if !flush_status(&it, draft).pending {
            break;
        }
    }
    assert!(!cancellation);
    assert!(!flush_status(&it, draft).pending);
    assert_eq!(it.bytes(draft.rd), expected);
    let actual = other.read_all(over).unwrap();
    assert!(
        actual == expected,
        "first mismatch {:?}",
        actual.iter().zip(&expected).position(|(a, b)| a != b)
    );
    let status = flush_status(&it, draft);
    if span > 65_536 {
        assert_eq!(status.message, "large raw change saved in 2 steps");
        assert_ne!(status.notice, 0);
        assert_eq!(flush_status(&it, draft), status, "a read is passive");
    } else {
        assert_eq!(status.message, "");
    }
    drop(frame);
    let serial =
        serial_raw_overflow(&mut other, &initial, &expected, from, span);
    assert_eq!(history_of(&mut other, over), serial);
    assert_eq!(it.tree(draft), serial);
    let target = other.resolve("/module/fs/root/out").unwrap();
    it.save(draft, Some(target));
    let saved = std::fs::read(&path).unwrap();
    assert_eq!(saved, expected);
    assert_eq!(it.tree(draft).published, it.tree(draft).head);
    std::fs::remove_file(path).unwrap();
}

fn raw_sent(server: &Server) -> bool {
    server.owned.borrow().iter().any(|op| {
        matches!(op,
        Op::Call { api, method: 2, .. } if *api == bytes::hash())
    })
}

fn cancel_raw_step(it: &Drafts, draft: Draft, server: &Server) {
    server.entry.set(Entry::Committed);
    it.host.poll_owned();
    it.on(|ctx| draft::Call(ctx, draft.h).cancel()).unwrap();
    assert!(flush_status(it, draft).uncertain);
    for _ in 0..8 {
        it.host.poll_owned();
    }
    server.entry.set(Entry::Normal);
}

fn serial_raw_overflow(
    client: &mut Client,
    initial: &[u8],
    final_bytes: &[u8],
    from: usize,
    span: usize,
) -> history::Tree {
    let opener = client.resolve("/module/text/open").unwrap();
    let serial: Rd =
        decode(&client.call_by_name(opener, "new", vec![]).unwrap()).unwrap();
    let h = client.open(serial, Rights::READ.union(Rights::WRITE)).unwrap();
    client.write(h, 0, initial.to_vec()).unwrap();
    for i in 0..current::BATCHES {
        text::Call(client.tree(), h)
            .replace(text::Edit {
                at: (initial.len() + i) as u64,
                len: 0,
                text: "q".into(),
            })
            .unwrap();
    }
    let mut head = history::Call(client.tree(), h).tree().unwrap().head;
    for at in (0..span).step_by(65_536) {
        let end = span.min(at + 65_536);
        head = bytes::Call(client.tree(), h)
            .replace(bytes::Replace {
                expected: head,
                edits: vec![bytes::Edit {
                    at: (from + at) as u64,
                    len: (end - at) as u64,
                    bytes: final_bytes[from + at..from + end].to_vec(),
                }],
            })
            .unwrap();
    }
    history::Call(client.tree(), h).tree().unwrap()
}

mod eager;

#[test]
fn one_oversize_snapshot_proceeds_while_the_next_freeze_waits_and_saves() {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tmp/tcx/08-t2/oversize-fixture"
    );
    std::fs::create_dir_all(root).unwrap();
    let path = std::path::Path::new(root).join("large.bin");
    let initial = vec![b'.'; 65 * 1024 * 1024];
    std::fs::write(&path, &initial).unwrap();
    let server = Server::holding(512 << 20);
    let fs = reovim_module_fs::boot(root);
    server.kernel.load("fs", fs.module, fs.drivers).unwrap();
    let mut other = server.client();
    let source = other.resolve("/module/fs/root/large.bin").unwrap();
    // This oracle selects eager text; automatic large-FS byte admission has
    // its own Content tests and is not the retained-snapshot credit policy.
    let source = eager::at(&server, source);
    let it = Drafts::hosted(server.host());
    let draft = it.open(source);
    let frame = it.host.wire().frame_scope();
    server.hold.set(true);
    it.edit(draft, initial.len() as u64, 0, "A").unwrap();
    it.sync(draft).unwrap();
    it.edit(draft, initial.len() as u64 + 1, 0, "B").unwrap();
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    it.edit(draft, initial.len() as u64 + 2, 0, "C").unwrap();
    assert!(flush_status(&it, draft).pending);
    server.hold.set(false);
    for _ in 0..128 {
        it.host.poll_owned();
        assert!(matches!(it.sync(draft), Ok(()) | Err(Error::NoSpace)));
        if !flush_status(&it, draft).pending {
            break;
        }
    }
    assert!(!flush_status(&it, draft).pending);
    drop(frame);
    it.save(draft, None);
    let saved = std::fs::read(&path).unwrap();
    assert!(saved.starts_with(&initial));
    assert_eq!(&saved[initial.len()..], b"ABC");
    let tree = it.tree(draft);
    assert_eq!(tree.published, tree.head);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_large_local_many_is_composed_into_transport_sized_transactions() {
    let server = Server::holding(128 << 20);
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    let frame = it.host.wire().frame_scope();
    let edits = (0..17)
        .map(|i| text::Edit {
            at: i * (1 << 20),
            len: 0,
            text: "x".repeat(1 << 20),
        })
        .collect();
    it.on(|ctx| {
        text::Call(ctx, draft.h).replace_many(text::Many { expected: 0, edits })
    })
    .unwrap();
    it.sync(draft).unwrap();
    for _ in 0..1024 {
        it.host.poll_owned();
        if !flush_status(&it, draft).pending {
            break;
        }
    }
    assert!(!flush_status(&it, draft).pending);
    let mut other = server.client();
    let expected = vec![b'x'; 17 << 20];
    assert_eq!(other.read_all(over).unwrap(), expected);
    let ops = server.owned.borrow().clone();
    assert!(
        ops.iter()
            .all(|op| wire::encode(1, &Message::Request(op.clone())).len()
                <= 16 << 20)
    );
    drop(frame);
    let opener = other.resolve("/module/text/open").unwrap();
    let serial: Rd =
        decode(&other.call_by_name(opener, "new", vec![]).unwrap()).unwrap();
    let h = other.open(serial, Rights::READ.union(Rights::WRITE)).unwrap();
    let mut at = 0;
    for chunks in expected.chunks(65_536).collect::<Vec<_>>().chunks(255) {
        let head = history::Call(other.tree(), h).tree().unwrap().head;
        let edits = chunks
            .iter()
            .map(|chunk| {
                let edit = text::Edit {
                    at,
                    len: 0,
                    text: String::from_utf8(chunk.to_vec()).unwrap(),
                };
                at += chunk.len() as u64;
                edit
            })
            .collect();
        text::Call(other.tree(), h)
            .replace_many(text::Many { expected: head, edits })
            .unwrap();
    }
    assert_eq!(
        history_of(&mut other, over),
        history::Call(other.tree(), h).tree().unwrap()
    );
}

#[test]
fn a_local_history_ready_and_the_first_read_observe_the_same_snapshot() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    it.edit(draft, 0, 0, "before").unwrap();
    it.sync(draft).unwrap();
    let frame = it.host.wire().frame_scope();
    server.hold.set(true);
    it.edit(draft, 6, 0, " after").unwrap();
    it.sync(draft).unwrap();
    for _ in 0..8 {
        it.host.poll_owned();
    }
    let token = history_started(&it, draft, 2);
    for _ in 0..8 {
        it.host.poll_owned();
    }
    assert_eq!(it.bytes(draft.rd), b"before after");
    assert!(flush_status(&it, draft).pending);
    assert_eq!(it.calls().submit(Op::Ask { token }), Reply::Pending(token));
    assert_eq!(it.edit(draft, 0, 0, "queued"), Err(Error::Busy));
    server.hold.set(false);
    let receipt = history_finished(&it, token);
    assert_eq!(receipt, Reply::ok(Out::Bytes(encode(&()))));
    assert_eq!(it.bytes(draft.rd), b"before");
    assert!(!flush_status(&it, draft).pending);
    assert_eq!(
        it.calls().submit(Op::Ask { token }),
        Reply::err(Error::Invalid)
    );
    let redo = history_started(&it, draft, 3);
    assert_eq!(history_finished(&it, redo), Reply::ok(Out::Bytes(encode(&()))));
    assert_eq!(it.bytes(draft.rd), b"before after");
    drop(frame);
}

fn history_started(it: &Drafts, draft: Draft, method: u16) -> Token {
    let reply = it.calls().submit(Op::Call {
        h: draft.h,
        api: history::hash(),
        method,
        input: Vec::new(),
    });
    let Reply::Pending(token) = reply else {
        panic!("history did not defer: {reply:?}")
    };
    token
}

fn history_finished(it: &Drafts, token: Token) -> Reply<Out> {
    for _ in 0..512 {
        it.host.poll_owned();
        it.host.serve();
        let reply = it.calls().submit(Op::Ask { token });
        if !matches!(reply, Reply::Pending(_)) {
            return reply;
        }
    }
    panic!("History did not complete its finite schedule")
}

#[test]
fn a_closed_history_waiter_retires_and_a_new_reader_adopts_the_snapshot() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    it.edit(draft, 0, 0, "kept").unwrap();
    it.sync(draft).unwrap();
    let _frame = it.host.wire().frame_scope();
    let token = history_started(&it, draft, 2);
    ops::close(&it.calls(), draft.h).unwrap();
    assert_eq!(it.calls().submit(Op::Ask { token }), Reply::err(Error::Closed));
    for _ in 0..128 {
        it.host.poll_owned();
        it.host.serve();
    }
    let fresh = it.held(draft.rd);
    assert_eq!(it.bytes(fresh.rd), b"");
    let redo = history_started(&it, fresh, 3);
    assert_eq!(history_finished(&it, redo), Reply::ok(Out::Bytes(encode(&()))));
    assert_eq!(it.bytes(fresh.rd), b"kept");
}

#[test]
fn deferred_history_admission_does_not_refuse_a_later_local_edit() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let drafts: Vec<_> = (0..17).map(|_| it.scratch()).collect();
    let _frame = it.host.wire().frame_scope();
    server.hold.set(true);
    for draft in &drafts[..16] {
        history_started(&it, *draft, 2);
    }
    let last = drafts[16];
    let reply = it.calls().submit(Op::Call {
        h: last.h,
        api: history::hash(),
        method: 2,
        input: Vec::new(),
    });
    assert_eq!(reply, Reply::err(Error::Busy));
    assert!(!flush_status(&it, last).pending);
    it.edit(last, 0, 0, "still typing").unwrap();
    assert_eq!(it.bytes(last.rd), b"still typing");
}

#[test]
fn history_readback_rejects_a_peer_undo_redo_even_when_the_head_returns() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let original = "a".repeat(80_000);
    it.edit(draft, 0, 0, &original).unwrap();
    it.sync(draft).unwrap();
    let over = it.points(draft, "over");
    let mut other = server.client();
    let h = other.open(over, Rights::READ.union(Rights::WRITE)).unwrap();
    let _frame = it.host.wire().frame_scope();
    it.edit(draft, original.len() as u64, 0, "B").unwrap();
    it.sync(draft).unwrap();
    let token = history_started(&it, draft, 2);
    history_read(&it, &server, 0);
    let before = history::Call(other.tree(), h).tree().unwrap();
    history::Call(other.tree(), h).undo().unwrap();
    history_read(&it, &server, 65_536);
    history::Call(other.tree(), h).redo().unwrap();
    assert_eq!(history::Call(other.tree(), h).tree().unwrap(), before);
    assert_eq!(history_finished(&it, token), Reply::err(Error::Stale));
    let mut accepted = original.into_bytes();
    accepted.push(b'B');
    assert_eq!(it.bytes(draft.rd), accepted);
    assert_eq!(flush_status(&it, draft).error, "stale");
}

fn history_read(it: &Drafts, server: &Server, at: u64) {
    for _ in 0..512 {
        it.host.poll_owned();
        it.host.serve();
        let sent = server.owned.borrow().iter().any(
            |op| matches!(op, Op::Read { at: offset, .. } if *offset == at),
        );
        if sent {
            it.host.poll_owned();
            return;
        }
    }
    panic!("History did not reach the requested read offset")
}

#[test]
fn a_peer_collects_deferred_history_before_reading_the_client_mirror() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    it.edit(draft, 0, 0, "before").unwrap();
    it.sync(draft).unwrap();
    it.edit(draft, 6, 0, " after").unwrap();
    it.sync(draft).unwrap();
    let cid = it.host.wire().cid();
    let mut other = server.client();
    let _frame = it.host.wire().frame_scope();
    let mut remote = cid;
    for name in ["self", "dev", "buffers", "0"] {
        let found = peer_result(
            &it,
            &mut other,
            Op::Lookup { rd: remote, name: name.into() },
        );
        let Out::Rd(rd) = found else { panic!("lookup: {found:?}") };
        remote = rd;
    }
    let opened = peer_result(
        &it,
        &mut other,
        Op::Open { rd: remote, rights: Rights::READ.union(Rights::WRITE) },
    );
    let Out::Handle(h) = opened else { panic!("open: {opened:?}") };
    assert_eq!(
        peer_result(
            &it,
            &mut other,
            Op::Call { h, api: history::hash(), method: 2, input: Vec::new() }
        ),
        Out::Bytes(Vec::new())
    );
    assert_eq!(
        peer_result(&it, &mut other, Op::Read { h, at: 0, len: 64 }),
        Out::Bytes(b"before".to_vec())
    );
    assert_eq!(
        peer_result(
            &it,
            &mut other,
            Op::Call { h, api: history::hash(), method: 3, input: Vec::new() }
        ),
        Out::Bytes(Vec::new())
    );
    assert_eq!(
        peer_result(&it, &mut other, Op::Read { h, at: 0, len: 64 }),
        Out::Bytes(b"before after".to_vec())
    );
}

fn peer_result(it: &Drafts, peer: &mut Client, op: Op) -> Out {
    let id = peer.submit_owned(op).unwrap();
    for _ in 0..1024 {
        it.host.poll_owned();
        it.host.serve();
        let _ = it.calls().submit(Op::Since { cursor: u64::MAX });
        peer.poll_owned();
        if let Some(receipt) = peer.take_completion(id) {
            return receipt.result.unwrap();
        }
    }
    panic!("peer did not finish its finite schedule")
}

#[test]
fn cancelling_an_unsent_draft_batch_preserves_bytes_until_new_typing() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    let mut other = server.client();
    let _frame = it.host.wire().frame_scope();
    it.edit(draft, 0, 0, "A").unwrap();
    it.sync(draft).unwrap();
    it.on(|ctx| draft::Call(ctx, draft.h).cancel()).unwrap();
    it.host.poll_owned();
    it.sync(draft).unwrap();
    assert_eq!(it.bytes(draft.rd), b"A");
    assert_eq!(other.read_all(over).unwrap(), b"");
    assert_eq!(*server.owned.borrow(), Vec::<Op>::new());
    assert!(!flush_status(&it, draft).pending);
    assert_eq!(flush_status(&it, draft).error, "cancelled");
    it.edit(draft, 1, 0, "B").unwrap();
    settle(&it, draft);
    assert_eq!(other.read_all(over).unwrap(), b"AB");
    let serial = serial_ab(&mut other);
    assert_eq!(history_of(&mut other, over), serial);
}

#[test]
fn a_refused_owned_flush_keeps_accepted_bytes_and_retries_only_the_refusal() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    let mut other = server.client();
    let _frame = it.host.wire().frame_scope();
    server.refuses(Some((seen::hash(), 1)));
    it.edit(draft, 0, 0, "A").unwrap();
    it.sync(draft).unwrap();
    for _ in 0..8 {
        it.host.poll_owned();
    }
    assert_eq!(it.bytes(draft.rd), b"A");
    assert_eq!(other.read_all(over).unwrap(), b"");
    assert_eq!(flush_status(&it, draft).error, "denied");
    server.refuses(None);
    settle(&it, draft);
    assert_eq!(other.read_all(over).unwrap(), b"A");
    assert_eq!(it.tree(draft), history_of(&mut other, over));
}

#[test]
fn cancelled_delivery_stays_uncertain_until_history_and_readback_are_observed()
{
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    let mut other = server.client();
    let _frame = it.host.wire().frame_scope();
    server.entry.set(Entry::Committed);
    it.edit(draft, 0, 0, "A").unwrap();
    it.sync(draft).unwrap();
    for _ in 0..8 {
        it.host.poll_owned();
    }
    it.on(|ctx| draft::Call(ctx, draft.h).cancel()).unwrap();
    server.entry.set(Entry::Normal);
    wait_for_history(&it, &server);
    server.hold.set(true);
    for _ in 0..8 {
        it.host.poll_owned();
    }
    assert!(flush_status(&it, draft).uncertain);
    it.edit(draft, 1, 0, "B").unwrap();
    it.sync(draft).unwrap();
    assert_eq!(it.bytes(draft.rd), b"AB");
    assert_eq!(other.read_all(over).unwrap(), b"A");
    server.hold.set(false);
    settle(&it, draft);
    assert!(!flush_status(&it, draft).uncertain);
    assert_eq!(other.read_all(over).unwrap(), b"AB");
    let serial = serial_ab(&mut other);
    assert_eq!(history_of(&mut other, over), serial);
    assert_eq!(it.tree(draft), serial);
}

fn wait_for_history(it: &Drafts, server: &Server) {
    for _ in 0..128 {
        it.host.poll_owned();
        if server.owned.borrow().last().is_some_and(|op| {
            matches!(op,
            Op::Call { api, .. } if *api == history::hash())
        }) {
            return;
        }
    }
    panic!("cancelled observation did not request owner readback")
}

#[test]
fn cancelled_before_entry_keeps_local_bytes_and_resumes_only_after_new_typing()
{
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    let mut other = server.client();
    let _frame = it.host.wire().frame_scope();
    server.entry.set(Entry::Withdrawn);
    it.edit(draft, 0, 0, "A").unwrap();
    it.sync(draft).unwrap();
    for _ in 0..8 {
        it.host.poll_owned();
    }
    it.on(|ctx| draft::Call(ctx, draft.h).cancel()).unwrap();
    server.entry.set(Entry::Normal);
    settle(&it, draft);
    assert_eq!(it.bytes(draft.rd), b"A");
    assert_eq!(other.read_all(over).unwrap(), b"");
    assert_eq!(flush_status(&it, draft).error, "cancelled");
    assert!(!flush_status(&it, draft).uncertain);
    it.edit(draft, 1, 0, "B").unwrap();
    settle(&it, draft);
    assert_eq!(other.read_all(over).unwrap(), b"AB");
    let serial = serial_ab(&mut other);
    assert_eq!(history_of(&mut other, over), serial);
}

#[test]
fn a_draft_is_the_clients_own_copy_and_an_edit_of_it_is_no_message() {
    let rig = Rig::new("buffers-draft");
    rig.file("note", b"one\ntwo\n");
    let it = Drafts::over(&rig);
    let mut other = rig.client();
    let note = other.resolve("/module/fs/root/note").unwrap();

    // The draft is named by a count of its own, and names both the
    // Buffer it is over and the file that Buffer is over.
    let draft = it.open(note);
    assert_eq!(it.names(it.list), ["0"]);
    let at = ops::where_is(&it.calls(), draft.rd).unwrap();
    assert_eq!(at, "/self/dev/buffers/0");
    assert_eq!(it.names(draft.rd), ["over", "source"]);
    assert_eq!(it.points(draft, "source"), note);
    let over = it.points(draft, "over");

    // Three edits, and not one of them reaches the server.
    let sent = rig.sent();
    it.edit(draft, 3, 0, " and a half").unwrap();
    it.edit(draft, 0, 3, "ONE").unwrap();
    it.edit(draft, 0, 0, "first: ").unwrap();
    assert_eq!(rig.sent(), sent, "an edit of a draft is no wire message");
    assert_eq!(it.bytes(draft.rd), b"first: ONE and a half\ntwo\n");
    assert_eq!(other.read_all(over).unwrap(), b"one\ntwo\n", "as it was");

    // A write of the cell is the same edit by the other road: the
    // draft from there becomes those bytes and ends there.
    ops::put(&it.calls(), draft.rd, b"all of it\n".to_vec()).unwrap();
    assert_eq!(it.bytes(draft.rd), b"all of it\n");

    // A second open of the same source is that draft, so a region
    // shown twice costs one Buffer; a closed one takes what it held
    // with it and the count does not go back.
    assert_eq!(it.open(note).rd, draft.rd);
    assert_eq!(it.names(it.list), ["0"]);
    it.close(draft).unwrap();
    assert_eq!(it.names(it.list), [] as [String; 0]);
    it.open(note);
    assert_eq!(it.names(it.list), ["1"]);
}

#[test]
fn one_sync_is_one_call_and_one_revision_holding_every_edit() {
    let rig = Rig::new("buffers-sync");
    rig.file("note", b"one\ntwo\n");
    let it = Drafts::over(&rig);
    let mut other = rig.client();
    let note = other.resolve("/module/fs/root/note").unwrap();
    let draft = it.open(note);
    let over = it.points(draft, "over");

    for at in [0, 1, 2] {
        it.edit(draft, at, 0, "x").unwrap();
    }
    let sent = rig.sent();
    it.sync(draft).unwrap();
    assert_eq!(rig.sent() - sent, 1, "one call, whatever the session typed");
    assert_eq!(other.read_all(over).unwrap(), b"xxxone\ntwo\n");

    // One state for the three, which is one undo step for the person.
    let server = history_of(&mut other, over);
    assert_eq!(server.nodes.len(), 2, "the open, and the three edits");
    assert_eq!(server.head, 2);

    // And nothing pending is nothing at all.
    let sent = rig.sent();
    it.sync(draft).unwrap();
    assert_eq!(rig.sent(), sent, "no message for a flush with nothing in it");
}

#[test]
fn a_flush_that_found_the_head_moved_is_refused_and_keeps_the_edits() {
    let rig = Rig::new("buffers-stale");
    rig.file("note", b"one\ntwo\n");
    let it = Drafts::over(&rig);
    let mut other = rig.client();
    let note = other.resolve("/module/fs/root/note").unwrap();
    let draft = it.open(note);
    let over = it.points(draft, "over");

    // The draft's own edit, pending; another Client's run lands first
    // and moves the head it would be taken against.
    it.edit(draft, 4, 0, "TWO\n").unwrap();
    let pending = it.tree(draft);
    let insert = text::Edit { at: 0, len: 0, text: String::from("zero\n") };
    other.call_by_name(over, "replace", encode(&insert)).unwrap();
    assert_eq!(it.synced(draft), Err(Error::Stale));
    assert_eq!(it.reserve(draft, 2), Ok(()), "a later edit has room here");

    // The server holds only the other's run.
    let held = b"zero\none\ntwo\n";
    assert_eq!(other.read_all(over).unwrap(), held);
    let server = history_of(&mut other, over);
    assert_eq!(server.nodes.len(), 2, "the open, and the other's run");

    // The draft keeps its own bytes and what it was still predicting:
    // nothing the person typed is lost, and none of it landed either.
    assert_eq!(it.bytes(draft.rd), b"one\nTWO\ntwo\n");
    assert_eq!(it.tree(draft), pending, "still predicting the same node");

    // A later edit stays beside the first, and nothing asks the server.
    let sent = rig.sent();
    it.edit(draft, 0, 0, "x").unwrap();
    assert_eq!(it.bytes(draft.rd), b"xone\nTWO\ntwo\n");
    assert_eq!(it.synced(draft), Err(Error::Stale));
    assert_eq!(it.walk(draft, true), Err(Error::Stale));
    let saved = it.on(|ctx| publish::Call(ctx, draft.h).save());
    assert_eq!(saved, Err(Error::Stale));
    assert_eq!(rig.sent(), sent, "none of it reached the server");

    // `reload` takes the server's head, and an edit and a flush land
    // again from there.
    it.reload(draft).unwrap();
    assert_eq!(it.bytes(draft.rd), held);
    assert_eq!(it.tree(draft).head, server.head);
    it.edit(draft, 0, 0, "y").unwrap();
    it.sync(draft).unwrap();
    assert_eq!(other.read_all(over).unwrap(), b"yzero\none\ntwo\n");
}

#[test]
fn a_reload_drops_what_was_pending_and_takes_the_head() {
    let rig = Rig::new("buffers-reload");
    rig.file("note", b"one\ntwo\n");
    let it = Drafts::over(&rig);
    let mut other = rig.client();
    let note = other.resolve("/module/fs/root/note").unwrap();
    let draft = it.open(note);
    let over = it.points(draft, "over");

    // The pending edit is taken against bytes the server no longer
    // has, the other Client having written the whole file over.
    it.edit(draft, 4, 4, "TWO\n").unwrap();
    other.write_all(over, b"x\n".to_vec()).unwrap();
    assert_eq!(it.synced(draft), Err(Error::Stale));

    // `reload` drops what was pending and takes the server's head:
    // two nodes there, and the draft's own head equal to it.
    it.reload(draft).unwrap();
    assert_eq!(it.bytes(draft.rd), b"x\n");
    let server = history_of(&mut other, over);
    assert_eq!(server.nodes.len(), 2, "the open, and the other's write");
    assert_eq!(it.tree(draft).head, server.head);
}

#[test]
fn a_stale_draft_closes_and_says_what_did_not_go_down() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let mut other = server.client();
    let draft = it.scratch();
    let over = it.points(draft, "over");

    // The draft's own edit, pending; another Client's run lands first.
    it.edit(draft, 0, 0, "typed\n").unwrap();
    let append = text::Edit { at: 0, len: 0, text: String::from("theirs\n") };
    other.call_by_name(over, "replace", encode(&append)).unwrap();
    assert_eq!(it.synced(draft), Err(Error::Stale));

    // The close still closes: what did not go down is said, not
    // dropped silently, and the draft is out of the tree either way.
    assert_eq!(it.close(draft), Err(Error::Stale));
    assert_eq!(it.names(it.list), [] as [String; 0]);
    assert_eq!(handles_on(&mut other, over), 0);
    assert_eq!(other.read_all(over).unwrap(), b"theirs\n", "the other's alone");
}

#[test]
fn the_edit_past_the_budget_flushes_the_ones_before_it() {
    let rig = Rig::new("buffers-budget");
    rig.file("note", b"\n");
    let it = Drafts::over(&rig);
    let mut other = rig.client();
    let note = other.resolve("/module/fs/root/note").unwrap();
    let draft = it.open(note);
    let over = it.points(draft, "over");

    // The cap of `text::Many` is what one call carries, so the 257th
    // edit sends the ones before it and starts the next revision.
    let sent = rig.sent();
    for _ in 0..256 {
        it.edit(draft, 0, 0, "x").unwrap();
    }
    assert_eq!(rig.sent(), sent, "no message for any of the 256");
    it.edit(draft, 0, 0, "y").unwrap();
    assert_eq!(rig.sent() - sent, 1, "the 257th flushed the rest");
    assert_eq!(other.read_all(over).unwrap().len(), 257, "the 256 and the \n");

    // A session longer than the budget is two states, and nothing else
    // flushes without being asked.
    it.sync(draft).unwrap();
    assert_eq!(history_of(&mut other, over).nodes.len(), 3);
}

#[test]
fn a_draft_with_edits_pending_reports_the_node_the_flush_will_make() {
    let rig = Rig::new("buffers-tree");
    rig.file("note", b"one\n");
    let it = Drafts::over(&rig);
    let mut other = rig.client();
    let note = other.resolve("/module/fs/root/note").unwrap();
    let draft = it.open(note);
    let over = it.points(draft, "over");

    let opened = it.tree(draft);
    assert_eq!((opened.head, opened.published), (1, 1), "as it was opened");
    let sent = rig.sent();
    it.edit(draft, 0, 0, "x").unwrap();
    let pending = it.tree(draft);
    assert_eq!(rig.sent(), sent, "the tree is answered here");
    assert_ne!(pending.head, pending.published, "which draws the [+]");
    let made =
        history::Node { id: 2, parent: 1, label: String::from("replace") };
    assert_eq!(pending.nodes, [opened.nodes[0].clone(), made]);

    // The flush makes that node, numbered as the draft said it would.
    it.sync(draft).unwrap();
    assert_eq!(it.tree(draft), pending);
    assert_eq!(history_of(&mut other, over).nodes, pending.nodes);

    // What walks a history by revision is an undo tree over the server
    // Buffer, which a caller reaches through `over`.
    let goto = it.on(|ctx| history::Call(ctx, draft.h).goto(1));
    assert_eq!(goto, Err(Error::Unsupported));
}

#[test]
fn undo_and_redo_walk_the_servers_history_and_the_draft_follows() {
    let rig = Rig::new("buffers-walk");
    rig.file("note", b"one\ntwo\n");
    let it = Drafts::over(&rig);
    let mut other = rig.client();
    let note = other.resolve("/module/fs/root/note").unwrap();
    let draft = it.open(note);

    // The pending edit goes down first, so there is a state to undo.
    it.edit(draft, 0, 0, "first\n").unwrap();
    it.walk(draft, true).unwrap();
    assert_eq!(it.bytes(draft.rd), b"one\ntwo\n");
    assert_eq!(it.tree(draft).head, 1);
    it.walk(draft, false).unwrap();
    assert_eq!(it.bytes(draft.rd), b"first\none\ntwo\n");
    assert_eq!(it.tree(draft).head, 2);

    // The end of the history is the server's answer, as a caller of a
    // Buffer already reads it.
    it.walk(draft, true).unwrap();
    assert_eq!(it.walk(draft, true), Err(Error::Invalid));

    // A state is numbered by how many the server holds, so the node an
    // edit after an undo predicts is one past the last and not one
    // past head: the revision a status row shows is read off it.
    it.edit(draft, 0, 0, "x").unwrap();
    assert_eq!(it.tree(draft).head, 3, "the branch the flush will make");
    it.sync(draft).unwrap();
    let over = it.points(draft, "over");
    assert_eq!(history_of(&mut other, over).head, 3, "as the server made it");
}

#[test]
fn a_draft_the_server_would_not_answer_for_leaves_no_handle_open() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let mut other = server.client();

    // The Buffer is made and opened, and the history the flush counts
    // from is refused: the draft cannot be made of what came back.
    server.refuses(Some((history::hash(), 0)));
    assert_eq!(it.scratching(), Err(Error::Denied));
    assert_eq!(it.names(it.list), [] as [String; 0]);

    // The Buffer stands, and nothing holds it: a draft that was not
    // made keeps no handle on one.
    let buffer = other.resolve("/module/text/new1").unwrap();
    assert_eq!(handles_on(&mut other, buffer), 0, "the handle it opened");

    // The next draft is made, holds it, and hands it back at the close.
    server.refuses(None);
    let draft = it.scratch();
    let over = it.points(draft, "over");
    assert_eq!(handles_on(&mut other, over), 2, "one ends with the link");
    it.close(draft).unwrap();
    assert_eq!(handles_on(&mut other, over), 0);
}

#[test]
fn a_close_sends_what_is_pending_and_frees_the_draft_either_way() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let mut other = server.client();

    // A close is the end of the draft and not of what was typed into
    // it: what is pending goes down before the Buffer is let go.
    let draft = it.scratch();
    let over = it.points(draft, "over");
    it.edit(draft, 0, 0, "typed\n").unwrap();
    assert_eq!(it.close(draft), Ok(()));
    assert_eq!(other.read_all(over).unwrap(), b"typed\n", "not dropped");

    // A flush the server refuses is what the caller is told, and every
    // step of the close ran anyway: the draft is out of the tree and
    // the handle it held is closed.
    let next = it.scratch();
    let over = it.points(next, "over");
    it.edit(next, 0, 0, "lost\n").unwrap();
    server.refuses(Some((seen::hash(), 1)));
    assert_eq!(it.close(next), Err(Error::Denied));
    server.refuses(None);
    assert_eq!(it.names(it.list), [] as [String; 0], "out of the tree");
    assert_eq!(handles_on(&mut other, over), 0, "and not held");
    assert_eq!(other.read_all(over).unwrap(), b"", "the flush was refused");
}

#[test]
fn a_sync_the_server_refuses_keeps_the_draft_and_the_edits_pending() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let mut other = server.client();
    let draft = it.scratch();
    let over = it.points(draft, "over");

    // A refusal that is no `Stale` moves nothing: the draft holds what
    // was typed, and the revision it reports is still the one the
    // flush will make.
    it.edit(draft, 0, 0, "one\n").unwrap();
    let pending = it.tree(draft);
    server.refuses(Some((seen::hash(), 1)));
    assert_eq!(it.synced(draft), Err(Error::Denied));
    assert_eq!(it.bytes(draft.rd), b"one\n", "as the person typed it");
    assert_eq!(it.tree(draft), pending, "and still unpublished");
    assert_eq!(other.read_all(over).unwrap(), b"", "nothing landed");

    // The next key works, on top of what is still pending, and the
    // flush that is not refused sends every one of them as one state.
    it.edit(draft, 0, 0, "two\n").unwrap();
    assert_eq!(it.bytes(draft.rd), b"two\none\n");
    server.refuses(None);
    it.sync(draft).unwrap();
    assert_eq!(other.read_all(over).unwrap(), b"two\none\n");
    assert_eq!(history_of(&mut other, over).nodes.len(), 2, "one state");
}

#[test]
fn save_writes_the_file_and_save_as_gives_a_draft_over_nothing_one() {
    let rig = Rig::new("buffers-publish");
    rig.file("note", b"one\n");
    rig.file("other", b"");
    let it = Drafts::over(&rig);
    let mut other = rig.client();
    let note = other.resolve("/module/fs/root/note").unwrap();
    let target = other.resolve("/module/fs/root/other").unwrap();

    let draft = it.open(note);
    it.edit(draft, 0, 0, "first\n").unwrap();
    it.save(draft, None);
    assert_eq!(rig.disk("note"), b"first\none\n", "what is pending too");
    let tree = it.tree(draft);
    assert_eq!(tree.head, tree.published, "nothing left to write");

    // A draft over nothing has no source until a `save_as` gives the
    // Buffer under it one, and then it is that file's.
    let scratch = it.scratch();
    assert_eq!(it.names(scratch.rd), ["over", "owner"]);
    it.edit(scratch, 0, 0, "made\n").unwrap();
    it.save(scratch, Some(target));
    assert_eq!(rig.disk("other"), b"made\n");
    assert_eq!(it.names(scratch.rd), ["over", "source"]);
    assert_eq!(it.points(scratch, "source"), target);
    let tree = it.tree(scratch);
    assert_eq!(tree.head, tree.published, "it goes on as that file's");
}

#[test]
fn capacity_checkpoints_keep_an_insert_pair_in_one_revision() {
    let rig = Rig::new("buffers-reserve");
    rig.file("note", b"");
    let it = Drafts::over(&rig);
    let mut other = rig.client();
    let note = other.resolve("/module/fs/root/note").unwrap();
    let draft = it.open(note);
    let over = it.points(draft, "over");
    assert_eq!(it.reserve(draft, 0), Err(Error::Invalid));
    assert_eq!(it.reserve(draft, 257), Err(Error::Invalid));
    for at in 0..255 {
        it.edit(draft, at, 0, "x").unwrap();
    }
    it.reserve(draft, 1).unwrap();
    assert_eq!(other.read_all(over).unwrap(), b"");
    it.reserve(draft, 2).unwrap();
    let prefix = "x".repeat(255);
    assert_eq!(other.read_all(over).unwrap(), prefix.as_bytes());
    it.edit(draft, 255, 0, "(").unwrap();
    it.edit(draft, 256, 0, ")").unwrap();
    it.sync(draft).unwrap();
    assert_eq!(other.read_all(over).unwrap(), format!("{prefix}()").as_bytes());
    it.walk(draft, true).unwrap();
    assert_eq!(it.bytes(draft.rd), prefix.as_bytes());
}

#[test]
fn refused_capacity_checkpoints_preserve_accepted_text() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    for at in 0..255 {
        it.edit(draft, at, 0, "x").unwrap();
    }
    server.refuses(Some((seen::hash(), 1)));
    assert_eq!(it.reserve(draft, 2), Err(Error::Denied));
    assert_eq!(it.bytes(draft.rd), "x".repeat(255).as_bytes());
    server.refuses(None);
    it.reserve(draft, 2).unwrap();
    it.edit(draft, 255, 0, "()").unwrap();
    it.sync(draft).unwrap();
    assert!(it.bytes(draft.rd).ends_with(b"()"));
}

#[test]
fn content_generation_tracks_visible_edits_independently_of_history() {
    let rig = Rig::new("buffers-generation");
    let drafts = Drafts::over(&rig);
    let draft = drafts.scratch();
    let generation =
        || drafts.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap();
    let opened = generation();
    drafts.edit(draft, 0, 0, "one").unwrap();
    let first = generation();
    let history = drafts.tree(draft).head;
    drafts.edit(draft, 3, 0, " two").unwrap();
    let second = generation();
    assert!(opened < first && first < second);
    assert_eq!(drafts.tree(draft).head, history);
    drafts.edit(draft, 0, 3, "one").unwrap();
    assert_eq!(generation(), second, "unchanged content keeps its identity");
    assert_eq!(drafts.edit(draft, 99, 0, "bad"), Err(Error::Invalid));
    assert_eq!(generation(), second);
    drafts.sync(draft).unwrap();
    assert_eq!(generation(), second);
    drafts.walk(draft, true).unwrap();
    let undone = generation();
    assert!(undone > second);
    drafts.walk(draft, false).unwrap();
    assert!(generation() > undone);
    drafts.edit(draft, 0, 0, "pending ").unwrap();
    let pending = generation();
    drafts.reload(draft).unwrap();
    assert!(generation() > pending);
}

mod refresh;
fn pending_edit(
    drafts: &Drafts,
    draft: Draft,
    generation: u64,
    at: u64,
    len: u64,
    value: &str,
) -> Result<(), Error> {
    drafts.on(|ctx| {
        draft::Call(ctx, draft.h).replace_pending(draft::PendingEdit {
            expected_generation: generation,
            at,
            len,
            text: value.into(),
        })
    })
}

#[test]
fn late_suffix_and_long_scalar_run_share_the_pending_insertion() {
    let rig = Rig::new("buffers-pending-pair");
    let it = Drafts::over(&rig);
    let draft = it.scratch();
    for at in 0..255 {
        it.edit(draft, at, 0, "x").unwrap();
    }
    it.reserve(draft, 2).unwrap();
    it.edit(draft, 255, 0, "(").unwrap();
    for index in 0..300 {
        let generation =
            it.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap();
        pending_edit(&it, draft, generation, 256 + index * 2, 0, "é").unwrap();
    }
    let generation =
        it.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap();
    pending_edit(&it, draft, generation, 856, 0, ")").unwrap();
    let inserted = format!("{}({})", "x".repeat(255), "é".repeat(300));
    assert_eq!(it.bytes(draft.rd), inserted.as_bytes());
    it.sync(draft).unwrap();
    it.walk(draft, true).unwrap();
    assert_eq!(it.bytes(draft.rd), "x".repeat(255).as_bytes());
    it.walk(draft, false).unwrap();
    assert_eq!(it.bytes(draft.rd), inserted.as_bytes());
}

#[test]
fn refused_pending_edits_preserve_generation_content_and_undo() {
    let rig = Rig::new("buffers-pending-fence");
    let it = Drafts::over(&rig);
    let draft = it.scratch();
    it.edit(draft, 0, 0, "(é").unwrap();
    let generation =
        it.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap();
    assert_eq!(
        pending_edit(&it, draft, generation - 1, 3, 0, ")"),
        Err(Error::Stale)
    );
    assert_eq!(
        pending_edit(&it, draft, generation, 2, 0, ")"),
        Err(Error::Invalid)
    );
    assert_eq!(
        pending_edit(&it, draft, generation, 99, 0, ")"),
        Err(Error::Invalid)
    );
    assert_eq!(it.bytes(draft.rd), "(é".as_bytes());
    assert_eq!(
        it.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap(),
        generation
    );
    pending_edit(&it, draft, generation, 3, 0, ")").unwrap();
    it.sync(draft).unwrap();
    it.walk(draft, true).unwrap();
    assert_eq!(it.bytes(draft.rd), b"");
}

#[test]
fn pending_edit_outside_the_last_insertion_uses_normal_edit_semantics() {
    let rig = Rig::new("buffers-pending-outside");
    let it = Drafts::over(&rig);
    let draft = it.scratch();
    it.edit(draft, 0, 0, "base").unwrap();
    it.sync(draft).unwrap();
    it.edit(draft, 4, 0, "tail").unwrap();
    let generation =
        it.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap();
    pending_edit(&it, draft, generation, 0, 4, "head").unwrap();
    assert_eq!(it.bytes(draft.rd), b"headtail");
    it.sync(draft).unwrap();
    it.walk(draft, true).unwrap();
    assert_eq!(it.bytes(draft.rd), b"base");
}

#[test]
fn pending_composition_refuses_oversized_text_before_changing_the_draft() {
    let rig = Rig::new("buffers-pending-limit");
    let it = Drafts::over(&rig);
    let draft = it.scratch();
    let source = "x".repeat(1 << 20);
    it.edit(draft, 0, 0, &source).unwrap();
    let generation =
        it.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap();
    assert_eq!(
        pending_edit(&it, draft, generation, 1 << 20, 0, ")"),
        Err(Error::NoSpace)
    );
    assert_eq!(it.bytes(draft.rd), source.as_bytes());
    it.sync(draft).unwrap();
    it.walk(draft, true).unwrap();
    assert_eq!(it.bytes(draft.rd), b"");
}

#[test]
fn a_framed_save_captures_frozen_b_before_later_c_flushes() {
    let rig = Rig::new("buffers-owned-save");
    rig.file("note", b"A");
    let it = Drafts::over(&rig);
    let mut oracle = rig.client();
    let note = oracle.resolve("/module/fs/root/note").unwrap();
    let draft = it.open(note);
    let _frame = it.host.wire().frame_scope();
    rig.hold_flush(true);
    it.edit(draft, 1, 0, "B").unwrap();
    it.sync(draft).unwrap();
    for _ in 0..8 {
        it.host.poll_owned();
    }
    let first = save_started(&it, draft);
    let waiting = save_status(&it, first);
    assert!(!waiting.done);
    assert_eq!(waiting.revision, 0, "capture is not proved yet");
    it.edit(draft, 2, 0, "C").unwrap();
    it.sync(draft).unwrap();
    rig.hold_flush(false);
    let first_status = save_finished(&it, first);
    assert!(first_status.error.is_empty(), "{first_status:?}");
    assert_eq!(rig.disk("note"), b"AB");
    assert_eq!(it.bytes(draft.rd), b"ABC");
    let tree = it.tree(draft);
    assert_ne!(tree.head, tree.published, "C is still unsaved");
    assert_eq!(tree.published, first_status.revision);
    ops::close(&it.calls(), first).unwrap();
    let second = save_started(&it, draft);
    let second_status = save_finished(&it, second);
    assert!(second_status.error.is_empty(), "{second_status:?}");
    assert_eq!(rig.disk("note"), b"ABC");
    let tree = it.tree(draft);
    assert_eq!(tree.head, tree.published);
    assert_eq!(tree.published, second_status.revision);
    ops::close(&it.calls(), second).unwrap();
}

fn save_started(it: &Drafts, draft: Draft) -> Handle {
    let job = it.on(|ctx| publish::Call(ctx, draft.h).start_save(0)).unwrap();
    it.calls().open(job, Rights::READ).unwrap()
}

#[test]
fn a_framed_scratch_save_as_adopts_its_source_and_syntax_metadata() {
    framed_save_as(true);
}

#[test]
fn a_framed_scratch_save_as_without_syntax_still_adopts_its_source() {
    framed_save_as(false);
}

fn framed_save_as(syntax: bool) {
    let name = format!("buffers-owned-save-as-{syntax}");
    let rig = Rig::new(&name);
    rig.file("new.rs", b"");
    if syntax {
        rig.load("syntax", reovim_rig::syntax::boot()).unwrap();
    }
    let it = Drafts::over(&rig);
    let draft = it.scratch();
    let mut oracle = rig.client();
    let target = oracle.resolve("/module/fs/root/new.rs").unwrap();
    let _frame = it.host.wire().frame_scope();
    it.edit(draft, 0, 0, "alpha").unwrap();
    let request = publish::SaveAs { expected: 0, target, guarded: true };
    let job = it
        .on(|ctx| publish::Call(ctx, draft.h).start_save_as(request))
        .unwrap();
    let h = it.calls().open(job, Rights::READ).unwrap();
    let status = save_finished(&it, h);
    assert!(status.error.is_empty(), "{status:?}");
    assert_eq!(rig.disk("new.rs"), b"alpha");
    assert_eq!(it.points(draft, "source"), target);
    assert_eq!(ops::lookup(&it.calls(), draft.rd, "syntax").is_ok(), syntax);
    assert_eq!(ops::lookup(&it.calls(), draft.rd, "tokens").is_ok(), syntax);
    assert!(ops::lookup(&it.calls(), draft.rd, "owner").is_err());
    assert_eq!(it.tree(draft).published, status.revision);
    ops::close(&it.calls(), h).unwrap();
}

fn save_status(it: &Drafts, h: Handle) -> publish::Status {
    decode(&ops::read(&it.calls(), h, 0, SAVE_STATUS_BYTES).unwrap()).unwrap()
}

fn save_finished(it: &Drafts, h: Handle) -> publish::Status {
    let deadline = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    loop {
        it.host.poll_owned();
        it.host.serve();
        let status = save_status(it, h);
        if status.done {
            return status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "save did not finish: {status:?}"
        );
        std::thread::yield_now();
    }
}
