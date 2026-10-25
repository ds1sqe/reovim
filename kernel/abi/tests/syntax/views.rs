use std::cell::{Cell, RefCell};
use std::rc::Rc;

use reovim_kernel_interface::{Calls, Driver, DriverId, Flags, Kind, Module};
use reovim_module_text::{history, text};

use super::{Error, Handle, Op, Out, Rd, Reply, Rig, Rights};
use super::{decode, encode, syntax, view};

#[path = "incremental.rs"]
mod incremental;

fn opened(rig: &Rig, endpoint: Rd, source: Rd) -> Result<Rd, Error> {
    let h = rig.open(endpoint, Rights::WRITE);
    let args = syntax::Open { source, language: "rust".into() };
    let result = rig.call(h, syntax::hash(), 0, encode(&args));
    rig.close(h);
    result.map(|bytes| decode(&bytes).unwrap())
}

fn view_handle(rig: &Rig, endpoint: Rd, source: Rd) -> Handle {
    rig.open(
        opened(rig, endpoint, source).unwrap(),
        Rights::READ | Rights::WRITE,
    )
}

fn nodes(rig: &Rig, h: Handle, at: u64) -> Result<view::Nodes, Error> {
    rig.exact(h, 1, &encode(&at)).map(|bytes| {
        let mut answer: view::Nodes = decode(&bytes).unwrap();
        for n in &mut answer.items {
            n.missing = false;
            n.children.clear();
            n.before = view::Expected { available: false, symbols: Vec::new() };
            n.after = view::Expected { available: false, symbols: Vec::new() };
        }
        answer
    })
}

fn edit(
    rig: &Rig,
    h: Handle,
    base: u64,
    at: u64,
    len: u64,
    text: &str,
) -> Result<u64, Error> {
    let edit = view::Edit { base, at, len, text: text.into() };
    rig.call(h, view::hash(), 2, encode(&edit))
        .map(|bytes| decode(&bytes).unwrap())
}

fn replace(rig: &Rig, source: Rd, old: &str, new: &str) {
    let h = rig.open(source, Rights::WRITE);
    let edit = text::Edit { at: 0, len: old.len() as u64, text: new.into() };
    rig.call(h, text::hash(), 0, encode(&edit)).unwrap();
    rig.close(h);
}

fn bytes(rig: &Rig, source: Rd) -> Vec<u8> {
    let h = rig.open(source, Rights::READ);
    let Out::Bytes(bytes) =
        rig.submit(Op::Read { h, at: 0, len: 65536 }).unwrap()
    else {
        panic!("source bytes")
    };
    rig.close(h);
    bytes
}

fn revision(rig: &Rig, source: Rd) -> history::Tree {
    let h = rig.open(source, Rights::READ);
    let tree = rig.call(h, history::hash(), 0, vec![]).unwrap();
    rig.close(h);
    decode(&tree).unwrap()
}

pub fn journeys(rig: &Rig, endpoint: Rd, source: Rd) {
    overlays_acknowledge_and_divergence_is_sticky(rig, endpoint, source);
    refresh_precedes_edits_and_errors_preserve_text(rig, endpoint, source);
    node_ancestry_unicode_eof_errors_and_depth(rig, endpoint, source);
    source_lifecycle_and_failed_snapshots(rig, endpoint);
    incremental::journeys(rig, endpoint, source);
}

