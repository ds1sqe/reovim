//! Both Drivers in one Kernel: walkthrough 1 of 03-walkthroughs.md, a
//! text Buffer over a fs file.

use std::rc::Rc;

use reovim_host::clock;
use reovim_kernel_interface::{
    Booted, Caller, Calls, Driver, Error, Handle, Hash, Kind, Op, Out, Rd,
    Reply, Rights,
};
use reovim_kernel_runtime::{Heap, Kernel, Limits, ROOT};
use reovim_module_text::{Text, bytes, history, open, publish, text};
use reovim_sdk::{decode, encode};

mod common;
use common::Dir;

struct Rig {
    dir: Dir,
    kernel: Kernel,
    caller: Caller,
    seq: std::cell::Cell<u64>,
    /// `/module/fs/root`.
    root: Rd,
    /// `/module/text/open`.
    open: Rd,
    source_reads: Rc<std::cell::Cell<u64>>,
    replace_at_lease: Rc<std::cell::Cell<Option<std::path::PathBuf>>>,
    source_busy: Rc<std::cell::Cell<bool>>,
}

/// One node of `tree`: `(id, parent, label)`.
type Node = (u64, u64, String);

fn load(kernel: &Kernel, name: &str, booted: &Booted) {
    kernel.load(name, booted.module.clone(), booted.drivers.clone()).unwrap();
}

/// The `Tree`: its nodes as tuples, head, published.
fn tree_of(bytes: &[u8]) -> (Vec<Node>, u64, u64) {
    let tree: history::Tree = decode(bytes).unwrap();
    let nodes = tree.nodes.into_iter().map(|n| (n.id, n.parent, n.label));
    (nodes.collect(), tree.head, tree.published)
}

impl Rig {
    fn new(test: &str) -> Self {
        Self::with_limit(test, 64 << 20)
    }

    /// A text Driver holding at most `limit` bytes of states.
    fn with_limit(test: &str, limit: usize) -> Self {
        let dir = Dir::new(test);
        let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
        let fs = Rc::new(reovim_module_fs::Fs::new(
            dir.0.to_str().unwrap().to_string(),
        ));
        let source_reads = Rc::new(std::cell::Cell::new(0));
        let source_busy = Rc::new(std::cell::Cell::new(false));
        let replace_at_lease = Rc::new(std::cell::Cell::new(None));
        let counted = Rc::new(CountedFs(
            fs.clone(),
            source_reads.clone(),
            source_busy.clone(),
            replace_at_lease.clone(),
        ));
        kernel.load("fs", fs, vec![counted]).unwrap();
        let driver = Rc::new(Text::with_limit(limit));
        let booted = Booted { module: driver.clone(), drivers: vec![driver] };
        load(&kernel, "text", &booted);
        let caller = kernel.caller_new();
        let seq = std::cell::Cell::new(0);
        let mut rig = Self {
            dir,
            kernel,
            caller,
            seq,
            root: ROOT,
            open: ROOT,
            source_reads,
            source_busy,
            replace_at_lease,
        };
        let modules = rig.lookup(ROOT, "module");
        rig.root = rig.lookup(rig.lookup(modules, "fs"), "root");
        rig.open = rig.lookup(rig.lookup(modules, "text"), "open");
        rig
    }

    fn file(&self, name: &str, content: &[u8]) -> Rd {
        std::fs::write(self.dir.0.join(name), content).unwrap();
        self.lookup(self.root, name)
    }

