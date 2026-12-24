//! A remote walks the whole tree of a Client on another link. What it
//! costs is counted in turns of the Client's own loop, each one `Since`
//! and the ops it brought.

use std::cell::Cell;
use std::collections::BTreeMap;

use reovim_kernel_interface::wire::{Message, decode, encode};
use reovim_kernel_interface::{
    Decl, Error, Flags, Handle, Info, Kind, Method, Op, Out, Outcome, Rd,
    Reply, Rights, Token, Ty,
};
use reovim_kernel_runtime::{Connection, Heap, Kernel, Limits, NoLoader, ROOT};

/// The Client's own rd space, above every id the server hands out.
const BASE: u64 = 1 << 63;
const SELF: Rd = Rd(BASE);
/// Where a declaration of the Client's is found: its cell is this and
/// the place of the type.
const TYPES: u64 = BASE + 1_000_000;
/// Most ops one answer to a `Since` may bring.
const TURN: usize = 16;

thread_local! {
    /// Nanoseconds, moved by hand.
    static NOW: Cell<u64> = const { Cell::new(1) };
}

#[derive(Default)]
struct Side {
    link: Connection,
    seq: u64,
}

impl Side {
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

struct Node {
    name: String,
    children: Vec<Rd>,
    /// Which of the types a cell offers; a Container offers none.
    offers: Option<usize>,
}

/// The Client's half: a tree, and each op it was asked, by turn.
struct Client {
    side: Side,
    cursor: u64,
    nodes: BTreeMap<Rd, Node>,
    types: Vec<Decl>,
    handles: BTreeMap<Handle, Rd>,
    turns: Vec<Vec<Op>>,
}

impl Client {
    fn new() -> Self {
        let node = Node { name: "self".into(), children: vec![], offers: None };
        Self {
            side: Side::default(),
            cursor: 0,
            nodes: BTreeMap::from([(SELF, node)]),
            types: Vec::new(),
            handles: BTreeMap::new(),
            turns: Vec::new(),
        }
    }

    fn add(&mut self, parent: Rd, name: &str, offers: Option<usize>) -> Rd {
        let rd = Rd(BASE + self.nodes.len() as u64);
        let node = Node { name: name.into(), children: vec![], offers };
        self.nodes.insert(rd, node);
        self.nodes.get_mut(&parent).unwrap().children.push(rd);
        rd
    }

    /// What the server asks now, not answered yet.
    fn asked(&mut self, kernel: &Kernel) -> Vec<(Token, Op)> {
        let since = Op::Since { cursor: self.cursor };
        let Reply::Ready(Ok(Out::Events { cursor, serve, .. })) =
            self.side.request(kernel, since)
        else {
            panic!("not events")
        };
        self.cursor = cursor;
        if !serve.is_empty() {
            self.turns.push(serve.iter().map(|(_, op)| op.clone()).collect());
        }
        serve
    }

    fn answer(&mut self, kernel: &Kernel, (token, op): (Token, Op)) {
        let outcome = self.run(op);
        self.side.request(kernel, Op::Done { token, outcome });
    }

    fn turn(&mut self, kernel: &Kernel) -> usize {
        let serve = self.asked(kernel);
        let count = serve.len();
        for job in serve {
            self.answer(kernel, job);
        }
        count
    }

    fn run(&mut self, op: Op) -> Outcome {
        match op {
            Op::Lookup { rd: ROOT, .. } => Ok(Out::Rd(SELF)),
            Op::Lookup { rd: Rd(2), name } => {
                let named =
                    |decl: &Decl| format!("{:016x}", decl.hash().0) == name;
                let at = self.types.iter().position(named);
                at.map(|at| Out::Rd(Rd(TYPES + at as u64)))
                    .ok_or(Error::Invalid)
            }
            Op::Lookup { rd, name } => {
                let named = |rd: &Rd| self.nodes[rd].name == name;
                let found = self.node(rd)?.children.iter().copied().find(named);
                found.map(Out::Rd).ok_or(Error::Invalid)
            }
            Op::Children { rd } => {
                Ok(Out::Rds(self.node(rd)?.children.clone()))
            }
            Op::Info { rd } => self.info(rd).map(Out::Info),
            Op::Open { rd, .. } => {
                let h = Handle(rd.0 - TYPES + BASE);
                self.handles.insert(h, rd);
                Ok(Out::Handle(h))
            }
            Op::Read { h, at, .. } => {
                let rd = *self.handles.get(&h).ok_or(Error::Invalid)?;
                let at = usize::try_from(at).unwrap();
                let decl = &self.types[usize::try_from(rd.0 - TYPES).unwrap()];
                Ok(Out::Bytes(decl.canonical()[at..].to_vec()))
            }
            Op::Close { h } => {
                self.handles.remove(&h);
                Ok(Out::Unit)
            }
            _ => Err(Error::Unsupported),
        }
    }

