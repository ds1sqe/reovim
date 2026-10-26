//! Two links on one Kernel, where the Client on one serves what the
//! remote on the other asks of `/session/<id>/client/<cid>/self`: the
//! rows the mirror makes, what costs a message and what does not, the
//! bound on a Client that answers nothing, and the link's end.

mod common;

use std::collections::BTreeMap;

use common::tick;
use reovim_kernel_interface::wire::{Message, decode, encode};
use reovim_kernel_interface::{
    Decl, Error, Event, Flags, Handle, Info, Kind, Method, Op, Out, Outcome,
    Rd, Reply, Rights, Token, Ty,
};
use reovim_kernel_runtime::{Connection, Heap, Kernel, Limits, NoLoader, ROOT};

/// The Client's own rd space, above every id the server hands out.
const BASE: u64 = 1 << 63;
const SELF: Rd = Rd(BASE);
const DEV: Rd = Rd(BASE + 1);
const CWD: Rd = Rd(BASE + 2);
const MODE: Rd = Rd(BASE + 3);
/// A cell the Client has and lists under nothing until it registers
/// it: what a name that came looks like.
const MORE: Rd = Rd(BASE + 4);
const DECL_CELL: Rd = Rd(BASE + 5);

/// One node of the Client's own tree.
struct Node {
    name: &'static str,
    flags: Flags,
    children: Vec<Rd>,
    /// What a whole read of it answers.
    bytes: &'static [u8],
}

/// `/self` with one Container and two cells: the smallest tree with a
/// name to walk to, a listing to take and bytes to read.
fn node(rd: Rd) -> Result<Node, Error> {
    let dir = Flags::READ.union(Flags::CONTAINER);
    let cell = Flags::READ;
    let (name, flags, children, bytes): (_, _, Vec<Rd>, &[u8]) = match rd {
        SELF => ("self", dir, vec![DEV, MODE], b""),
        DEV => ("dev", dir, vec![CWD], b""),
        CWD => ("cwd", cell, Vec::new(), b"/tmp"),
        MODE => ("mode", cell, Vec::new(), b"normal"),
        MORE => ("more", cell, Vec::new(), b"more"),
        _ => return Err(Error::Invalid),
    };
    Ok(Node { name, flags, children, bytes })
}

/// One end of a link: its `Connection`, the sequence it counts and its
/// own place in the Kernel's event ring.
#[derive(Default)]
struct Side {
    link: Connection,
    seq: u64,
    cursor: u64,
}

impl Side {
    /// One `Op::Since` on this side's own cursor: the events on the
    /// rds it watches, and the ops the server asks it to serve.
    fn since(&mut self, kernel: &Kernel) -> (Vec<Event>, Vec<(Token, Op)>) {
        let op = Op::Since { cursor: self.cursor };
        match self.request(kernel, op) {
            Reply::Ready(Ok(Out::Events { events, cursor, serve })) => {
                self.cursor = cursor;
                (events, serve)
            }
            other => panic!("not events: {other:?}"),
        }
    }

    /// `Connect` on a Session of its own; the client rd it was given.
    fn connect(&mut self, kernel: &Kernel) -> Rd {
        let connect =
            Message::Connect { credential: Vec::new(), session: None };
        match self.send(kernel, &connect) {
            Reply::Ready(Ok(Out::Rds(ids))) => ids[1],
            other => panic!("connect: {other:?}"),
        }
    }

    fn request(&mut self, kernel: &Kernel, op: Op) -> Reply<Out> {
        self.send(kernel, &Message::Request(op))
    }

    fn send(&mut self, kernel: &Kernel, message: &Message) -> Reply<Out> {
        self.seq += 1;
        let bytes = encode(self.seq, message);
        let answer =
            self.link.handle(kernel, &bytes, &mut NoLoader).expect("a reply");
        match decode(&answer) {
            Some((at, Message::Reply(reply))) if at == self.seq => reply,
            other => panic!("not the reply to {}: {other:?}", self.seq),
        }
    }
}

/// The Client's half, scripted: the tree above, the handles open on it
/// and the ops the server has asked it to run.
#[derive(Default)]
struct Client {
    side: Side,
    /// Every op the server has asked of it, in order.
    asked: Vec<Op>,
    handles: BTreeMap<Handle, Rd>,
    next_handle: u64,
    /// The rds it unregistered, which it answers nothing for and lists
    /// no more, as the Host's own tree does.
    gone: Vec<Rd>,
    /// The rds it registered since, each under its parent, which it
    /// lists and finds from then on.
    added: Vec<(Rd, Rd)>,
    declaration: Option<Decl>,
    decl_bytes: Vec<u8>,
    chunk: Option<usize>,
    call_output: Vec<u8>,
    parents: BTreeMap<Rd, Rd>,
}

impl Client {
    /// One turn of this Client's own loop: the `Since` that brings
    /// over what the server asks of it, and those ops run and
    /// answered. How many were run.
    fn turn(&mut self, kernel: &Kernel) -> usize {
        let (_, serve) = self.side.since(kernel);
        for (token, op) in &serve {
            let outcome = self.run(op.clone());
            let done = Op::Done { token: *token, outcome };
            let answer = self.side.request(kernel, done);
            assert_eq!(answer, Reply::ok(Out::Unit), "{op:?}");
        }
        serve.len()
    }

    /// The Client says one of its own rds changed, which is
    /// `Calls::changed` as it goes out.
    fn changed(&mut self, kernel: &Kernel, rd: Rd, kind: Kind) -> Reply<Out> {
        self.side.request(kernel, Op::Changed { rd, kind })
    }

    /// The Client takes `rd` and what is under it out and says so,
    /// which is `Calls::unregister` as it goes out: one `Gone` on the
    /// rd, whatever stands below it.
    fn unregister(&mut self, kernel: &Kernel, rd: Rd) -> Reply<Out> {
        self.gone.push(rd);
        self.changed(kernel, rd, Kind::Gone)
    }

    /// The Client registers `rd` under `parent` and says so, which is
    /// `Calls::register` as it goes out: one `Create` on the parent.
    fn register(&mut self, kernel: &Kernel, parent: Rd, rd: Rd) -> Reply<Out> {
        self.added.push((parent, rd));
        self.changed(kernel, parent, Kind::Create)
    }

    /// The node at `rd` as this Client holds it now: none for one it
    /// took out, and a listing without the ones it took out and with
    /// the ones it registered since.
    fn node(&self, rd: Rd) -> Result<Node, Error> {
        if self.gone.contains(&rd) {
            return Err(Error::Invalid);
        }
        let mut node = node(rd)?;
        node.children.retain(|child| !self.gone.contains(child));
        let under = self.added.iter().filter(|(at, _)| *at == rd);
        node.children.extend(under.map(|(_, child)| *child));
        Ok(node)
    }