    fn disk(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.dir.0.join(name)).unwrap()
    }

    fn submit(&self, op: Op) -> Reply<Out> {
        self.seq.set(self.seq.get() + 1);
        self.kernel.submit(self.caller, self.seq.get(), op)
    }

    fn ok(&self, op: Op) -> Out {
        match self.submit(op) {
            Reply::Ready(Ok(out)) => out,
            other => panic!("expected Ready(Ok), got {other:?}"),
        }
    }

    fn lookup(&self, rd: Rd, name: &str) -> Rd {
        match self.ok(Op::Lookup { rd, name: name.to_string() }) {
            Out::Rd(rd) => rd,
            other => panic!("{other:?}"),
        }
    }

    fn open(&self, rd: Rd, rights: Rights) -> Handle {
        match self.ok(Op::Open { rd, rights }) {
            Out::Handle(h) => h,
            other => panic!("{other:?}"),
        }
    }

    fn read(&self, rd: Rd) -> Vec<u8> {
        let h = self.open(rd, Rights::READ);
        match self.ok(Op::Read { h, at: 0, len: 1024 }) {
            Out::Bytes(bytes) => bytes,
            other => panic!("{other:?}"),
        }
    }

    fn write(&self, h: Handle, at: u64, bytes: &[u8]) -> Reply<Out> {
        self.submit(Op::Write { h, at, bytes: bytes.to_vec() })
    }

    fn name(&self, rd: Rd) -> String {
        match self.ok(Op::Info { rd }) {
            Out::Info(info) => info.name.unwrap(),
            other => panic!("{other:?}"),
        }
    }

    /// A watched handle on `rd`, and the cursor after its opening.
    fn watch(&self, rd: Rd) -> (Handle, u64) {
        let h = self.open(rd, Rights::READ | Rights::WRITE);
        self.ok(Op::Watch { h, on: true });
        (h, self.since(0).1)
    }

    /// `(rd, kind)` of the events after `cursor`, and the next cursor.
    fn since(&self, cursor: u64) -> (Vec<(Rd, Kind)>, u64) {
        match self.ok(Op::Since { cursor }) {
            Out::Events { events, cursor, .. } => {
                (events.iter().map(|e| (e.rd, e.kind)).collect(), cursor)
            }
            other => panic!("{other:?}"),
        }
    }

    fn call(
        &self,
        h: Handle,
        api: &str,
        method: u16,
        input: Vec<u8>,
    ) -> Reply<Out> {
        let api = match api {
            "open" => open::hash(),
            "text" => text::hash(),
            "history" => history::hash(),
            "bytes" => bytes::hash(),
            "refresh" => reovim_module_text::refresh::hash(),
            _ => publish::hash(),
        };
        self.submit(Op::Call { h, api, method, input })
    }

    fn open_call(&self, source: Rd) -> Reply<Out> {
        let h = self.open(self.open, Rights::WRITE);
        self.call(h, "open", 0, encode(&source))
    }

    fn buffer(&self, source: Rd) -> Rd {
        match self.open_call(source) {
            Reply::Ready(Ok(Out::Bytes(bytes))) => decode(&bytes).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    /// `open.new`: a Buffer over nothing.
    fn new_buffer(&self) -> Rd {
        let h = self.open(self.open, Rights::WRITE);
        match self.call(h, "open", 1, encode(&())) {
            Reply::Ready(Ok(Out::Bytes(bytes))) => decode(&bytes).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    fn replace(&self, h: Handle, at: u64, len: u64, text: &str) -> Reply<Out> {
        let edit = text::Edit { at, len, text: text.to_string() };
        self.call(h, "text", 0, encode(&edit))
    }

    /// `replace_many` with `expected`; each edit `(at, len, text)`.
    fn replace_many(
        &self,
        h: Handle,
        expected: u64,
        edits: &[(u64, u64, &str)],
    ) -> Reply<Out> {
        let edit = |&(at, len, text): &(u64, u64, &str)| text::Edit {
            at,
            len,
            text: text.to_string(),
        };
        let many =
            text::Many { expected, edits: edits.iter().map(edit).collect() };
        self.call(h, "text", 1, encode(&many))
    }

    /// `undo`, `redo` or `goto`.
    fn history(&self, h: Handle, method: u16, input: Vec<u8>) -> Reply<Out> {
        self.call(h, "history", method, input)
    }

    fn tree(&self, h: Handle) -> (Vec<Node>, u64, u64) {
        match self.call(h, "history", 0, Vec::new()) {
            Reply::Ready(Ok(Out::Bytes(bytes))) => tree_of(&bytes),
            other => panic!("{other:?}"),
        }
    }

    fn save(&self, h: Handle) -> Reply<Out> {
        self.call(h, "publish", 0, Vec::new())
    }

    fn save_as(&self, h: Handle, target: Rd) -> Reply<Out> {
        self.call(h, "publish", 1, encode(&target))
    }
}

const DONE: Reply<Out> = Reply::Ready(Ok(Out::Bytes(Vec::new())));

fn node(id: u64, parent: u64, label: &str) -> Node {
    (id, parent, label.to_string())
}

#[test]
fn walkthrough_one_open_edit_undo_save() {
    let rig = Rig::new("walkthrough");
    let source = rig.file("notes.md", b"abc");
    let buffer = rig.buffer(source);
    assert_eq!(rig.name(buffer), source.0.to_string());
    assert_eq!(rig.read(buffer), b"abc");
    let pointer = rig.lookup(buffer, "source");
    assert_eq!(rig.read(pointer), encode(&source));

    let (h, cursor) = rig.watch(buffer);
    rig.watch(source);
    assert_eq!(rig.replace(h, 1, 1, "xyz"), DONE);
    assert_eq!(rig.read(buffer), b"axyzc");
    assert_eq!(rig.disk("notes.md"), b"abc");
    let (events, cursor) = rig.since(cursor);
    assert_eq!(events, [(buffer, Kind::Modify)]);

    assert_eq!(rig.history(h, 2, Vec::new()), DONE);
    assert_eq!(rig.read(buffer), b"abc");
    assert_eq!(rig.history(h, 3, Vec::new()), DONE);
    assert_eq!(rig.read(buffer), b"axyzc");
    let (events, cursor) = rig.since(cursor);
    assert_eq!(events, [(buffer, Kind::Modify), (buffer, Kind::Modify)]);
    let (nodes, head, published) = rig.tree(h);
    assert_eq!(nodes, [node(1, 0, "open"), node(2, 1, "replace")]);
    assert_eq!((head, published), (2, 1));

    assert_eq!(rig.save(h), DONE);
    assert_eq!(rig.disk("notes.md"), b"axyzc");
    let (events, _) = rig.since(cursor);
    assert_eq!(events, [(source, Kind::Modify)]);
    assert_eq!(rig.tree(h).2, 2);
}

#[test]
fn write_makes_a_state_and_an_edit_after_undo_branches() {
    let rig = Rig::new("branch");
    let source = rig.file("f", b"abc");
    let buffer = rig.buffer(source);
    let (h, cursor) = rig.watch(buffer);
    assert_eq!(rig.write(h, 1, b"xyz"), Reply::ok(Out::Len(3)));
    assert_eq!(rig.read(buffer), b"axyz");
    assert_eq!(rig.history(h, 2, Vec::new()), DONE);
    assert_eq!(rig.write(h, 3, b"d"), Reply::ok(Out::Len(1)));
    assert_eq!(rig.read(buffer), b"abcd");
    let (nodes, head, _) = rig.tree(h);
    assert_eq!(nodes.len(), 3);
    assert_eq!((nodes[1].1, nodes[2].1, nodes[2].2.as_str()), (1, 1, "write"));
    assert_eq!(head, 3);

    assert_eq!(rig.history(h, 1, encode(&1u64)), DONE);
    assert_eq!(rig.read(buffer), b"abc");
    assert_eq!(rig.history(h, 3, Vec::new()), DONE);
    assert_eq!(rig.read(buffer), b"abcd");
    let (events, cursor) = rig.since(cursor);
    assert_eq!(events.len(), 5, "{events:?}");

    let invalid = Reply::err(Error::Invalid);
    assert_eq!(rig.history(h, 3, Vec::new()), invalid);
    assert_eq!(rig.history(h, 1, encode(&9u64)), invalid);
    assert_eq!(rig.write(h, 9, b"x"), invalid);
    assert_eq!(rig.replace(h, 3, 2, ""), invalid);
    assert_eq!(rig.history(h, 1, encode(&1u64)), DONE);
    assert_eq!(rig.history(h, 2, Vec::new()), invalid);
    let (events, _) = rig.since(cursor);
    assert_eq!(events, [(buffer, Kind::Modify)]);
}

#[test]
fn one_buffer_per_source_and_the_rd_is_checked() {
    let rig = Rig::new("once");
    let source = rig.file("f", b"");
    assert_eq!(rig.buffer(source), rig.buffer(source));
    assert_eq!(rig.open_call(Rd(999_999)), Reply::err(Error::Invalid));
}

#[test]
fn a_read_only_source_opens_but_never_saves() {
    let rig = Rig::new("readonly");
    let source = rig.file("f", b"abc");
    let pointer = rig.lookup(rig.buffer(source), "source");

    let buffer = rig.buffer(pointer);
    assert_eq!(rig.read(buffer), encode(&source));
    let h = rig.open(buffer, Rights::WRITE);
    assert_eq!(rig.save(h), Reply::err(Error::Denied));
}

#[test]
fn the_driver_holds_no_more_than_its_limit() {
    let rig = Rig::with_limit("limit", 16);
    let source = rig.file("f", b"abc");
    let buffer = rig.buffer(source);
    let (h, cursor) = rig.watch(buffer);
    assert_eq!(rig.replace(h, 3, 0, "d"), DONE, "3 + 4 held");
    let big = rig.write(h, 0, b"0123456789");
    assert_eq!(big, Reply::err(Error::NoSpace), "10 past the 9 left");
    assert_eq!(rig.read(buffer), b"abcd", "nothing changed");
    assert_eq!(rig.tree(h).1, 2);
    assert_eq!(rig.write(h, 0, b"012345678"), Reply::ok(Out::Len(9)));
    let (events, _) = rig.since(cursor);
    assert_eq!(events.len(), 2, "one Modify per accepted change");
    let other = rig.file("g", b"x");
    assert_eq!(rig.open_call(other), Reply::err(Error::NoSpace), "full");
}

#[test]
fn replace_many_is_one_state_behind_a_precondition() {
    let rig = Rig::new("many");
    let source = rig.file("f", b"abcdef");
    let buffer = rig.buffer(source);
    let (h, cursor) = rig.watch(buffer);
    let edits = [(0, 1, "A"), (5, 1, "F")];
    assert_eq!(rig.replace_many(h, 1, &edits), DONE);
    assert_eq!(rig.read(buffer), b"AbcdeF");
    let (nodes, head, _) = rig.tree(h);
    assert_eq!((nodes.len(), head), (2, 2), "one state for two edits");
    assert_eq!(
        rig.replace_many(h, 1, &[(0, 0, "x")]),
        Reply::err(Error::Stale)
    );
    assert_eq!(rig.read(buffer), b"AbcdeF", "nothing changed");
    assert_eq!(rig.replace_many(h, 0, &[(0, 0, "x")]), DONE, "0 is any");
    assert_eq!(
        rig.replace_many(h, 3, &[(9, 0, "x")]),
        Reply::err(Error::Invalid)
    );
    let (events, _) = rig.since(cursor);
    assert_eq!(events.len(), 2);
}

#[test]
fn a_buffer_over_nothing_edits_but_never_saves() {
    let rig = Rig::new("unnamed");
    let buffer = rig.new_buffer();
    assert_eq!(rig.name(buffer), "new1");
    assert_eq!(rig.read(buffer), b"");
    let source = rig.submit(Op::Lookup { rd: buffer, name: "source".into() });
    assert!(matches!(source, Reply::Ready(Err(_))), "{source:?}");
    let (h, _) = rig.watch(buffer);
    assert_eq!(rig.replace(h, 0, 0, "hi"), DONE);
    assert_eq!(rig.read(buffer), b"hi");
    assert_eq!(rig.tree(h).0, [node(1, 0, "new"), node(2, 1, "replace")]);
    assert_eq!(rig.save(h), Reply::err(Error::Invalid));
    assert_eq!(rig.name(rig.new_buffer()), "new2", "each its own");
}

#[test]
fn save_as_writes_a_copy_and_gives_a_scratch_buffer_its_source() {
    let rig = Rig::new("saveas");
    let scratch = rig.new_buffer();
    let (h, _) = rig.watch(scratch);
    assert_eq!(rig.replace(h, 0, 0, "hi\n"), DONE);
    let note = rig.file("note", b"");
    assert_eq!(rig.save_as(h, note), DONE);
    assert_eq!(rig.disk("note"), b"hi\n");
    // It is that file's Buffer now: its head is published there, its
    // `source` child says which rd, and `open` finds it again.
    assert_eq!(rig.tree(h).1, rig.tree(h).2, "head is published");
    let source = rig.lookup(scratch, "source");
    assert_eq!(decode::<Rd>(&rig.read(source)), Ok(note));
    assert_eq!(rig.buffer(note), scratch, "no second Buffer over it");
    assert_eq!(rig.replace(h, 0, 0, "oh "), DONE);
    assert_eq!(rig.save(h), DONE, "and `save` writes there");
    assert_eq!(rig.disk("note"), b"oh hi\n");

    // A Buffer that has a source keeps it: the copy is all it asked
    // for, and what it holds is still unsaved.
    let copy = rig.file("copy", b"");
    assert_eq!(rig.replace(h, 0, 0, "x"), DONE);
    assert_eq!(rig.save_as(h, copy), DONE);
    assert_eq!(rig.disk("copy"), b"xoh hi\n");
    assert_eq!(rig.disk("note"), b"oh hi\n", "the file itself waits");
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (nodes.len() as u64, head - 1));
}

fn snapshot(rig: &Rig, h: Handle) -> bytes::Snapshot {
    match rig.call(h, "bytes", 0, Vec::new()) {
        Reply::Ready(Ok(Out::Bytes(answer))) => decode(&answer).unwrap(),
        other => panic!("{other:?}"),
    }
}

fn raw_replace(
    rig: &Rig,
    h: Handle,
    expected: u64,
    edits: Vec<bytes::Edit>,
) -> Reply<Out> {
    let request = bytes::Replace { expected, edits };
    rig.call(h, "bytes", 2, encode(&request))
}

#[test]
fn raw_edits_are_ordered_atomic_and_share_undo_and_publish() {
    let rig = Rig::new("raw-history");
    let file = rig.file("f", &[0, 255, 128, 65]);
    let buffer = rig.buffer(file);
    let (h, cursor) = rig.watch(buffer);
    assert_eq!(snapshot(&rig, h), bytes::Snapshot { revision: 1, length: 4 });
    let edits = vec![
        bytes::Edit { at: 1, len: 1, bytes: vec![254, 253] },
        bytes::Edit { at: 3, len: 1, bytes: vec![] },
    ];
    assert_eq!(
        raw_replace(&rig, h, 1, edits),
        Reply::ok(Out::Bytes(encode(&2_u64)))
    );
    assert_eq!(rig.read(buffer), [0, 254, 253, 65]);
    let tree = rig.tree(h);
    assert_eq!(tree.0, [node(1, 0, "open"), node(2, 1, "replace")]);
    assert_eq!(rig.since(cursor).0, [(buffer, Kind::Modify)]);
    assert_eq!(rig.history(h, 2, vec![]), DONE);
    assert_eq!(rig.read(buffer), [0, 255, 128, 65]);
    assert_eq!(rig.history(h, 3, vec![]), DONE);
    assert_eq!(rig.read(buffer), [0, 254, 253, 65]);
    assert_eq!(rig.save(h), DONE);
    assert_eq!(rig.disk("f"), [0, 254, 253, 65]);
    assert_eq!(rig.tree(h).2, 2);
}

#[test]
fn raw_refusals_leave_bytes_history_and_events_unchanged() {
    let rig = Rig::new("raw-invalid");
    let buffer = rig.buffer(rig.file("f", &[0, 255, 128]));
    let (h, cursor) = rig.watch(buffer);
    let edit = |at, len, data| bytes::Edit { at, len, bytes: data };
    for (expected, edits, error) in [
        (0, vec![], Error::Invalid),
        (2, vec![edit(0, 1, vec![1])], Error::Stale),
        (1, vec![edit(0, 1, vec![1]), edit(3, 1, vec![2])], Error::Invalid),
        (1, vec![edit(u64::MAX, 1, vec![])], Error::Invalid),
        (
            1,
            vec![edit(0, 0, vec![1; 32_768]), edit(0, 0, vec![2; 32_769])],
            Error::NoSpace,
        ),
    ] {
        assert_eq!(raw_replace(&rig, h, expected, edits), Reply::err(error));
        assert_eq!(rig.read(buffer), [0, 255, 128]);
        assert_eq!(rig.tree(h).0, [node(1, 0, "open")]);
        assert_eq!(rig.since(cursor).0, []);
    }
    let read_only = rig.open(buffer, Rights::READ);
    assert_eq!(
        raw_replace(&rig, read_only, 1, vec![]),
        Reply::err(Error::Denied)
    );
}

#[test]
fn raw_reads_are_exact_guarded_and_bounded() {
    let rig = Rig::new("raw-read");
    let data: Vec<u8> = (0..=255).cycle().take(65_537).collect();
    let buffer = rig.buffer(rig.file("f", &data));
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    let read = |expected, at, len| {
        rig.call(h, "bytes", 1, encode(&bytes::Read { expected, at, len }))
    };
    assert_eq!(
        read(1, 1, 65_536),
        Reply::ok(Out::Bytes(encode(&data[1..].to_vec())))
    );
    assert_eq!(
        read(1, 65_537, 0),
        Reply::ok(Out::Bytes(encode(&Vec::<u8>::new())))
    );
    assert_eq!(read(0, 0, 1), Reply::err(Error::Invalid));
    assert_eq!(read(2, 0, 1), Reply::err(Error::Stale));
    assert_eq!(read(1, 65_537, 1), Reply::err(Error::Invalid));
    assert_eq!(read(1, u64::MAX, 1), Reply::err(Error::Invalid));
    assert_eq!(read(1, 0, 65_537), Reply::err(Error::NoSpace));
    let edits = vec![bytes::Edit { at: 0, len: 65_536, bytes: vec![] }];
    assert_eq!(
        raw_replace(&rig, h, 1, edits),
        Reply::ok(Out::Bytes(encode(&2_u64)))
    );
    assert_eq!(rig.read(buffer), data[65_536..]);
}

struct CountedFs(
    Rc<reovim_module_fs::Fs>,
    Rc<std::cell::Cell<u64>>,
    Rc<std::cell::Cell<bool>>,
    Rc<std::cell::Cell<Option<std::path::PathBuf>>>,
);

impl Driver for CountedFs {
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        self.0.lookup(ctx, rd, name)
    }

    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        Driver::open(self.0.as_ref(), ctx, rd, rights)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if self.2.get() {
            return Reply::err(Error::Busy);
        }
        self.1.set(self.1.get() + len as u64);
        Driver::read(self.0.as_ref(), ctx, h, at, len)
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        data: &[u8],
    ) -> Reply<usize> {
        Driver::write(self.0.as_ref(), ctx, h, at, data)
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        Driver::close(self.0.as_ref(), ctx, h)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == reovim_sdk::source::hash()
            && let Some(path) = self.3.take()
        {
            std::fs::rename(path.with_extension("new"), path).unwrap();
        }
        Driver::call(self.0.as_ref(), ctx, h, api, number, input)
    }
}