    fn node(&self, rd: Rd) -> Result<&Node, Error> {
        self.nodes.get(&rd).ok_or(Error::Invalid)
    }

    fn info(&self, rd: Rd) -> Result<Info, Error> {
        let node = self.node(rd)?;
        let kind =
            if node.offers.is_some() { Flags::WRITE } else { Flags::CONTAINER };
        Ok(Info {
            name: Some(node.name.clone()),
            flags: Flags::READ.union(kind),
            ctime: 1,
            mtime: 2,
            atime: 3,
            apis: node.offers.iter().map(|&at| self.types[at].hash()).collect(),
        })
    }

    /// How often it was asked `op`.
    fn times(&self, op: &Op) -> usize {
        self.turns.iter().flatten().filter(|asked| *asked == op).count()
    }
}

/// A Kernel, the Client on one link and a remote on another.
struct Rig {
    kernel: Kernel,
    client: Client,
    remote: Side,
    root: Rd,
}

impl Rig {
    fn new(mut client: Client) -> Self {
        let kernel =
            Kernel::new(|| NOW.get(), Heap::default, Limits::default());
        let at = client.side.connect(&kernel);
        client.turn(&kernel);
        client.turns.clear();
        let mut remote = Side::default();
        remote.connect(&kernel);
        let mut rig = Self { kernel, client, remote, root: ROOT };
        rig.root = rig.lookup(at, "self");
        rig
    }

    fn sent(&mut self, op: Op) -> Reply<Out> {
        self.remote.request(&self.kernel, op)
    }

    /// The token of an op the Client must be asked for.
    fn waits(&mut self, op: Op) -> Token {
        match self.sent(op) {
            Reply::Pending(token) => token,
            Reply::Ready(outcome) => panic!("nothing to ask: {outcome:?}"),
        }
    }

    /// The remote's op, waited out turn by turn.
    fn ask(&mut self, op: Op) -> Outcome {
        let mut reply = self.sent(op);
        let mut turns = 0;
        while let Reply::Pending(token) = reply {
            assert!(turns < 64, "the caller heard nothing");
            turns += 1;
            self.client.turn(&self.kernel);
            reply = self.sent(Op::Ask { token });
        }
        match reply {
            Reply::Ready(outcome) => outcome,
            Reply::Pending(_) => unreachable!(),
        }
    }

    fn lookup(&mut self, rd: Rd, name: &str) -> Rd {
        match self.ask(Op::Lookup { rd, name: name.into() }) {
            Ok(Out::Rd(rd)) => rd,
            other => panic!("not an rd: {other:?}"),
        }
    }

    fn list(&mut self, rd: Rd) -> Vec<Rd> {
        match self.ask(Op::Children { rd }) {
            Ok(Out::Rds(rds)) => rds,
            other => panic!("not rds: {other:?}"),
        }
    }

    fn info(&mut self, rd: Rd) -> Info {
        match self.ask(Op::Info { rd }) {
            Ok(Out::Info(info)) => info,
            other => panic!("not info: {other:?}"),
        }
    }

    fn names(&mut self, rd: Rd) -> Vec<String> {
        let rows = self.list(rd);
        rows.into_iter().map(|rd| self.info(rd).name.unwrap()).collect()
    }

    fn below(&mut self, rd: Rd) -> Vec<Rd> {
        if !self.info(rd).flags.contains(Flags::CONTAINER) {
            return Vec::new();
        }
        self.list(rd)
    }