    /// The root's `self` is the one name known without a lookup; every
    /// other is a child of the node it is asked under, as this Client
    /// holds it now.
    fn found(&self, rd: Rd, name: &str) -> Outcome {
        if rd == Rd(2)
            && self
                .declaration
                .as_ref()
                .is_some_and(|decl| name == format!("{:016x}", decl.hash().0))
        {
            return Ok(Out::Rd(DECL_CELL));
        }
        if rd == ROOT && name == "self" {
            return Ok(Out::Rd(SELF));
        }
        let named = |child: &Rd| node(*child).is_ok_and(|n| n.name == name);
        let found = self.node(rd)?.children.into_iter().find(named);
        found.map(Out::Rd).ok_or(Error::Invalid)
    }

    /// How many ops it has been asked, which a case snapshots around
    /// what it says costs none.
    const fn served(&self) -> usize {
        self.asked.len()
    }

    /// The ops asked since `from`, which [`Self::served`] gave, named
    /// by their variant and in order: what a case counts them by.
    fn since(&self, from: usize) -> String {
        let named = |op: &Op| {
            let shown = format!("{op:?}");
            shown.split(' ').next().unwrap_or_default().to_string()
        };
        self.asked[from..].iter().map(named).collect::<Vec<_>>().join(" ")
    }

    /// One op of the server's, run on this Client's own tree.
    fn run(&mut self, op: Op) -> Outcome {
        self.asked.push(op.clone());
        match op {
            Op::Lookup { rd, name } => self.found(rd, &name),
            Op::Children { rd } => Ok(Out::Rds(self.node(rd)?.children)),
            Op::Info { rd } => self.metadata(rd).map(Out::Info),
            Op::Open { rd, .. } => Ok(Out::Handle(self.opened(rd)?)),
            Op::Call { h, .. } => {
                self.handles.get(&h).ok_or(Error::Invalid)?;
                Ok(Out::Bytes(self.call_output.clone()))
            }
            Op::Parent { rd } => self.parent(rd).map(Out::Rd),
            Op::Read { h, at, len } => self.read(h, at, len),
            // A watch is on a handle this Client gave; the close that
            // ends it is the whole of the dropping.
            Op::Watch { h, .. } => {
                let held = self.handles.contains_key(&h);
                held.then_some(Out::Unit).ok_or(Error::Invalid)
            }
            Op::Close { h } => {
                self.handles.remove(&h);
                Ok(Out::Unit)
            }
            _ => Err(Error::Unsupported),
        }
    }

    fn opened(&mut self, rd: Rd) -> Result<Handle, Error> {
        if rd != DECL_CELL {
            self.node(rd)?;
        }
        self.next_handle += 1;
        let h = Handle(BASE + self.next_handle);
        self.handles.insert(h, rd);
        Ok(h)
    }

    fn read(&self, h: Handle, at: u64, len: u32) -> Outcome {
        let rd = *self.handles.get(&h).ok_or(Error::Invalid)?;
        let bytes = if rd == DECL_CELL {
            self.decl_bytes.as_slice()
        } else {
            node(rd)?.bytes
        };
        let at = usize::try_from(at).unwrap_or(usize::MAX).min(bytes.len());
        let len = self.chunk.unwrap_or(len as usize).min(len as usize);
        let end = at.saturating_add(len).min(bytes.len());
        Ok(Out::Bytes(bytes[at..end].to_vec()))
    }

    fn metadata(&self, rd: Rd) -> Result<Info, Error> {
        if self.parents.contains_key(&rd) && node(rd).is_err() {
            return Ok(Info {
                name: None,
                flags: Flags::READ.union(Flags::CONTAINER),
                ctime: 0,
                mtime: 0,
                atime: 0,
                apis: vec![],
            });
        }
        self.node(rd)?;
        let mut info = info(rd)?;
        if rd == MODE {
            info.apis = self.declaration.iter().map(Decl::hash).collect();
        }
        Ok(info)
    }

    fn parent(&self, rd: Rd) -> Result<Rd, Error> {
        if let Some(parent) = self.parents.get(&rd) {
            return Ok(*parent);
        }
        match rd {
            MORE | CWD => Ok(DEV),
            DEV | MODE => Ok(SELF),
            SELF => Ok(ROOT),
            _ => Err(Error::Gone),
        }
    }
}

fn info(rd: Rd) -> Result<Info, Error> {
    let node = node(rd)?;
    Ok(Info {
        name: Some(node.name.to_string()),
        flags: node.flags,
        ctime: 1,
        mtime: 2,
        atime: 3,
        apis: Vec::new(),
    })
}

/// One Kernel with a Client on one link and a remote on another.
struct Rig {
    kernel: Kernel,
    client: Client,
    remote: Side,
    /// The client rd of the Client's link, under which its `/self`
    /// stands.
    at: Rd,
}

impl Rig {
    /// Both links connected and nothing served yet, so the mirror
    /// holds its root row and no rd of the Client's.
    fn fresh() -> Self {
        let kernel = Kernel::new(tick, Heap::default, Limits::default());
        let mut client = Client::default();
        let at = client.side.connect(&kernel);
        let mut remote = Side::default();
        remote.connect(&kernel);
        Self { kernel, client, remote, at }
    }

    /// The same, the Client turned once so the mirror knows the rd its
    /// one forwarded lookup finds.
    fn new() -> Self {
        let mut rig = Self::fresh();
        assert_eq!(rig.client.turn(&rig.kernel), 1, "the one forwarded lookup");
        rig
    }

    /// The rig's own remote's op, waited out.
    fn ask(&mut self, op: Op) -> Outcome {
        let Self { kernel, client, remote, .. } = self;
        ask_on(kernel, client, remote, op)
    }

    fn waited(&mut self, token: Token) -> Outcome {
        let Self { kernel, client, remote, .. } = self;
        waited_on(kernel, client, remote, token)
    }

    /// Another remote's op, waited out as the rig's own is.
    fn by(&mut self, side: &mut Side, op: Op) -> Outcome {
        let Self { kernel, client, .. } = self;
        ask_on(kernel, client, side, op)
    }

    /// A second remote on a link of its own, connected: what says that
    /// two watchers of one mirrored rd cost the Client one watch.
    fn other(&self) -> Side {
        let mut side = Side::default();
        side.connect(&self.kernel);
        side
    }

    /// The rig's own remote's handle on `rd`.
    fn opened(&mut self, rd: Rd) -> Handle {
        handle(self.ask(Op::Open { rd, rights: Rights::READ }))
    }