impl Rig {
    fn large(&self) -> (Rd, Handle) {
        use std::io::{Seek, SeekFrom, Write};
        let path = self.dir.0.join("large");
        let mut file = std::fs::File::create(path).unwrap();
        file.set_len(100_000_000).unwrap();
        file.write_all(b"start").unwrap();
        file.seek(SeekFrom::Start(99_999_997)).unwrap();
        file.write_all(b"end").unwrap();
        let source = self.lookup(self.root, "large");
        let buffer = self.buffer(source);
        (buffer, self.open(buffer, Rights::READ | Rights::WRITE))
    }

    fn raw_read(&self, h: Handle, expected: u64, at: u64, len: u32) -> Vec<u8> {
        let request = bytes::Read { expected, at, len };
        match self.call(h, "bytes", 1, encode(&request)) {
            Reply::Ready(Ok(Out::Bytes(wire))) => decode(&wire).unwrap(),
            other => panic!("raw read: {other:?}"),
        }
    }
}

#[test]
fn large_bytes_open_without_source_reads_and_read_bounded_ranges() {
    let rig = Rig::new("large-ranges");
    let (buffer, h) = rig.large();
    assert_eq!(rig.source_reads.get(), 0, "no source payload read at open");
    let Out::Info(info) = rig.ok(Op::Info { rd: buffer }) else {
        panic!("info")
    };
    assert!(info.apis.contains(&bytes::hash()));
    assert!(!info.apis.contains(&text::hash()));
    assert_eq!(rig.raw_read(h, 1, 0, 5), b"start");
    assert_eq!(rig.raw_read(h, 1, 50_000_000, 3), [0; 3]);
    assert_eq!(rig.raw_read(h, 1, 99_999_997, 3), b"end");
    assert!(rig.source_reads.get() < 4 * 65_536, "bounded three ranges");
    assert_eq!(rig.raw_read(h, 1, 100_000_000, 0), []);
    assert_eq!(rig.raw_read(h, 1, 65_535, 2), [0, 0]);
    assert_eq!(
        rig.ok(Op::Read { h, at: 99_999_997, len: 100 }),
        Out::Bytes(b"end".to_vec())
    );
}