    /// Every name level by level, one listing after the other.
    fn walk(&mut self) -> usize {
        let mut rows = vec![self.root];
        let mut at = 0;
        while let Some(&rd) = rows.get(at) {
            rows.extend(self.below(rd));
            at += 1;
        }
        rows.len()
    }
}

fn typed(name: &str) -> Decl {
    let read = Method {
        number: 0,
        name: "read".into(),
        input_name: None,
        input: Ty::Unit,
        output: Ty::U64,
        right: Rights::READ,
    };
    Decl { api: name.into(), ver: 1, records: vec![], methods: vec![read] }
}

/// Four parts, each with a hundred programs, which are Containers with
/// nothing in them, and forty cells of ten types.
fn editor() -> Client {
    let mut client = Client::new();
    client.types = (0..10).map(|n| typed(&format!("type{n}"))).collect();
    for part in ["one", "two", "three", "four"] {
        let part = client.add(SELF, part, None);
        let bin = client.add(part, "bin", None);
        for n in 0..100 {
            client.add(bin, &format!("run{n}"), None);
        }
        let cells = client.add(part, "cells", None);
        for n in 0..40 {
            client.add(cells, &format!("cell{n}"), Some(n % 10));
        }
    }
    client
}

#[test]
fn a_first_walk_asks_for_each_name_once_and_for_many_in_one_turn() {
    let mut rig = Rig::new(editor());
    let names = rig.client.nodes.len();
    assert_eq!(rig.walk(), names);

    let asked: usize = rig.client.turns.iter().map(Vec::len).sum();
    let turns = rig.client.turns.len();
    assert!(rig.client.turns.iter().all(|ops| ops.len() <= TURN));
    // One turn a name was 573 names and 413 listings.
    assert!(turns <= 100, "{turns} turns for {asked} ops");
    for (&rd, node) in &rig.client.nodes {
        let listings = usize::from(node.offers.is_none());
        assert_eq!(rig.client.times(&Op::Children { rd }), listings);
        let infos = usize::from(rd != SELF);
        assert_eq!(rig.client.times(&Op::Info { rd }), infos);
    }
    for decl in &rig.client.types {
        let name = format!("{:016x}", decl.hash().0);
        assert_eq!(rig.client.times(&Op::Lookup { rd: Rd(2), name }), 1);
    }
    assert!(rig.client.handles.is_empty());

    assert_eq!(rig.walk(), names);
    assert_eq!(rig.client.turns.len(), turns, "the next walk asks nothing");
}

#[test]
fn rows_stand_in_the_clients_order_and_keep_their_types() {
    let mut rig = Rig::new(editor());
    let part = rig.lookup(rig.root, "two");
    let cells = rig.lookup(part, "cells");
    let named: Vec<_> = (0..40).map(|n| format!("cell{n}")).collect();
    assert_eq!(rig.names(cells), named);
    assert_eq!(rig.names(cells), named, "from the Kernel's own table");
    let rows = rig.list(cells);
    let offers = vec![rig.client.types[7].hash()];
    assert_eq!(rig.info(rows[37]).apis, offers);
}

/// Two Containers under the root, each with one cell.
fn pair() -> (Rig, Rd, Rd, Rd) {
    let mut client = Client::new();
    client.types.push(typed("type"));
    let one = client.add(SELF, "one", None);
    let two = client.add(SELF, "two", None);
    client.add(one, "first", Some(0));
    client.add(two, "second", Some(0));
    let mut rig = Rig::new(client);
    let rows = rig.list(rig.root);
    (rig, rows[0], rows[1], two)
}

fn settle(rig: &mut Rig) {
    while rig.client.turn(&rig.kernel) != 0 {}
}

#[test]
fn a_name_that_comes_while_a_listing_is_shaped_is_in_the_next() {
    // The second is the one asked for, or the one read ahead with it.
    for asked in [true, false] {
        let (mut rig, first, second, two) = pair();
        let rd = if asked { second } else { first };
        let token = rig.waits(Op::Children { rd });
        rig.client.turn(&rig.kernel);
        rig.client.add(two, "third", Some(0));
        let came = Op::Changed { rd: two, kind: Kind::Create };
        rig.client.side.request(&rig.kernel, came);
        settle(&mut rig);
        assert!(matches!(
            rig.sent(Op::Ask { token }),
            Reply::Ready(Ok(Out::Rds(_)))
        ));
        assert_eq!(rig.names(second), ["second", "third"]);
        let turns = rig.client.turns.len();
        rig.list(second);
        assert_eq!(rig.client.turns.len(), turns);
    }
}

#[test]
fn a_caller_takes_over_a_listing_that_is_on_its_way() {
    let (mut rig, first, second, two) = pair();
    let _ = rig.waits(Op::Children { rd: first });
    rig.client.turn(&rig.kernel);
    assert_eq!(rig.names(second), ["second"]);
    assert_eq!(rig.client.times(&Op::Children { rd: two }), 1);
}

#[test]
fn what_a_caller_asks_goes_before_what_is_read_ahead() {
    let mut client = Client::new();
    client.types.push(typed("type"));
    let small = client.add(SELF, "small", None);
    let cell = client.add(small, "cell", Some(0));
    let mut wide = |name: &str| {
        let part = client.add(SELF, name, None);
        for n in 0..40 {
            client.add(part, &format!("cell{n}"), Some(0));
        }
        part
    };
    wide("first");
    let taken = wide("second");
    let mut rig = Rig::new(client);
    let rows = rig.list(rig.root);
    let small_listed = rig.sent(Op::Children { rd: rows[0] });
    assert!(matches!(small_listed, Reply::Pending(_)));
    rig.client.turn(&rig.kernel);
    // `Info`s of the wide ones are queued. One of them is wanted now,
    // and so is a name of the small one.
    let mut asked = |op: Op| {
        assert!(matches!(rig.sent(op), Reply::Pending(_)));
    };
    asked(Op::Children { rd: rows[2] });
    asked(Op::Lookup { rd: rows[0], name: "cell".into() });
    let mut order = Vec::new();
    while order.len() < 2 * TURN + 2 {
        let serve = rig.client.asked(&rig.kernel);
        assert!(!serve.is_empty(), "{order:?}");
        order.extend(serve.into_iter().map(|(_, op)| op));
    }
    assert_eq!(order[0], Op::Info { rd: cell });
    let cells = &rig.client.nodes[&taken].children;
    let wanted: Vec<_> = cells.iter().map(|&rd| Op::Info { rd }).collect();
    assert_eq!(order[1..=TURN], wanted[..TURN]);
    let name = "cell".into();
    assert_eq!(order[TURN + 1], Op::Lookup { rd: small, name });
}

#[test]
fn a_row_that_goes_while_it_is_read_ahead_leaves_the_rest_alone() {
    let (mut rig, first, second, two) = pair();
    let token = rig.waits(Op::Children { rd: first });
    let mut serve = rig.client.asked(&rig.kernel);
    let ahead = serve.pop().unwrap();
    assert_eq!(ahead.1, Op::Children { rd: two });
    let later = rig.waits(Op::Children { rd: second });
    rig.client.answer(&rig.kernel, ahead);
    let went = Op::Changed { rd: two, kind: Kind::Gone };
    rig.client.side.request(&rig.kernel, went);
    for job in serve {
        rig.client.answer(&rig.kernel, job);
    }
    settle(&mut rig);
    assert!(matches!(
        rig.sent(Op::Ask { token }),
        Reply::Ready(Ok(Out::Rds(rows))) if rows.len() == 1
    ));
    let gone = Reply::err(Error::Gone);
    assert_eq!(rig.sent(Op::Ask { token: later }), gone);
    assert_eq!(rig.list(rig.root), [first]);
}

#[test]
fn what_a_walk_asks_for_itself_makes_no_other_caller_busy() {
    let mut rig = Rig::new(editor());
    let part = rig.lookup(rig.root, "one");
    let bin = rig.lookup(part, "bin");
    let _ = rig.waits(Op::Children { rd: bin });
    rig.client.turn(&rig.kernel);
    // Its `Info`s are out or queued now.
    for n in 0..63 {
        let name = format!("run{n}");
        let reply = rig.sent(Op::Lookup { rd: bin, name });
        assert!(matches!(reply, Reply::Pending(_)), "{n}: {reply:?}");
    }
    let over = rig.sent(Op::Lookup { rd: bin, name: "run64".into() });
    assert_eq!(over, Reply::err(Error::Busy));
}

#[test]
fn a_refused_declaration_refuses_each_listing_that_waits_for_it() {
    let mut client = Client::new();
    client.types.push(typed("type"));
    for part in ["one", "two"] {
        let part = client.add(SELF, part, None);
        client.add(part, "cell", Some(0));
    }
    let mut rig = Rig::new(client);
    let rows = rig.list(rig.root);
    let tokens = [rows[0], rows[1]].map(|rd| rig.waits(Op::Children { rd }));
    rig.client.turn(&rig.kernel);
    rig.client.turn(&rig.kernel);
    for (token, _) in rig.client.asked(&rig.kernel) {
        let outcome = Err(Error::Denied);
        let refused = Op::Done { token, outcome };
        rig.client.side.request(&rig.kernel, refused);
    }
    for token in tokens {
        let denied = Reply::err(Error::Denied);
        assert_eq!(rig.sent(Op::Ask { token }), denied);
    }
    // Nothing of the refusal is kept.
    assert_eq!(rig.names(rows[0]), ["cell"]);
    assert_eq!(rig.names(rows[1]), ["cell"]);
}

/// One who walks by listings alone, a step a turn.
struct Walker {
    side: Side,
    rows: Vec<Rd>,
    at: usize,
    waits: Option<Token>,
}

impl Walker {
    fn step(&mut self, kernel: &Kernel) {
        let Some(&rd) = self.rows.get(self.at) else { return };
        let op =
            self.waits.map_or(Op::Children { rd }, |token| Op::Ask { token });
        self.waits = match self.side.request(kernel, op) {
            Reply::Pending(token) => Some(token),
            Reply::Ready(Ok(Out::Rds(found))) => {
                self.rows.extend(found);
                self.at += 1;
                None
            }
            Reply::Ready(other) => panic!("{other:?}"),
        };
    }
}

#[test]
fn two_walkers_at_once_both_see_the_whole_tree() {
    let mut rig = Rig::new(editor());
    let names = rig.client.nodes.len();
    let mut other = Side::default();
    other.connect(&rig.kernel);
    let remote = std::mem::take(&mut rig.remote);
    let mut walkers = [remote, other].map(|side| Walker {
        side,
        rows: vec![rig.root],
        at: 0,
        waits: None,
    });
    for _ in 0..2_000 {
        for walker in &mut walkers {
            walker.step(&rig.kernel);
        }
        rig.client.turn(&rig.kernel);
    }
    assert_eq!(walkers[0].rows.len(), names);
    assert_eq!(walkers[0].rows, walkers[1].rows);
    for &rd in rig.client.nodes.keys() {
        assert!(rig.client.times(&Op::Children { rd }) <= 2);
        assert!(rig.client.times(&Op::Info { rd }) <= 2);
    }
}

#[test]
fn an_answer_after_its_asker_has_gone_still_fills_the_mirror() {
    let (mut rig, first, second, two) = pair();
    let _ = rig.waits(Op::Children { rd: first });
    let serve = rig.client.asked(&rig.kernel);
    // It takes over the other listing too, and its link ends.
    assert!(matches!(rig.sent(Op::Children { rd: second }), Reply::Pending(_)));
    let mut gone = std::mem::take(&mut rig.remote);
    gone.link.end(&rig.kernel);
    rig.remote.connect(&rig.kernel);
    for job in serve {
        rig.client.answer(&rig.kernel, job);
    }
    settle(&mut rig);
    assert_eq!(rig.names(first), ["first"]);
    assert_eq!(rig.names(second), ["second"]);
    assert_eq!(rig.client.times(&Op::Children { rd: two }), 2);
}

#[test]
fn a_silent_client_is_waited_for_once_and_asked_again_when_it_runs() {
    let (mut rig, first, second, _) = pair();
    let token = rig.waits(Op::Children { rd: first });
    assert_eq!(rig.sent(Op::Ask { token }), Reply::Pending(token));
    NOW.set(NOW.get() + 2_000_000_000);
    let busy = Reply::err(Error::Busy);
    assert_eq!(rig.sent(Op::Ask { token }), busy);
    // It was silent for two seconds already.
    for rd in [first, second] {
        let token = rig.waits(Op::Children { rd });
        assert_eq!(rig.sent(Op::Ask { token }), busy);
    }
    rig.client.asked(&rig.kernel);
    let token = rig.waits(Op::Children { rd: second });
    assert_eq!(rig.sent(Op::Ask { token }), Reply::Pending(token));
    settle(&mut rig);
    assert_eq!(rig.names(second), ["second"]);
}