    fn rd(&mut self, op: Op) -> Rd {
        match self.ask(op) {
            Ok(Out::Rd(rd)) => rd,
            other => panic!("not an rd: {other:?}"),
        }
    }

    fn lookup(&mut self, rd: Rd, name: &str) -> Rd {
        self.rd(Op::Lookup { rd, name: name.to_string() })
    }

    fn rds(&mut self, rd: Rd) -> Vec<Rd> {
        match self.ask(Op::Children { rd }) {
            Ok(Out::Rds(rds)) => rds,
            other => panic!("not rds: {other:?}"),
        }
    }

    /// The names of `rds`, from the Kernel's own table.
    fn names(&mut self, rds: &[Rd]) -> Vec<String> {
        rds.iter().map(|rd| self.name(*rd)).collect()
    }

    fn name(&mut self, rd: Rd) -> String {
        match self.ask(Op::Info { rd }) {
            Ok(Out::Info(info)) => info.name.unwrap_or_default(),
            other => panic!("not info: {other:?}"),
        }
    }

    /// `/self` of the Client on the other link, which is one row of
    /// the Kernel's own table and costs no message.
    fn root(&mut self) -> Rd {
        self.lookup(self.at, "self")
    }

    /// A handle of `side`'s on the mirrored `rd`, watching it, with
    /// its cursor at the head: nothing the ring held before the watch
    /// is this watcher's to hear, as a following run places its own.
    fn watch(&mut self, side: &mut Side, rd: Rd) -> Handle {
        let h = handle(self.by(side, Op::Open { rd, rights: Rights::READ }));
        assert_eq!(self.by(side, Op::Watch { h, on: true }), Ok(Out::Unit));
        side.since(&self.kernel);
        h
    }

    /// The Client turned until it is asked nothing, which is what a
    /// forwarded watch's two ticks want.
    fn settled(&mut self) {
        while self.client.turn(&self.kernel) != 0 {}
    }
}

/// The handle an `Op::Open` answered.
fn handle(outcome: Outcome) -> Handle {
    match outcome {
        Ok(Out::Handle(h)) => h,
        other => panic!("not a handle: {other:?}"),
    }
}

/// `side`'s op, waited out: the Client turns until the token it was
/// given is answered.
fn ask_on(
    kernel: &Kernel,
    client: &mut Client,
    side: &mut Side,
    op: Op,
) -> Outcome {
    match side.request(kernel, op) {
        Reply::Ready(outcome) => outcome,
        Reply::Pending(token) => waited_on(kernel, client, side, token),
    }
}

fn waited_on(
    kernel: &Kernel,
    client: &mut Client,
    side: &mut Side,
    token: Token,
) -> Outcome {
    for _ in 0..256 {
        client.turn(kernel);
        match side.request(kernel, Op::Ask { token }) {
            Reply::Ready(outcome) => return outcome,
            Reply::Pending(again) => assert_eq!(again, token),
        }
    }
    panic!("Client did not complete its operation")
}

#[test]
fn a_remote_walks_a_clients_self_and_reads_a_cell() {
    let mut rig = Rig::new();
    let root = rig.root();
    let dev = rig.lookup(root, "dev");
    let cwd = rig.lookup(dev, "cwd");
    let h = rig.opened(cwd);
    let read = Op::Read { h, at: 0, len: 64 };
    assert_eq!(rig.ask(read), Ok(Out::Bytes(b"/tmp".to_vec())));
    assert_eq!(rig.ask(Op::Close { h }), Ok(Out::Unit));

    // The row is the Client's own name and flags, and a listing of the
    // mirror is what the Client lists.
    let listed = rig.rds(root);
    assert_eq!(rig.names(&listed), vec!["dev", "mode"]);
    match rig.ask(Op::Info { rd: cwd }) {
        Ok(Out::Info(info)) => assert_eq!(info.flags, Flags::READ),
        other => panic!("not info: {other:?}"),
    }
    // A name the Client does not have is what the Client says it is.
    let missing = Op::Lookup { rd: dev, name: "nothing".to_string() };
    assert_eq!(rig.ask(missing), Err(Error::Invalid));
}

#[test]
fn an_op_made_before_the_mirror_has_its_root_waits_for_it() {
    let mut rig = Rig::fresh();
    let root = rig.root();
    let op = Op::Lookup { rd: root, name: "dev".to_string() };
    let Reply::Pending(token) = rig.remote.request(&rig.kernel, op) else {
        panic!("the lookup waits on the Client")
    };
    // Nothing of it crosses until the Client has said where `/self`
    // is; the job waits in the queue rather than being lost or
    // refused, and the answer is the row it then makes.
    assert_eq!(rig.client.turn(&rig.kernel), 1, "the forwarded lookup alone");
    let dev = rig.waited(token);
    assert_eq!(dev, Ok(Out::Rd(rig.lookup(root, "dev"))));
}

#[test]
fn metadata_of_a_mirrored_rd_costs_no_message() {
    let mut rig = Rig::new();
    let root = rig.root();
    let dev = rig.lookup(root, "dev");
    let cwd = rig.lookup(dev, "cwd");
    rig.rds(dev);

    // Everything the Kernel answers from its own table: the served
    // count stands still across all of it, and so does a lookup of a
    // name the mirror already holds.
    let served = rig.client.served();
    assert_eq!(rig.rds(dev), vec![cwd]);
    assert_eq!(rig.rd(Op::Parent { rd: cwd }), dev);
    assert_eq!(rig.lookup(dev, "cwd"), cwd);
    match rig.ask(Op::Info { rd: dev }) {
        Ok(Out::Info(info)) => assert_eq!(info.name.as_deref(), Some("dev")),
        other => panic!("not info: {other:?}"),
    }
    assert_eq!(rig.client.served(), served, "the Client was asked");
}

#[test]
fn a_client_rd_holds_capability_heard_and_self() {
    let mut rig = Rig::new();
    let served = rig.client.served();
    let children = rig.rds(rig.at);
    assert_eq!(rig.names(&children), vec!["capability", "heard", "self"]);
    assert_eq!(rig.client.served(), served, "a listing of it crosses nothing");

    // The Driver that stands for a Client is no Module: `/module`
    // holds no row for it and `unload` never finds its name.
    let modules = rig.lookup(ROOT, "module");
    assert_eq!(rig.rds(modules), Vec::new());
    let name = format!("client:{}", rig.at.0);
    assert_eq!(rig.kernel.unload(&name), Err(Error::Invalid));
}