#[test]
fn large_byte_patches_restore_insert_delete_and_branches() {
    use std::os::unix::fs::FileExt;
    let rig = Rig::new("large-patches");
    let (_, h) = rig.large();
    let edits = vec![
        bytes::Edit { at: 1, len: 2, bytes: b"XYZ".to_vec() },
        bytes::Edit { at: 2, len: 2, bytes: b"!".to_vec() },
    ];
    assert_eq!(
        raw_replace(&rig, h, 1, edits),
        Reply::ok(Out::Bytes(encode(&2_u64)))
    );
    assert_eq!(rig.raw_read(h, 2, 0, 5), b"sX!rt");
    assert_eq!(rig.history(h, 2, vec![]), DONE);
    assert_eq!(rig.raw_read(h, 1, 0, 5), b"start");
    let edits = vec![bytes::Edit { at: 0, len: 5, bytes: b"other".to_vec() }];
    assert_eq!(
        raw_replace(&rig, h, 1, edits),
        Reply::ok(Out::Bytes(encode(&3_u64)))
    );
    assert_eq!(rig.raw_read(h, 3, 0, 5), b"other");
    assert_eq!(rig.history(h, 1, encode(&2_u64)), DONE);
    assert_eq!(rig.raw_read(h, 2, 0, 5), b"sX!rt");
    assert_eq!(rig.history(h, 2, vec![]), DONE);
    assert_eq!(rig.history(h, 3, vec![]), DONE);
    assert_eq!(rig.raw_read(h, 3, 0, 5), b"other");
    assert_eq!(rig.raw_read(h, 3, 99_999_997, 3), b"end");
    let mut disk = [0; 5];
    std::fs::File::open(rig.dir.0.join("large"))
        .unwrap()
        .read_exact_at(&mut disk, 0)
        .unwrap();
    assert_eq!(disk, *b"start");
}