fn overlays_acknowledge_and_divergence_is_sticky(
    rig: &Rig,
    endpoint: Rd,
    source: Rd,
) {
    let original = "fn one() {}\n";
    let draft = "fn alpha() {}\n";
    replace(rig, source, "", original);
    let initial = revision(rig, source);
    let a = view_handle(rig, endpoint, source);
    let b = view_handle(rig, endpoint, source);
    assert_eq!(nodes(rig, a, 3).unwrap().generation, 1);
    assert_eq!(edit(rig, a, 1, 3, 3, "alpha"), Ok(2));
    let live = nodes(rig, a, 3).unwrap();
    assert_eq!(live.items[0], node(3, 5, "identifier"));
    assert_eq!(nodes(rig, b, 3).unwrap().items[0], node(3, 3, "identifier"));
    assert_eq!(edit(rig, b, 1, 3, 3, "beta"), Ok(2));
    assert_eq!(nodes(rig, a, 3).unwrap(), live);
    assert_eq!(bytes(rig, source), original.as_bytes());
    assert_eq!(revision(rig, source), initial);
    replace(rig, source, original, draft);
    assert_eq!(nodes(rig, a, 3).unwrap(), live);
    let synced = revision(rig, source);
    let parent = synced.nodes.iter().find(|n| n.id == synced.head).unwrap();
    assert_eq!(parent.parent, initial.head);
    assert_eq!(nodes(rig, b, 3), Err(Error::Stale));
    // A later draft edit follows the acknowledged source generation.
    assert_eq!(edit(rig, a, 2, 8, 0, "x"), Ok(3));
    assert_eq!(nodes(rig, a, 3).unwrap().items[0], node(3, 6, "identifier"));
    replace(rig, source, draft, original);
    assert_eq!(nodes(rig, a, 3), Err(Error::Stale));
    assert_eq!(nodes(rig, b, 3), Err(Error::Stale));
    replace(rig, source, original, "fn beta() {}\n");
    assert_eq!(nodes(rig, b, 3), Err(Error::Stale));
    assert_eq!(edit(rig, b, 2, 0, 0, ""), Err(Error::Stale));
    let reopened = view_handle(rig, endpoint, source);
    assert_eq!(
        nodes(rig, reopened, 3).unwrap().items[0],
        node(3, 4, "identifier")
    );
    rig.close(reopened);
    rig.close(a);
    rig.close(b);
    replace(rig, source, "fn beta() {}\n", "");
}