#[test]
fn a_client_that_answers_nothing_is_busy_past_the_queue() {
    let mut rig = Rig::new();
    let root = rig.root();
    for at in 0..64 {
        let op = Op::Lookup { rd: root, name: format!("n{at}") };
        let reply = rig.remote.request(&rig.kernel, op);
        assert!(matches!(reply, Reply::Pending(_)), "{at}: {reply:?}");
    }
    let over = Op::Lookup { rd: root, name: "n64".to_string() };
    let reply = rig.remote.request(&rig.kernel, over);
    assert_eq!(reply, Reply::err(Error::Busy), "the queue is the bound");

    let repeated = encode(
        rig.remote.seq,
        &Message::Request(Op::Lookup { rd: root, name: "n64".into() }),
    );
    let bytes =
        rig.remote.link.handle(&rig.kernel, &repeated, &mut NoLoader).unwrap();
    assert_eq!(
        decode(&bytes).unwrap().1,
        Message::Reply(Reply::err(Error::Busy)),
        "pressure refusal replays"
    );

    // The queue is what the ops are in, not what they were: once the
    // Client has answered them there is room again.
    rig.client.turn(&rig.kernel);
    let again = Op::Lookup { rd: root, name: "n64".to_string() };
    let reply = rig.remote.request(&rig.kernel, again);
    assert!(matches!(reply, Reply::Pending(_)), "{reply:?}");
}

#[test]
fn the_links_end_cancels_what_waits_and_takes_the_rows_with_it() {
    let mut rig = Rig::new();
    let root = rig.root();
    let mode = rig.lookup(root, "mode");
    let h = rig.opened(mode);
    let read = Op::Read { h, at: 0, len: 8 };
    let Reply::Pending(token) = rig.remote.request(&rig.kernel, read) else {
        panic!("the read waits on the Client")
    };

    rig.client.side.link.end(&rig.kernel);
    let ask = rig.remote.request(&rig.kernel, Op::Ask { token });
    assert_eq!(ask, Reply::err(Error::Cancelled), "nobody is left to answer");
    let read = Op::Read { h, at: 0, len: 8 };
    assert_eq!(rig.ask(read), Err(Error::Gone), "the rd went with the link");
    assert_eq!(rig.ask(Op::Info { rd: root }), Err(Error::Invalid));
    assert_eq!(rig.ask(Op::Info { rd: rig.at }), Err(Error::Invalid));
}

/// The kinds of `side`'s events on `rd` since it last looked.
fn kinds(kernel: &Kernel, side: &mut Side, rd: Rd) -> Vec<Kind> {
    let (events, _) = side.since(kernel);
    events.iter().filter(|e| e.rd == rd).map(|e| e.kind).collect()
}

/// A rig whose Client's `mode` cell one remote watches, with the
/// forwarded watch live and nothing left to serve: the rig, that
/// remote, the mirrored rd and the remote's own handle on it.
fn watching() -> (Rig, Side, Rd, Handle) {
    let mut rig = Rig::new();
    let root = rig.root();
    let mode = rig.lookup(root, "mode");
    let mut side = rig.other();
    let h = rig.watch(&mut side, mode);
    rig.settled();
    (rig, side, mode, h)
}

#[test]
fn a_watch_costs_the_client_one_open_and_one_watch_however_many_hold_it() {
    let mut rig = Rig::new();
    let root = rig.root();
    let mode = rig.lookup(root, "mode");
    let mut first = rig.other();

    // The remote's own open is forwarded; what the watch adds is the
    // proxy's own handle and the watch behind it, two ticks and no
    // more, which nobody waits on.
    let at = rig.client.served();
    let h = rig.watch(&mut first, mode);
    rig.settled();
    assert_eq!(rig.client.since(at), "Open Open Watch", "the remote's own");

    // A second remote on the same rd is the same one handle.
    let mut second = rig.other();
    let at = rig.client.served();
    let other = rig.watch(&mut second, mode);
    rig.settled();
    assert_eq!(rig.client.since(at), "Open", "its own open and no watch");

    // One `Op::Changed` from the Client, on the Client's own rd, is an
    // event on the mirrored rd for both of them.
    let said = rig.client.changed(&rig.kernel, MODE, Kind::Modify);
    assert_eq!(said, Reply::ok(Out::Unit));
    assert_eq!(kinds(&rig.kernel, &mut first, mode), vec![Kind::Modify]);
    assert_eq!(kinds(&rig.kernel, &mut second, mode), vec![Kind::Modify]);

    // The first to leave takes nothing with it; the last takes the
    // proxy's handle, and a change after that reaches nobody.
    let at = rig.client.served();
    let off = Op::Watch { h, on: false };
    assert_eq!(rig.by(&mut first, off), Ok(Out::Unit));
    rig.settled();
    assert_eq!(rig.client.since(at), "", "one watcher is left");
    let off = Op::Watch { h: other, on: false };
    assert_eq!(rig.by(&mut second, off), Ok(Out::Unit));
    rig.settled();
    assert_eq!(rig.client.since(at), "Close", "the proxy's own handle");
    let _ = rig.client.changed(&rig.kernel, MODE, Kind::Modify);
    assert_eq!(kinds(&rig.kernel, &mut first, mode), Vec::new());
}

#[test]
fn a_second_watch_off_leaves_another_handles_watch_alone() {
    let mut rig = Rig::new();
    let root = rig.root();
    let mode = rig.lookup(root, "mode");
    let mut first = rig.other();
    let mut second = rig.other();
    let h = rig.watch(&mut first, mode);
    rig.watch(&mut second, mode);
    rig.settled();

    // The same `off` twice is one unwatch: the hint follows the slot's
    // own state, so the second says nothing and the count the proxy
    // keeps still holds the watcher that is left.
    let at = rig.client.served();
    for _ in 0..2 {
        let off = Op::Watch { h, on: false };
        assert_eq!(rig.by(&mut first, off), Ok(Out::Unit));
        rig.settled();
    }
    assert_eq!(rig.client.since(at), "", "one watcher is left");
}

#[test]
fn a_second_watch_on_costs_nothing_and_the_close_still_ends_it() {
    let (mut rig, mut remote, _, h) = watching();

    // A slot that watches already is told nothing, so the count does
    // not climb past the one handle and the close that ends the watch
    // brings it back to none.
    let at = rig.client.served();
    let on = Op::Watch { h, on: true };
    assert_eq!(rig.by(&mut remote, on), Ok(Out::Unit));
    rig.settled();
    assert_eq!(rig.client.since(at), "", "the slot watched already");
    assert_eq!(rig.by(&mut remote, Op::Close { h }), Ok(Out::Unit));
    rig.settled();
    let both = "Close Close";
    assert_eq!(rig.client.since(at), both, "the remote's and the proxy's");
}