#[test]
fn large_byte_refusals_preserve_history_and_payload() {
    let rig = Rig::with_limit("large-refusal", (4 << 16) + 4096);
    let (_, h) = rig.large();
    let before = rig.tree(h);
    let invalid = vec![
        bytes::Edit { at: 0, len: 1, bytes: b"x".to_vec() },
        bytes::Edit { at: 100_000_000, len: 1, bytes: vec![] },
    ];
    assert_eq!(raw_replace(&rig, h, 1, invalid), Reply::err(Error::Invalid));
    assert_eq!(rig.source_reads.get(), 0, "validate every range before I/O");
    let too_large =
        vec![bytes::Edit { at: 0, len: 0, bytes: vec![128; 65_536] }];
    assert_eq!(raw_replace(&rig, h, 1, too_large), Reply::err(Error::NoSpace));
    assert_eq!(rig.source_reads.get(), 0, "quota refusal precedes preimages");
    assert_eq!(raw_replace(&rig, h, 0, vec![]), Reply::err(Error::Invalid));
    assert_eq!(raw_replace(&rig, h, 2, vec![]), Reply::err(Error::Stale));
    assert_eq!(rig.replace(h, 0, 1, "x"), Reply::err(Error::Unsupported));
    assert_eq!(rig.tree(h), before);
    assert_eq!(rig.raw_read(h, 1, 0, 5), b"start");
}