fn refresh_precedes_edits_and_errors_preserve_text(
    rig: &Rig,
    endpoint: Rd,
    source: Rd,
) {
    let original = "fn café() {}";
    replace(rig, source, "", original);
    let h = view_handle(rig, endpoint, source);
    let before = nodes(rig, h, 3).unwrap();
    for (at, len) in [(7, 0), (6, 1), (100, 0), (0, 100), (u64::MAX, 2)] {
        assert_eq!(edit(rig, h, 1, at, len, "x"), Err(Error::Invalid));
        assert_eq!(nodes(rig, h, 3).unwrap(), before);
    }
    assert_eq!(edit(rig, h, 0, 0, 0, ""), Err(Error::Stale));
    assert_eq!(edit(rig, h, 1, 3, 5, "café"), Ok(1));
    assert_eq!(edit(rig, h, 1, 0, 0, ""), Ok(1));
    assert_eq!(edit(rig, h, 1, 0, 0, &"x".repeat(65537)), Err(Error::Invalid));
    let mut malformed =
        encode(&view::Edit { base: 1, at: 0, len: 0, text: "x".into() });
    *malformed.last_mut().unwrap() = 0xff;
    assert_eq!(rig.call(h, view::hash(), 2, malformed), Err(Error::Invalid));
    assert_eq!(nodes(rig, h, 3).unwrap(), before);
    replace(rig, source, original, "fn next() {}");
    assert_eq!(edit(rig, h, 1, 0, 0, "x"), Err(Error::Stale));
    assert_eq!(nodes(rig, h, 3).unwrap().generation, 2);
    assert_eq!(edit(rig, h, 2, 3, 4, "last"), Ok(3));
    assert_eq!(edit(rig, h, 3, 3, 4, "next"), Ok(4));
    // Returning to the baseline drops the overlay, so source updates adopt.
    replace(rig, source, "fn next() {}", "fn final_name() {}");
    assert_eq!(nodes(rig, h, 3).unwrap().generation, 5);
    assert_eq!(nodes(rig, h, 3).unwrap().items[0], node(3, 10, "identifier"));
    rig.close(h);
    replace(rig, source, "fn final_name() {}", "");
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

fn inspect(
    rig: &Rig,
    endpoint: Rd,
    source: Rd,
    text: &str,
    at: u64,
) -> view::Nodes {
    replace(rig, source, "", text);
    let h = view_handle(rig, endpoint, source);
    let answer = nodes(rig, h, at).unwrap();
    assert_eq!(nodes(rig, h, text.len() as u64 + 1), Err(Error::Invalid));
    rig.close(h);
    replace(rig, source, text, "");
    answer
}

fn node_ancestry_unicode_eof_errors_and_depth(
    rig: &Rig,
    endpoint: Rd,
    source: Rd,
) {
    let text = "impl Foo { fn café() { let café = 1; } }";
    let answer = inspect(rig, endpoint, source, text, 28);
    assert_eq!(answer.generation, 1);
    assert_eq!(
        answer.items,
        [
            node(28, 5, "identifier"),
            node(24, 14, "let_declaration"),
            node(22, 18, "block"),
            node(11, 29, "function_item"),
            node(9, 33, "declaration_list"),
            node(0, 42, "impl_item"),
            node(0, 42, "source_file"),
        ]
    );
    assert_eq!(
        inspect(rig, endpoint, source, "fn f() {}", 9).items,
        [
            node(8, 1, "}"),
            node(7, 2, "block"),
            node(0, 9, "function_item"),
            node(0, 9, "source_file"),
        ]
    );
    assert_eq!(
        inspect(rig, endpoint, source, "fn f() {}\n", 10).items,
        [node(0, 10, "source_file")]
    );
    let errors = inspect(rig, endpoint, source, "fn f() { let = ; }", 13);
    assert!(errors.items.iter().any(|n| n.kind == "ERROR"));
    let missing = inspect(rig, endpoint, source, "fn f() { let x = 1 }", 18);
    assert_eq!(missing.items[0], node(18, 0, ";"));
    assert_eq!(
        missing.items,
        [
            node(18, 0, ";"),
            node(7, 13, "block"),
            node(0, 20, "function_item"),
            node(0, 20, "source_file"),
        ]
    );
    let boundary = inspect(rig, endpoint, source, "fn f(){let x=1}", 14);
    assert_eq!(boundary.items[0], node(14, 0, ";"));
    let deep = format!("fn f() {{ {}0{}; }}", "(".repeat(300), ")".repeat(300));
    replace(rig, source, "", &deep);
    let h = view_handle(rig, endpoint, source);
    assert_eq!(nodes(rig, h, 309), Err(Error::NoSpace));
    assert_eq!(nodes(rig, h, 0).unwrap().items[0], node(0, 2, "fn"));
    rig.close(h);
    replace(rig, source, &deep, "");
    let multi = format!("{}fn café() {{}}", " ".repeat(65529));
    replace(rig, source, "", &multi);
    let h = view_handle(rig, endpoint, source);
    assert_eq!(
        nodes(rig, h, 65536).unwrap().items[0],
        node(65532, 5, "identifier")
    );
    rig.close(h);
    replace(rig, source, &multi, "");
}

#[derive(Default)]
struct Source {
    rd: Cell<Option<Rd>>,
    bytes: RefCell<Vec<u8>>,
    error: Cell<Option<Error>>,
    fail_at: Cell<Option<u64>>,
    opens: Cell<u64>,
    reads: Cell<u64>,
    watches: Cell<u64>,
    changing: Cell<u64>,
    change_at: Cell<u64>,
}

impl Module for Source {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("bytes"))?;
        ctx.report(rd, Flags::READ, &[])?;
        self.rd.set(Some(rd));
        Ok(())
    }
}