#[test]
fn a_watch_flipped_while_its_open_is_in_flight_queues_nothing_more() {
    let mut rig = Rig::new();
    let root = rig.root();
    let mode = rig.lookup(root, "mode");
    let mut side = rig.other();
    let open = Op::Open { rd: mode, rights: Rights::READ };
    let h = handle(rig.by(&mut side, open));

    // The row holds what is wanted and makes its op once: a remote
    // that never lets the Client answer flips the watch as often as it
    // likes and the queue does not grow with it.
    let at = rig.client.served();
    for on in [true, false, true, false, true, false] {
        assert_eq!(rig.by(&mut side, Op::Watch { h, on }), Ok(Out::Unit));
    }
    rig.settled();
    let both = "Open Close";
    assert_eq!(rig.client.since(at), both, "the open and its own close");
}

#[test]
fn a_watch_whose_open_the_client_refuses_leaves_the_rd_to_the_next() {
    let mut rig = Rig::new();
    let root = rig.root();
    let mode = rig.lookup(root, "mode");
    let mut side = rig.other();
    let open = Op::Open { rd: mode, rights: Rights::READ };
    let h = handle(rig.by(&mut side, open));
    assert_eq!(rig.by(&mut side, Op::Watch { h, on: true }), Ok(Out::Unit));

    // The Client refuses the proxy's own `open`, by hand: the row has
    // no handle and never will.
    let (_, serve) = rig.client.side.since(&rig.kernel);
    let [(own, Op::Open { .. })] = serve.as_slice() else {
        panic!("not the watch's open alone: {serve:?}")
    };
    let done = Op::Done { token: *own, outcome: Err(Error::Denied) };
    let answered = rig.client.side.request(&rig.kernel, done);
    assert_eq!(answered, Reply::ok(Out::Unit));

    // A later watcher of the same rd costs the `Open` it should: the
    // refusal took the row with it rather than standing in the way of
    // every watch of this rd for ever.
    let mut other = rig.other();
    let at = rig.client.served();
    let open = Op::Open { rd: mode, rights: Rights::READ };
    let second = handle(rig.by(&mut other, open));
    let on = Op::Watch { h: second, on: true };
    assert_eq!(rig.by(&mut other, on), Ok(Out::Unit));
    rig.settled();
    let all = "Open Open Watch";
    assert_eq!(rig.client.since(at), all, "the remote's and the proxy's");
}

#[test]
fn a_close_past_the_queue_still_reaches_the_client() {
    let mut rig = Rig::new();
    let root = rig.root();
    let mode = rig.lookup(root, "mode");
    let h = rig.opened(mode);
    for at in 0..64 {
        let op = Op::Lookup { rd: root, name: format!("n{at}") };
        let reply = rig.remote.request(&rig.kernel, op);
        assert!(matches!(reply, Reply::Pending(_)), "{at}: {reply:?}");
    }
    let over = Op::Lookup { rd: root, name: "n64".to_string() };
    assert_eq!(rig.remote.request(&rig.kernel, over), Reply::err(Error::Busy));

    // The handle is gone at the Kernel, so its close is not one of the
    // ops the bound refuses: dropping it would leave a handle at the
    // Client for ever and no record of it anywhere.
    let close = rig.remote.request(&rig.kernel, Op::Close { h });
    assert_eq!(close, Reply::ok(Out::Unit));
    let at = rig.client.served();
    rig.settled();
    let asked = rig.client.since(at);
    assert!(asked.split(' ').any(|op| op == "Close"), "{asked}");
}

#[test]
fn an_answer_of_a_shape_the_op_never_promises_is_invalid() {
    let mut rig = Rig::new();
    let root = rig.root();
    let dev = rig.lookup(root, "dev");
    let cwd = rig.lookup(dev, "cwd");
    let h = rig.opened(cwd);
    let read = Op::Read { h, at: 0, len: 4 };
    let Reply::Pending(token) = rig.remote.request(&rig.kernel, read) else {
        panic!("the read waits on the Client")
    };

    // A Client may answer with anything; what is not the shape the op
    // promises is no answer to it, and the caller hears so rather than
    // a handle out of a read.
    let (_, serve) = rig.client.side.since(&rig.kernel);
    let [(own, Op::Read { .. })] = serve.as_slice() else {
        panic!("not the read alone: {serve:?}")
    };
    let done = Op::Done { token: *own, outcome: Ok(Out::Handle(Handle(7))) };
    let answered = rig.client.side.request(&rig.kernel, done);
    assert_eq!(answered, Reply::ok(Out::Unit));
    let ask = rig.remote.request(&rig.kernel, Op::Ask { token });
    assert_eq!(ask, Reply::Ready(Err(Error::Invalid)));
}

#[test]
fn a_remote_that_closes_without_unwatching_drops_the_forwarded_watch() {
    let (mut rig, mut remote, _, h) = watching();

    // `dispatch::close` tells the Driver of the unwatch a close
    // implies, so the count reaches zero this way too and the Client
    // is not left sending a message a frame for ever.
    let at = rig.client.served();
    assert_eq!(rig.by(&mut remote, Op::Close { h }), Ok(Out::Unit));
    rig.settled();
    let both = "Close Close";
    assert_eq!(rig.client.since(at), both, "the remote's and the proxy's");
}

#[test]
fn a_change_the_mirror_cannot_place_is_answered_and_dropped() {
    let (mut rig, mut remote, mode, _) = watching();

    // A Client may say anything and the Kernel believes none of it: a
    // kind the mirror does not place, and an rd the mirror has no row
    // for, are answered `Unit` and change nothing.
    for kind in [Kind::Delete, Kind::Move] {
        let said = rig.client.changed(&rig.kernel, MODE, kind);
        assert_eq!(said, Reply::ok(Out::Unit), "{kind:?}");
    }
    for kind in [Kind::Modify, Kind::Create, Kind::Gone] {
        let stranger = rig.client.changed(&rig.kernel, Rd(BASE + 99), kind);
        assert_eq!(stranger, Reply::ok(Out::Unit), "{kind:?}");
    }
    assert_eq!(kinds(&rig.kernel, &mut remote, mode), Vec::new());

    // `/sys/info/watchers` counts the Kernel's own watch table, where
    // the remote's watch stands; the proxy's watch at the Client is
    // the Client's and is counted nowhere, so the two do not double.
    let sys = rig.lookup(ROOT, "sys");
    let facts = rig.lookup(sys, "info");
    let counted = rig.lookup(facts, "watchers");
    let read = Op::Read { h: rig.opened(counted), at: 0, len: 16 };
    assert_eq!(rig.ask(read), Ok(Out::Bytes(b"1".to_vec())));
}