#[test]
fn large_source_cache_evicts_and_detects_change_before_cached_reads() {
    use std::io::{Seek, SeekFrom, Write};
    let rig = Rig::new("large-cache");
    let (_, h) = rig.large();
    for block in 0..5 {
        assert_eq!(rig.raw_read(h, 1, block * 65_536 + 20, 1), [0]);
    }
    let before = rig.source_reads.get();
    assert_eq!(rig.raw_read(h, 1, 20, 1), [0]);
    assert_eq!(
        rig.source_reads.get() - before,
        65_536,
        "five distinct blocks evict the first from the four-block cache"
    );
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .open(rig.dir.0.join("large"))
        .unwrap();
    file.seek(SeekFrom::Start(20)).unwrap();
    file.write_all(&[99]).unwrap();
    let request = bytes::Read { expected: 1, at: 20, len: 1 };
    assert_eq!(
        rig.call(h, "bytes", 1, encode(&request)),
        Reply::err(Error::Stale)
    );
    assert_eq!(rig.call(h, "bytes", 0, vec![]), Reply::err(Error::Stale));
    assert_eq!(rig.history(h, 2, vec![]), Reply::err(Error::Stale));
    assert_eq!(rig.tree(h).1, 1);
}

#[test]
fn large_history_restores_values_across_many_overlapping_branches() {
    let rig = Rig::new("large-branches");
    let (_, h) = rig.large();
    let mut initial = vec![0; 128];
    initial[..5].copy_from_slice(b"start");
    let mut states = vec![initial];
    let mut head = 1;
    let mut choice = 17_u64;
    for step in 1..=150 {
        choice = choice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let target = usize::try_from(choice % states.len() as u64).unwrap() + 1;
        assert_eq!(rig.history(h, 1, encode(&(target as u64))), DONE);
        let mut next = states[target - 1].clone();
        let at = step * 17 % (next.len() - 4);
        let len = step % 4;
        let inserted = vec![u8::try_from(step).unwrap(); (step + 1) % 4];
        let edit = bytes::Edit {
            at: at as u64,
            len: len as u64,
            bytes: inserted.clone(),
        };
        let revision = states.len() as u64 + 1;
        assert_eq!(
            raw_replace(&rig, h, target as u64, vec![edit]),
            Reply::ok(Out::Bytes(encode(&revision)))
        );
        next.splice(at..at + len, inserted);
        assert_eq!(
            rig.raw_read(h, revision, 0, u32::try_from(next.len()).unwrap()),
            next
        );
        let length = 100_000_000 - 128 + next.len() as u64;
        assert_eq!(rig.raw_read(h, revision, length - 3, 3), b"end");
        states.push(next);
        head = revision;
    }
    assert_eq!(rig.tree(h).1, head);
    assert_eq!(rig.history(h, 1, encode(&1_u64)), DONE);
    assert_eq!(rig.raw_read(h, 1, 0, 5), b"start");
}