impl Driver for Source {
    fn open(&self, _: &dyn Calls, _: Rd, _: Rights) -> Reply<u64> {
        if let Some(error) = self.error.get() {
            return Reply::err(error);
        }
        self.opens.set(self.opens.get() + 1);
        Reply::ok(0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        _: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.reads.set(self.reads.get() + 1);
        if self.changing.get() > 0 && at >= self.change_at.get() {
            self.changing.set(self.changing.get() - 1);
            self.bytes.borrow_mut()[0] ^= 1;
            ctx.changed(self.rd.get().unwrap(), Kind::Modify).unwrap();
        }
        if let Some(error) = self.error.get() {
            return Reply::err(error);
        }
        if self.fail_at.get().is_some_and(|start| at >= start) {
            return Reply::err(Error::Cancelled);
        }
        let bytes = self.bytes.borrow();
        let at = usize::try_from(at).unwrap().min(bytes.len());
        let end = (at + len).min(bytes.len());
        Reply::ok(bytes[at..end].to_vec())
    }

    fn watch(&self, _: &dyn Calls, _: Rd, on: bool) -> Reply<()> {
        if on {
            self.watches.set(self.watches.get() + 1);
        } else {
            self.watches.set(self.watches.get() - 1);
        }
        Reply::ok(())
    }

    fn close(&self, _: &dyn Calls, _: u64) -> Reply<()> {
        self.opens.set(self.opens.get() - 1);
        Reply::ok(())
    }
}

fn source_lifecycle_and_failed_snapshots(rig: &Rig, endpoint: Rd) {
    let source = Rc::new(Source::default());
    let id = rig
        .kernel
        .load("source", source.clone(), vec![source.clone()])
        .unwrap();
    let rd = source.rd.get().unwrap();
    source.error.set(Some(Error::Denied));
    assert_eq!(opened(rig, endpoint, rd), Err(Error::Denied));
    assert_eq!(source.opens.get(), 0);
    source.error.set(None);
    for invalid in [
        vec![0xff],
        vec![0xc0, 0x80],
        vec![0xed, 0xa0, 0x80],
        vec![0xf4, 0x90, 0x80, 0x80],
        vec![0xe2, 0x82],
    ] {
        source.bytes.replace(invalid);
        assert_eq!(opened(rig, endpoint, rd), Err(Error::Invalid));
        assert_eq!(source.opens.get(), 0);
    }
    source.bytes.replace(b"fn f() {}".to_vec());
    let unopened = opened(rig, endpoint, rd).unwrap();
    assert_eq!(source.opens.get(), 0);
    source.error.set(Some(Error::Denied));
    assert_eq!(
        rig.submit(Op::Open { rd: unopened, rights: Rights::READ }),
        Err(Error::Denied)
    );
    assert_eq!(source.opens.get(), 0);
    source.error.set(None);
    let h = view_handle(rig, endpoint, rd);
    assert_eq!(source.opens.get(), 1);
    let before = nodes(rig, h, 3).unwrap();
    source.error.set(Some(Error::Denied));
    rig.kernel.calls(id).changed(rd, Kind::Modify).unwrap();
    assert_eq!(nodes(rig, h, 3), Err(Error::Denied));
    source.error.set(None);
    source.bytes.replace(vec![0xff]);
    rig.kernel.calls(id).changed(rd, Kind::Modify).unwrap();
    assert_eq!(nodes(rig, h, 3), Err(Error::Invalid));
    source.error.set(Some(Error::Cancelled));
    rig.kernel.calls(id).changed(rd, Kind::Modify).unwrap();
    assert_eq!(edit(rig, h, 1, 0, 0, ""), Err(Error::Cancelled));
    source.error.set(None);
    source.bytes.replace(vec![b' '; 65537]);
    source.fail_at.set(Some(65536));
    rig.kernel.calls(id).changed(rd, Kind::Modify).unwrap();
    assert_eq!(nodes(rig, h, 3), Err(Error::Cancelled));
    source.fail_at.set(None);
    source.bytes.replace(b"fn f() {}".to_vec());
    rig.kernel.calls(id).changed(rd, Kind::Modify).unwrap();
    assert_eq!(nodes(rig, h, 3).unwrap(), before);
    rig.kernel.calls(id).unregister(rd).unwrap();
    assert_eq!(nodes(rig, h, 3), Err(Error::Gone));
    assert_eq!(edit(rig, h, 1, 0, 0, ""), Err(Error::Gone));
    let range = view::Range { from: 0, to: 0 };
    assert_eq!(rig.call(h, view::hash(), 0, encode(&range)), Err(Error::Gone));
    assert_eq!(
        rig.submit(Op::Open { rd: unopened, rights: Rights::READ }),
        Err(Error::Invalid)
    );
    rig.close(h);
    assert_eq!(source.opens.get(), 0);
    assert_eq!(source.watches.get(), 0);
    rig.kernel.unload("source").unwrap();
}