#[test]
fn a_row_the_client_unregisters_goes_from_the_mirror_with_its_subtree() {
    let mut rig = Rig::new();
    let root = rig.root();
    let listed = rig.rds(root);
    assert_eq!(rig.names(&listed), vec!["dev", "mode"]);
    let (dev, mode) = (listed[0], listed[1]);
    let cwd = rig.lookup(dev, "cwd");
    let mut side = rig.other();
    let watching = rig.watch(&mut side, mode);
    rig.settled();
    let h = rig.opened(mode);

    // The Client takes `mode` out and says so, as `Calls::unregister`
    // does: the listing the Kernel answers from its table is one
    // shorter, whoever watched the row hears `Gone`, and every op on
    // the old rd is what the Kernel says of an rd it no longer holds,
    // with nothing forwarded to the Client for it.
    let said = rig.client.unregister(&rig.kernel, MODE);
    assert_eq!(said, Reply::ok(Out::Unit));
    let served = rig.client.served();
    assert_eq!(rig.rds(root), vec![dev], "the listing is one shorter");
    assert_eq!(kinds(&rig.kernel, &mut side, mode), vec![Kind::Gone]);
    assert_eq!(rig.ask(Op::Info { rd: mode }), Err(Error::Invalid));
    let open = Op::Open { rd: mode, rights: Rights::READ };
    assert_eq!(rig.ask(open), Err(Error::Invalid));
    assert_eq!(rig.ask(Op::Children { rd: mode }), Err(Error::Invalid));
    let read = Op::Read { h, at: 0, len: 8 };
    assert_eq!(rig.ask(read), Err(Error::Gone), "the handle's rd went");
    assert_eq!(rig.client.served(), served, "the Client was asked");

    // A name the Client has is found again as ever: the mirror is not
    // told a name that came, so it asks.
    assert_eq!(rig.lookup(root, "dev"), dev, "a row that stands is found");
    assert_eq!(rig.client.served(), served, "a held name costs nothing");

    // A Container goes with what stands under it: one `Gone` on `dev`
    // takes `cwd` with it, and the Client is asked nothing for either.
    let said = rig.client.unregister(&rig.kernel, DEV);
    assert_eq!(said, Reply::ok(Out::Unit));
    assert_eq!(rig.rds(root), Vec::new(), "nothing is left to list");
    assert_eq!(rig.ask(Op::Info { rd: cwd }), Err(Error::Invalid));
    assert_eq!(rig.ask(Op::Info { rd: dev }), Err(Error::Invalid));
    assert_eq!(rig.client.served(), served, "the Client was asked");

    // The watcher's close still ends the forwarded watch: the proxy's
    // own handle at the Client is closed with the remote's.
    let at = rig.client.served();
    let close = Op::Close { h: watching };
    assert_eq!(rig.by(&mut side, close), Ok(Out::Unit));
    rig.settled();
    let both = "Close Close";
    assert_eq!(rig.client.since(at), both, "the remote's and the proxy's");
}

#[test]
fn an_op_queued_on_a_row_that_goes_answers_gone_and_holds_up_nothing() {
    let mut rig = Rig::new();
    let root = rig.root();
    let listed = rig.rds(root);
    let (dev, mode) = (listed[0], listed[1]);

    // An open of `mode` waits on the Client; before the Client turns,
    // the row goes. The caller hears `Gone` rather than waiting for
    // ever, and what was queued behind it goes out as it should.
    let open = Op::Open { rd: mode, rights: Rights::READ };
    let Reply::Pending(token) = rig.remote.request(&rig.kernel, open) else {
        panic!("the open waits on the Client")
    };
    let lookup = Op::Lookup { rd: dev, name: "cwd".to_string() };
    let Reply::Pending(behind) = rig.remote.request(&rig.kernel, lookup) else {
        panic!("the lookup waits on the Client")
    };
    let said = rig.client.unregister(&rig.kernel, MODE);
    assert_eq!(said, Reply::ok(Out::Unit));
    let ask = rig.remote.request(&rig.kernel, Op::Ask { token });
    assert_eq!(ask, Reply::Ready(Err(Error::Gone)), "the row went");
    let at = rig.client.served();
    let cwd = rig.waited(behind);
    assert!(matches!(cwd, Ok(Out::Rd(_))), "{cwd:?}");
    assert_eq!(rig.client.since(at), "Lookup Info", "the one behind it");
}

#[test]
fn a_row_the_client_registers_after_a_listing_reaches_the_next_listing() {
    let mut rig = Rig::new();
    let root = rig.root();
    let dev = rig.lookup(root, "dev");
    let listed = rig.rds(dev);
    assert_eq!(rig.names(&listed), vec!["cwd"]);
    let cwd = listed[0];

    // The Client registers `more` under `dev` and says so, as
    // `Calls::register` does: one `Create` on the parent. The next
    // listing asks the Client again and is one longer; the row that
    // stood keeps its rd and costs no message, the one that came is
    // shaped, and an op on it is forwarded as on any other.
    let said = rig.client.register(&rig.kernel, DEV, MORE);
    assert_eq!(said, Reply::ok(Out::Unit));
    let at = rig.client.served();
    let again = rig.rds(dev);
    assert_eq!(rig.names(&again), vec!["cwd", "more"], "one longer");
    assert_eq!(again[0], cwd, "the row that stood keeps its rd");
    assert_eq!(rig.client.since(at), "Children Info", "the new row alone");
    let more = again[1];
    assert_eq!(rig.lookup(dev, "more"), more, "the table holds it now");
    let h = rig.opened(more);
    let read = Op::Read { h, at: 0, len: 64 };
    assert_eq!(rig.ask(read), Ok(Out::Bytes(b"more".to_vec())));

    // Listed once more, the table answers and the Client is asked
    // nothing: the mark stands until the next name comes.
    let at = rig.client.served();
    assert_eq!(rig.rds(dev), again);
    assert_eq!(rig.client.since(at), "", "the Client was asked");
}

fn callable(output: Ty) -> Rig {
    let mut rig = Rig::new();
    let decl = Decl {
        api: "proxy.raw".into(),
        ver: 1,
        records: vec![],
        methods: vec![Method {
            number: 0,
            name: "answer".into(),
            input_name: None,
            input: Ty::Unit,
            output,
            right: Rights::READ,
        }],
    };
    rig.client.decl_bytes = decl.canonical();
    rig.client.declaration = Some(decl);
    rig
}