#[test]
fn large_history_refuses_a_child_past_its_declared_tree_bound() {
    let rig = Rig::new("large-history-bound");
    let (_, h) = rig.large();
    for head in 1..4096_u64 {
        assert_eq!(
            raw_replace(&rig, h, head, vec![]),
            Reply::ok(Out::Bytes(encode(&(head + 1))))
        );
    }
    assert_eq!(raw_replace(&rig, h, 4096, vec![]), Reply::err(Error::NoSpace));
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (4096, 1));
    assert_eq!(nodes.last().unwrap().1, 4095);
    assert_eq!(rig.raw_read(h, 4096, 0, 5), b"start");
    assert_eq!(rig.history(h, 1, encode(&1_u64)), DONE);
    assert_eq!(rig.raw_read(h, 1, 0, 5), b"start");
}

#[test]
fn refused_large_admission_releases_its_source_lease() {
    use reovim_sdk::source;
    let rig = Rig::with_limit("large-admission", 1);
    std::fs::File::create(rig.dir.0.join("large"))
        .unwrap()
        .set_len(100_000_000)
        .unwrap();
    let file = rig.lookup(rig.root, "large");
    // More than the Fs provider's 64 live leases must remain possible.
    for _ in 0..65 {
        assert_eq!(rig.open_call(file), Reply::err(Error::NoSpace));
    }
    let h = rig.open(file, Rights::READ);
    let Out::Bytes(wire) =
        rig.ok(Op::Call { h, api: source::hash(), method: 0, input: vec![] })
    else {
        panic!("lease")
    };
    let lease: source::Lease = decode(&wire).unwrap();
    assert_eq!(lease.length, 100_000_000);
    let held = rig.open(lease.over, Rights::READ);
    rig.ok(Op::Close { h: held });
    assert_eq!(rig.source_reads.get(), 0);
}

impl Rig {
    fn start_save(&self, h: Handle, revision: u64) -> Handle {
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut result = self.call(h, "publish", 2, encode(&revision));
        while result == Reply::err(Error::Busy) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
            result = self.call(h, "publish", 2, encode(&revision));
        }
        match result {
            Reply::Ready(Ok(Out::Bytes(wire))) => {
                self.open(decode(&wire).unwrap(), Rights::READ)
            }
            other => panic!("start save: {other:?}"),
        }
    }

    fn save_status(&self, job: Handle) -> publish::Status {
        let len = reovim_text_api::SAVE_STATUS_BYTES;
        let Out::Bytes(wire) = self.ok(Op::Read { h: job, at: 0, len }) else {
            panic!("save status")
        };
        decode(&wire).unwrap()
    }

    fn finish_save(&self, job: Handle) -> publish::Status {
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut status = self.save_status(job);
        while !status.done {
            assert!(
                std::time::Instant::now() < deadline,
                "save did not finish"
            );
            std::thread::yield_now();
            status = self.save_status(job);
        }
        status
    }
}

#[test]
fn large_save_streams_captured_insert_delete_revision_and_keeps_undo() {
    use std::os::unix::fs::FileExt;
    let rig = Rig::new("large-save");
    let (_buffer, h) = rig.large();
    let edits = vec![
        bytes::Edit { at: 1, len: 1, bytes: vec![255] },
        bytes::Edit { at: 50_000_000, len: 3, bytes: b"middle".to_vec() },
        bytes::Edit { at: 100_000_003, len: 0, bytes: b"tail".to_vec() },
    ];
    assert_eq!(
        raw_replace(&rig, h, 1, edits),
        Reply::ok(Out::Bytes(encode(&2_u64)))
    );
    let job = rig.start_save(h, 2);
    let newer = vec![bytes::Edit { at: 0, len: 5, bytes: b"newer".to_vec() }];
    assert_eq!(
        raw_replace(&rig, h, 2, newer),
        Reply::ok(Out::Bytes(encode(&3_u64)))
    );
    let status = rig.finish_save(job);
    assert_eq!(status.error, "");
    assert_eq!(status.revision, 2);
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (3, 2));
    assert_eq!(rig.raw_read(h, 3, 0, 5), b"newer");
    let expected = rig.dir.0.join("expected");
    let file = std::fs::File::create(&expected).unwrap();
    file.set_len(100_000_007).unwrap();
    file.write_all_at(&[b's', 255, b'a', b'r', b't'], 0).unwrap();
    file.write_all_at(b"middle", 50_000_000).unwrap();
    file.write_all_at(b"endtail", 100_000_000).unwrap();
    assert!(
        std::process::Command::new("cmp")
            .arg("-s")
            .arg(rig.dir.0.join("large"))
            .arg(expected)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(rig.history(h, 2, vec![]), DONE);
    assert_eq!(rig.raw_read(h, 2, 0, 5), [b's', 255, b'a', b'r', b't']);
    assert_eq!(rig.history(h, 2, vec![]), DONE);
    assert_eq!(rig.raw_read(h, 1, 0, 5), b"start");
    assert_eq!(rig.raw_read(h, 1, 50_000_000, 6), [0; 6]);
    assert_eq!(rig.raw_read(h, 1, 99_999_997, 3), b"end");
    assert_eq!(rig.history(h, 3, vec![]), DONE);
    assert_eq!(rig.raw_read(h, 2, 50_000_000, 6), b"middle");
    rig.ok(Op::Close { h: job });
}