fn callable_mode(rig: &mut Rig) -> (Rd, Handle, Op) {
    let root = rig.root();
    let rd = rig.lookup(root, "mode");
    let h = rig.opened(rd);
    let api = rig.client.declaration.as_ref().unwrap().hash();
    (rd, h, Op::Call { h, api, method: 0, input: vec![] })
}

#[test]
fn a_slow_remote_call_is_pending_busy_and_then_a_typed_answer() {
    let mut rig = callable(Ty::U64);
    rig.client.chunk = Some(13);
    rig.client.call_output = 42_u64.to_le_bytes().to_vec();
    let (_, _, op) = callable_mode(&mut rig);
    let Reply::Pending(token) = rig.remote.request(&rig.kernel, op) else {
        panic!("call did not wait for its Client")
    };
    let ask = Op::Ask { token };
    assert_eq!(
        rig.remote.request(&rig.kernel, ask.clone()),
        Reply::Pending(token)
    );
    assert_eq!(
        rig.remote.request(&rig.kernel, ask.clone()),
        Reply::Pending(token)
    );
    rig.client.turn(&rig.kernel);
    assert_eq!(
        rig.remote.request(&rig.kernel, ask),
        Reply::ok(Out::Bytes(42_u64.to_le_bytes().to_vec()))
    );
}

#[test]
fn a_bad_declaration_closes_its_handle_and_does_not_publish_a_row() {
    let mut wrong_hash = callable(Ty::U64).client.decl_bytes;
    wrong_hash[4] ^= 1;
    for bytes in [vec![0], wrong_hash, vec![0; Decl::MAX_BYTES + 1]] {
        let mut rig = callable(Ty::U64);
        rig.client.decl_bytes = bytes;
        let root = rig.root();
        let op = Op::Lookup { rd: root, name: "mode".into() };
        assert_eq!(rig.ask(op), Err(Error::Invalid));
        assert!(rig.client.handles.is_empty(), "declaration handle leaked");
        let canonical = rig.client.declaration.as_ref().unwrap().canonical();
        rig.client.decl_bytes = canonical;
        let mode = rig.lookup(root, "mode");
        let expected = rig.client.declaration.as_ref().unwrap().hash();
        let Ok(Out::Info(info)) = rig.ask(Op::Info { rd: mode }) else {
            panic!("recovery did not install the mirror")
        };
        assert_eq!(info.apis, [expected]);
    }
}

#[test]
fn a_call_on_a_gone_resource_and_a_bad_successful_reply_are_refused() {
    let mut rig = callable(Ty::U64);
    rig.client.call_output = vec![1];
    let (_, _, op) = callable_mode(&mut rig);
    assert_eq!(rig.ask(op.clone()), Err(Error::Invalid));
    rig.client.unregister(&rig.kernel, MODE);
    assert_eq!(rig.ask(op), Err(Error::Gone));
}

#[test]
fn returned_resources_are_shaped_through_their_actual_ancestors() {
    let mut rig = callable(Ty::Rd);
    rig.client.call_output = MORE.0.to_le_bytes().to_vec();
    let (_, _, op) = callable_mode(&mut rig);
    let Ok(Out::Bytes(bytes)) = rig.ask(op) else { panic!("no result") };
    let rd = Rd(u64::from_le_bytes(bytes.try_into().unwrap()));
    let root = rig.root();
    let dev = rig.lookup(root, "dev");
    assert_eq!(rig.ask(Op::Parent { rd }), Ok(Out::Rd(dev)));
    let h = rig.opened(rd);
    assert_eq!(
        rig.ask(Op::Read { h, at: 0, len: 64 }),
        Ok(Out::Bytes(b"more".to_vec()))
    );
}

#[test]
fn returned_ancestry_refuses_cycles_and_paths_past_the_bound() {
    let mut cycle = callable(Ty::Rd);
    cycle.client.parents.insert(MORE, MORE);
    cycle.client.call_output = MORE.0.to_le_bytes().to_vec();
    let (_, _, op) = callable_mode(&mut cycle);
    assert_eq!(cycle.ask(op), Err(Error::Invalid));
    let mut deep = callable(Ty::Rd);
    let first = Rd(BASE + 100);
    for offset in 0..65 {
        deep.client
            .parents
            .insert(Rd(first.0 + offset), Rd(first.0 + offset + 1));
    }
    deep.client.call_output = first.0.to_le_bytes().to_vec();
    let (_, _, op) = callable_mode(&mut deep);
    assert_eq!(deep.ask(op), Err(Error::NoSpace));
}

#[test]
fn attrib_refresh_withdraws_old_apis_and_installs_the_new_declaration() {
    let mut rig = callable(Ty::U64);
    rig.client.call_output = 42_u64.to_le_bytes().to_vec();
    let (rd, _, old) = callable_mode(&mut rig);
    let mut decl = rig.client.declaration.clone().unwrap();
    decl.ver = 2;
    decl.methods[0].output = Ty::Bool;
    rig.client.decl_bytes = decl.canonical();
    rig.client.declaration = Some(decl.clone());
    rig.client.call_output = vec![1];
    assert_eq!(
        rig.client.changed(&rig.kernel, MODE, Kind::Attrib),
        Reply::ok(Out::Unit)
    );
    let Ok(Out::Info(pending)) = rig.ask(Op::Info { rd }) else {
        panic!("no info")
    };
    assert_eq!(pending.apis, []);
    rig.settled();
    let Ok(Out::Info(current)) = rig.ask(Op::Info { rd }) else {
        panic!("no info")
    };
    assert_eq!(current.apis, [decl.hash()]);
    assert_eq!(rig.ask(old), Err(Error::Unsupported));
    let h = rig.opened(rd);
    assert_eq!(
        rig.ask(Op::Call { h, api: decl.hash(), method: 0, input: vec![] }),
        Ok(Out::Bytes(vec![1]))
    );
}

#[test]
fn a_conflicting_api_version_stores_nothing_and_can_recover() {
    let mut rig = callable(Ty::U64);
    let (rd, _, _) = callable_mode(&mut rig);
    let original = rig.client.declaration.clone().unwrap();
    let mut conflict = original.clone();
    conflict.methods[0].output = Ty::Bool;
    rig.client.decl_bytes = conflict.canonical();
    rig.client.declaration = Some(conflict.clone());
    rig.client.changed(&rig.kernel, MODE, Kind::Attrib);
    rig.settled();
    let Ok(Out::Info(info)) = rig.ask(Op::Info { rd }) else {
        panic!("no info")
    };
    assert_eq!(info.apis, []);
    let sys = rig.lookup(ROOT, "sys");
    let decls = rig.lookup(sys, "decls");
    assert_eq!(
        rig.ask(Op::Lookup {
            rd: decls,
            name: format!("{:016x}", conflict.hash().0)
        }),
        Err(Error::Invalid)
    );
    rig.client.decl_bytes = original.canonical();
    rig.client.declaration = Some(original.clone());
    rig.client.changed(&rig.kernel, MODE, Kind::Attrib);
    rig.settled();
    let Ok(Out::Info(info)) = rig.ask(Op::Info { rd }) else {
        panic!("no info")
    };
    assert_eq!(info.apis, [original.hash()]);
}

#[test]
fn a_late_info_reply_cannot_recreate_a_resource_that_went() {
    let mut rig = callable(Ty::U64);
    let root = rig.root();
    let Reply::Pending(token) = rig
        .remote
        .request(&rig.kernel, Op::Lookup { rd: root, name: "mode".into() })
    else {
        panic!("no wait")
    };
    rig.client.turn(&rig.kernel);
    let (_, jobs) = rig.client.side.since(&rig.kernel);
    let [(own, op @ Op::Info { rd: MODE })] = jobs.as_slice() else {
        panic!("{jobs:?}")
    };
    let outcome = rig.client.run(op.clone());
    rig.client.unregister(&rig.kernel, MODE);
    assert_eq!(
        rig.client.side.request(&rig.kernel, Op::Done { token: *own, outcome }),
        Reply::ok(Out::Unit)
    );
    assert_eq!(rig.waited(token), Err(Error::Gone));
}

#[test]
fn deletion_during_declaration_read_still_closes_the_client_handle() {
    let mut rig = callable(Ty::U64);
    let root = rig.root();
    let Reply::Pending(token) = rig
        .remote
        .request(&rig.kernel, Op::Lookup { rd: root, name: "mode".into() })
    else {
        panic!("no wait")
    };
    for _ in 0..4 {
        rig.client.turn(&rig.kernel);
    }
    let (_, jobs) = rig.client.side.since(&rig.kernel);
    let [(own, op @ Op::Read { .. })] = jobs.as_slice() else {
        panic!("{jobs:?}")
    };
    let outcome = rig.client.run(op.clone());
    rig.client.unregister(&rig.kernel, MODE);
    rig.client.side.request(&rig.kernel, Op::Done { token: *own, outcome });
    assert_eq!(rig.waited(token), Err(Error::Gone));
    assert!(rig.client.handles.is_empty());
}

#[test]
fn cancelling_a_declaration_walk_does_not_leave_a_client_handle() {
    let mut rig = callable(Ty::U64);
    let root = rig.root();
    let Reply::Pending(token) = rig
        .remote
        .request(&rig.kernel, Op::Lookup { rd: root, name: "mode".into() })
    else {
        panic!("no wait")
    };
    for _ in 0..4 {
        rig.client.turn(&rig.kernel);
    }
    assert_eq!(
        rig.remote.request(&rig.kernel, Op::Cancel { token }),
        Reply::ok(Out::Unit)
    );
    rig.settled();
    assert!(rig.client.handles.is_empty());
    assert_eq!(rig.waited(token), Err(Error::Cancelled));
}

#[test]
fn an_old_refresh_reply_cannot_replace_newer_installed_metadata() {
    let mut rig = callable(Ty::U64);
    let (rd, _, _) = callable_mode(&mut rig);
    rig.client.changed(&rig.kernel, MODE, Kind::Attrib);
    let (_, jobs) = rig.client.side.since(&rig.kernel);
    let [(token, op @ Op::Info { rd: MODE })] = jobs.as_slice() else {
        panic!("{jobs:?}")
    };
    let old = rig.client.run(op.clone());
    let mut next = rig.client.declaration.clone().unwrap();
    next.ver = 2;
    rig.client.decl_bytes = next.canonical();
    rig.client.declaration = Some(next.clone());
    rig.client.changed(&rig.kernel, MODE, Kind::Attrib);
    rig.settled();
    rig.client
        .side
        .request(&rig.kernel, Op::Done { token: *token, outcome: old });
    let Ok(Out::Info(info)) = rig.ask(Op::Info { rd }) else {
        panic!("no info")
    };
    assert_eq!(info.apis, [next.hash()]);
}

#[test]
fn the_link_ending_cancels_a_call_and_its_token_is_owned_by_its_caller() {
    let mut rig = callable(Ty::U64);
    let (_, _, op) = callable_mode(&mut rig);
    let Reply::Pending(token) = rig.remote.request(&rig.kernel, op) else {
        panic!("no wait")
    };
    let mut other = rig.other();
    assert_eq!(
        other.request(&rig.kernel, Op::Ask { token }),
        Reply::err(Error::Denied)
    );
    rig.client.side.link.end(&rig.kernel);
    assert_eq!(
        rig.remote.request(&rig.kernel, Op::Ask { token }),
        Reply::err(Error::Cancelled)
    );
}

#[test]
fn a_returned_path_at_the_ancestry_bound_is_supported() {
    let mut rig = callable(Ty::Rd);
    let first = Rd(BASE + 1000);
    for offset in 0..63 {
        rig.client
            .parents
            .insert(Rd(first.0 + offset), Rd(first.0 + offset + 1));
    }
    rig.client.parents.insert(Rd(first.0 + 63), SELF);
    rig.client.call_output = first.0.to_le_bytes().to_vec();
    let (_, _, op) = callable_mode(&mut rig);
    let Ok(Out::Bytes(bytes)) = rig.ask(op) else { panic!("no result") };
    let mut rd = Rd(u64::from_le_bytes(bytes.try_into().unwrap()));
    for _ in 0..64 {
        rd = rig.rd(Op::Parent { rd });
    }
    assert_eq!(rd, rig.root());
}

#[test]
fn a_late_returned_resource_info_cannot_survive_its_gone_notice() {
    let mut rig = callable(Ty::Rd);
    rig.client.call_output = MORE.0.to_le_bytes().to_vec();
    let (_, _, op) = callable_mode(&mut rig);
    let Reply::Pending(token) = rig.remote.request(&rig.kernel, op) else {
        panic!("call did not wait")
    };
    for _ in 0..4 {
        rig.client.turn(&rig.kernel);
    }
    let (_, jobs) = rig.client.side.since(&rig.kernel);
    let [(own, op @ Op::Info { rd: MORE })] = jobs.as_slice() else {
        panic!("{jobs:?}")
    };
    let outcome = rig.client.run(op.clone());
    rig.client.unregister(&rig.kernel, MORE);
    rig.client.side.request(&rig.kernel, Op::Done { token: *own, outcome });
    assert_eq!(rig.waited(token), Err(Error::Gone));
}