#[test]
fn closing_a_large_unsealed_save_preserves_source_and_publication() {
    use std::os::unix::fs::FileExt;
    let rig = Rig::new("large-save-close");
    let (_buffer, h) = rig.large();
    let edits = vec![bytes::Edit { at: 0, len: 5, bytes: b"other".to_vec() }];
    assert_eq!(
        raw_replace(&rig, h, 1, edits),
        Reply::ok(Out::Bytes(encode(&2_u64)))
    );
    for _ in 0..3 {
        let job = rig.start_save(h, 2);
        assert!(!rig.save_status(job).done);
        rig.ok(Op::Close { h: job });
        let file = std::fs::File::open(rig.dir.0.join("large")).unwrap();
        let mut prefix = [0; 5];
        file.read_exact_at(&mut prefix, 0).unwrap();
        assert_eq!(&prefix, b"start");
        assert_eq!((rig.tree(h).1, rig.tree(h).2), (2, 1));
    }
}

#[test]
fn large_save_quota_refusal_has_no_filesystem_or_publication_effect() {
    use std::os::unix::fs::FileExt;
    let rig = Rig::with_limit("large-save-quota", 300_000);
    let (_buffer, h) = rig.large();
    let edits = vec![bytes::Edit { at: 0, len: 5, bytes: b"other".to_vec() }];
    assert_eq!(
        raw_replace(&rig, h, 1, edits),
        Reply::ok(Out::Bytes(encode(&2_u64)))
    );
    for _ in 0..3 {
        assert_eq!(
            rig.call(h, "publish", 2, encode(&2_u64)),
            Reply::err(Error::NoSpace)
        );
    }
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (2, 1));
    assert_eq!(rig.raw_read(h, 2, 0, 5), b"other");
    let mut prefix = [0; 5];
    std::fs::File::open(rig.dir.0.join("large"))
        .unwrap()
        .read_exact_at(&mut prefix, 0)
        .unwrap();
    assert_eq!(&prefix, b"start");
}

#[test]
fn large_save_detects_external_change_before_seal_and_never_publishes() {
    use std::os::unix::fs::FileExt;
    let rig = Rig::new("large-save-stale");
    let (_buffer, h) = rig.large();
    let edits = vec![bytes::Edit { at: 0, len: 5, bytes: b"other".to_vec() }];
    assert_eq!(
        raw_replace(&rig, h, 1, edits),
        Reply::ok(Out::Bytes(encode(&2_u64)))
    );
    let job = rig.start_save(h, 2);
    assert!(!rig.save_status(job).done);
    std::fs::OpenOptions::new()
        .write(true)
        .open(rig.dir.0.join("large"))
        .unwrap()
        .write_all_at(b"external", 1_000_000)
        .unwrap();
    let status = rig.finish_save(job);
    assert_eq!(status.error, "Stale");
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (2, 1));
    let mut prefix = [0; 5];
    std::fs::File::open(rig.dir.0.join("large"))
        .unwrap()
        .read_exact_at(&mut prefix, 0)
        .unwrap();
    assert_eq!(&prefix, b"start");
    rig.ok(Op::Close { h: job });
}

#[test]
fn cancelling_a_large_save_releases_its_retained_snapshot_budget() {
    let rig = Rig::with_limit("large-save-release-budget", 400_000);
    let (_buffer, h) = rig.large();
    let job = rig.start_save(h, 1);
    let insert = |value| {
        vec![bytes::Edit { at: 10, len: 0, bytes: vec![value; 65_000] }]
    };
    assert_eq!(
        raw_replace(&rig, h, 1, insert(1)),
        Reply::ok(Out::Bytes(encode(&2_u64)))
    );
    assert_eq!(raw_replace(&rig, h, 2, insert(2)), Reply::err(Error::NoSpace));
    assert_eq!(rig.raw_read(h, 2, 10, 3), [1; 3]);
    rig.ok(Op::Close { h: job });
    assert_eq!(
        raw_replace(&rig, h, 2, insert(2)),
        Reply::ok(Out::Bytes(encode(&3_u64)))
    );
    assert_eq!(rig.raw_read(h, 3, 10, 3), [2; 3]);
    assert_eq!(rig.raw_read(h, 3, 65_010, 3), [1; 3]);
}

mod refresh;

#[test]
fn adopting_a_closed_buffers_source_preserves_its_history_as_a_scratch() {
    let rig = Rig::new("adopt-closed");
    let target = rig.file("note", b"old\n");
    let previous = rig.buffer(target);
    let old = rig.open(previous, Rights::READ | Rights::WRITE);
    let other = rig.open(previous, Rights::READ);
    rig.ok(Op::Close { h: old });
    let draft = rig.new_buffer();
    let (h, _) = rig.watch(draft);
    assert_eq!(rig.replace(h, 0, 0, "new\n"), DONE);
    assert_eq!(rig.save_as(h, target), DONE);
    assert_eq!(rig.buffer(target), previous, "one reader still holds it");
    rig.ok(Op::Close { h: other });
    assert_eq!(rig.save_as(h, target), DONE);
    assert_eq!(rig.buffer(target), draft);
    assert_eq!(rig.read(previous), b"old\n");
    let old = rig.open(previous, Rights::READ | Rights::WRITE);
    assert_eq!(rig.save(old), Reply::err(Error::Invalid));
    assert_eq!(rig.disk("note"), b"new\n");
}
