//! A Client seen from another link: one that quit, one whose link
//! dropped, one that says nothing, and the declarations of its tree.

use std::sync::atomic::{AtomicU64, Ordering};

use reovim_kernel_interface::wire::{Message, decode, encode};
use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Handle, Info, Kind,
    Method, Module, Op, Out, Outcome, Rd, Reply, Rights, Token, Ty,
};
use reovim_kernel_runtime::{Connection, Heap, Kernel, Limits, NoLoader, ROOT};

const SECOND: u64 = 1_000_000_000;
/// The Client's own ids, above every id the server hands out.
const SELF: Rd = Rd(1 << 63);
const MODE: Rd = Rd((1 << 63) + 1);
const DECL: Rd = Rd((1 << 63) + 2);

// Each test runs on its own thread, so each moves a clock of its own.
thread_local! {
    static NOW: AtomicU64 = const { AtomicU64::new(1) };
}

fn clock() -> u64 {
    NOW.with(|now| now.load(Ordering::Relaxed))
}

fn pass(nanos: u64) {
    NOW.with(|now| now.fetch_add(nanos, Ordering::Relaxed));
}

#[derive(Default)]
struct Side {
    link: Connection,
    seq: u64,
}

impl Side {
    fn send(&mut self, kernel: &Kernel, message: &Message) -> Reply<Out> {
        self.seq += 1;
        let bytes = encode(self.seq, message);
        let answer =
            self.link.handle(kernel, &bytes, &mut NoLoader).expect("a reply");
        match decode(&answer) {
            Some((_, Message::Reply(reply))) => reply,
            other => panic!("{other:?}"),
        }
    }

    /// The Session and client rd `credential` was given.
    fn connect(
        &mut self,
        kernel: &Kernel,
        credential: &[u8],
        session: Option<Rd>,
    ) -> (Rd, Rd) {
        let credential = credential.to_vec();
        match self.send(kernel, &Message::Connect { credential, session }) {
            Reply::Ready(Ok(Out::Rds(ids))) => (ids[0], ids[1]),
            other => panic!("connect: {other:?}"),
        }
    }

    fn ask(&mut self, kernel: &Kernel, op: Op) -> Reply<Out> {
        self.send(kernel, &Message::Request(op))
    }

    fn waits(&mut self, kernel: &Kernel, op: Op) -> Token {
        match self.ask(kernel, op) {
            Reply::Pending(token) => token,
            other @ Reply::Ready(_) => panic!("not pending: {other:?}"),
        }
    }

    fn lookup(&mut self, kernel: &Kernel, rd: Rd, name: &str) -> Outcome {
        match self.ask(kernel, Op::Lookup { rd, name: name.into() }) {
            Reply::Ready(outcome) => outcome,
            Reply::Pending(_) => panic!("{name} is pending"),
        }
    }
}

/// An editor on a named link whose tree is `/self/mode`, and a shell on
/// another.
struct Rig {
    kernel: Kernel,
    editor: Side,
    shell: Side,
    session: Rd,
    at: Rd,
    api: Decl,
    ran: Vec<Op>,
    /// What it was asked and has not run.
    due: Vec<(Token, Op)>,
}

fn api(output: Ty, right: Rights) -> Decl {
    Decl {
        api: "mode".into(),
        ver: 1,
        records: Vec::new(),
        methods: vec![Method {
            number: 1,
            name: "get".into(),
            input_name: None,
            input: Ty::Unit,
            output,
            right,
        }],
    }
}

impl Rig {
    fn new(api: Decl) -> Self {
        let kernel = Kernel::new(clock, Heap::default, Limits::default());
        let mut editor = Side::default();
        let (session, at) = editor.connect(&kernel, b"tui:1", None);
        let mut shell = Side::default();
        shell.connect(&kernel, b"", None);
        let (ran, due) = (Vec::new(), Vec::new());
        let mut rig =
            Self { kernel, editor, shell, session, at, api, ran, due };
        rig.turn();
        rig
    }

    /// The editor hears what it is asked and runs none of it yet.
    fn hears(&mut self) {
        let since = Op::Since { cursor: 0 };
        let Reply::Ready(Ok(Out::Events { serve, .. })) =
            self.editor.ask(&self.kernel, since)
        else {
            panic!("no events")
        };
        self.due.extend(serve);
    }

    /// The editor runs what it was asked since its last turn.
    fn turn(&mut self) -> usize {
        self.hears();
        let due = std::mem::take(&mut self.due);
        let count = due.len();
        for (token, op) in due {
            self.ran.push(op.clone());
            let outcome = self.run(op);
            self.editor.ask(&self.kernel, Op::Done { token, outcome });
        }
        count
    }

    fn run(&self, op: Op) -> Outcome {
        let hash = format!("{:016x}", self.api.hash().0);
        match op {
            Op::Lookup { rd: ROOT, .. } => Ok(Out::Rd(SELF)),
            Op::Lookup { name, .. } if name == "mode" => Ok(Out::Rd(MODE)),
            Op::Lookup { name, .. } if name == hash => Ok(Out::Rd(DECL)),
            Op::Children { rd: SELF } => Ok(Out::Rds(vec![MODE])),
            Op::Info { rd } => Ok(Out::Info(self.info(rd))),
            Op::Open { rd, .. } => Ok(Out::Handle(Handle(rd.0))),
            Op::Read { h, at, .. } => {
                let bytes = match Rd(h.0) {
                    DECL => self.api.canonical(),
                    _ => b"normal".to_vec(),
                };
                let at = usize::try_from(at).unwrap().min(bytes.len());
                Ok(Out::Bytes(bytes[at..].to_vec()))
            }
            Op::Write { bytes, .. } => {
                Ok(Out::Len(u32::try_from(bytes.len()).unwrap()))
            }
            Op::Call { .. } => Ok(Out::Bytes(vec![1])),
            Op::Close { .. } => Ok(Out::Unit),
            _ => Err(Error::Invalid),
        }
    }

    fn info(&self, rd: Rd) -> Info {
        let mode = rd == MODE;
        Info {
            name: Some(if mode { "mode" } else { "self" }.into()),
            flags: Flags::READ.union(Flags::WRITE),
            ctime: 0,
            mtime: 0,
            atime: 0,
            apis: if mode { vec![self.api.hash()] } else { Vec::new() },
        }
    }

    /// The shell's op, with the editor answering at once.
    fn served(&mut self, op: Op) -> Outcome {
        let mut reply = self.shell.ask(&self.kernel, op);
        let mut turns = 0;
        while let Reply::Pending(token) = reply
            && turns < 32
        {
            self.turn();
            turns += 1;
            reply = self.shell.ask(&self.kernel, Op::Ask { token });
        }
        match reply {
            Reply::Ready(outcome) => outcome,
            Reply::Pending(_) => panic!("the editor never answered"),
        }
    }

    fn mode(&mut self) -> Rd {
        let root = self.root();
        match self.served(Op::Lookup { rd: root, name: "mode".into() }) {
            Ok(Out::Rd(rd)) => rd,
            other => panic!("{other:?}"),
        }
    }

    fn root(&mut self) -> Rd {
        match self.shell.lookup(&self.kernel, self.at, "self") {
            Ok(Out::Rd(rd)) => rd,
            other => panic!("{other:?}"),
        }
    }

    fn open(&mut self, rd: Rd, rights: Rights) -> Handle {
        match self.served(Op::Open { rd, rights }) {
            Ok(Out::Handle(h)) => h,
            other => panic!("{other:?}"),
        }
    }

    /// `op` with no answer from an editor that ran until then: still
    /// waiting just under the limit, `Busy` at it, and the token gone.
    fn refused(&mut self, op: Op) {
        self.hears();
        let said = format!("{op:?}");
        let token = self.shell.waits(&self.kernel, op);
        pass(2 * SECOND - 1);
        let early = self.shell.ask(&self.kernel, Op::Ask { token });
        assert_eq!(early, Reply::Pending(token), "{said}");
        pass(1);
        let late = self.shell.ask(&self.kernel, Op::Ask { token });
        assert_eq!(late, Reply::err(Error::Busy), "{said}");
        let again = self.shell.ask(&self.kernel, Op::Ask { token });
        assert_eq!(again, Reply::err(Error::Invalid), "{said}");
    }
}

fn rig() -> Rig {
    Rig::new(api(Ty::U8, Rights::READ))
}

#[test]
fn a_client_that_says_it_quits_leaves_with_its_link() {
    let mut rig = rig();
    let quit = Op::Changed { rd: SELF, kind: Kind::Gone };
    assert_eq!(rig.editor.ask(&rig.kernel, quit), Reply::ok(Out::Unit));
    rig.editor.link.end(&rig.kernel);
    let gone = rig.shell.ask(&rig.kernel, Op::Info { rd: rig.at });
    assert_eq!(gone, Reply::err(Error::Invalid), "still listed");
    let session = rig.shell.ask(&rig.kernel, Op::Info { rd: rig.session });
    assert_eq!(session, Reply::err(Error::Invalid), "its Session stayed");
}

#[test]
fn a_dropped_link_stays_listed_and_can_be_taken_back() {
    let mut rig = rig();
    // A cell that went is no quit.
    rig.mode();
    let gone = Op::Changed { rd: MODE, kind: Kind::Gone };
    rig.editor.ask(&rig.kernel, gone);
    rig.editor.link.end(&rig.kernel);
    let heard = rig.shell.lookup(&rig.kernel, rig.at, "heard");
    assert!(heard.is_ok(), "{heard:?}");
    let own = rig.shell.lookup(&rig.kernel, rig.at, "self");
    assert_eq!(own, Err(Error::Invalid), "answered at once");
    let mut again = Side { seq: 100, ..Side::default() };
    let back = again.connect(&rig.kernel, b"tui:1", Some(rig.session));
    assert_eq!(back, (rig.session, rig.at));
}

#[test]
fn a_read_of_a_silent_client_is_busy_after_two_seconds() {
    let mut rig = rig();
    let mode = rig.mode();
    let h = rig.open(mode, Rights::READ);
    let (root, hash) = (rig.root(), rig.api.hash());
    let ran = rig.ran.len();
    rig.refused(Op::Lookup { rd: root, name: "gone".into() });
    rig.refused(Op::Children { rd: root });
    rig.refused(Op::Open { rd: mode, rights: Rights::READ | Rights::LINK });
    rig.refused(Op::Read { h, at: 0, len: 9 });
    rig.refused(Op::Call { h, api: hash, method: 1, input: Vec::new() });
    // It runs again: each read reaches it once, and none is sent again.
    while rig.turn() != 0 {}
    let reads = |op: &&Op| !matches!(op, Op::Info { .. } | Op::Close { .. });
    assert_eq!(rig.ran[ran..].iter().filter(reads).count(), 5);
    let closed = |op: &&Op| matches!(op, Op::Close { .. });
    assert_eq!(rig.ran[ran..].iter().filter(closed).count(), 1, "late open");
    assert_eq!(
        rig.served(Op::Read { h, at: 0, len: 9 }),
        Ok(Out::Bytes(b"normal".to_vec()))
    );
    assert_eq!(rig.served(Op::Children { rd: root }), Ok(Out::Rds(vec![mode])));
}

#[test]
fn a_slow_client_is_heard_and_its_silence_begins_at_its_last_answer() {
    let mut rig = rig();
    let root = rig.root();
    // A first listing asks for the row, its shape and its declaration.
    let token = rig.shell.waits(&rig.kernel, Op::Children { rd: root });
    for _ in 0..3 {
        pass(2 * SECOND - 1);
        assert_eq!(rig.turn(), 1);
        let on = rig.shell.ask(&rig.kernel, Op::Ask { token });
        assert_eq!(on, Reply::Pending(token));
    }
    pass(2 * SECOND - 1);
    let on = rig.shell.ask(&rig.kernel, Op::Ask { token });
    assert_eq!(on, Reply::Pending(token));
    pass(1);
    let late = rig.shell.ask(&rig.kernel, Op::Ask { token });
    assert_eq!(late, Reply::err(Error::Busy));
}

#[test]
fn reads_that_ran_out_do_not_count_against_their_handle() {
    let mut rig = rig();
    let mode = rig.mode();
    let h = rig.open(mode, Rights::READ);
    for _ in 0..=Limits::default().pending_per_handle {
        let token = rig.shell.waits(&rig.kernel, Op::Read { h, at: 0, len: 9 });
        pass(2 * SECOND);
        let late = rig.shell.ask(&rig.kernel, Op::Ask { token });
        assert_eq!(late, Reply::err(Error::Busy));
    }
    while rig.turn() != 0 {}
    assert_eq!(
        rig.served(Op::Read { h, at: 0, len: 9 }),
        Ok(Out::Bytes(b"normal".to_vec()))
    );
}

#[test]
fn a_write_to_a_silent_client_waits_and_is_sent_once() {
    let mut rig = Rig::new(api(Ty::U8, Rights::WRITE));
    let mode = rig.mode();
    let h = rig.open(mode, Rights::WRITE);
    let api = rig.api.hash();
    let ran = rig.ran.len();
    let ops = [
        Op::Write { h, at: 0, bytes: b"x".to_vec() },
        Op::Call { h, api, method: 1, input: Vec::new() },
        Op::Open { rd: mode, rights: Rights::READ | Rights::WRITE },
    ];
    let count = ops.len();
    let tokens = ops.map(|op| rig.shell.waits(&rig.kernel, op));
    pass(60 * SECOND);
    for token in tokens {
        let still = rig.shell.ask(&rig.kernel, Op::Ask { token });
        assert_eq!(still, Reply::Pending(token));
    }
    assert_eq!(rig.turn(), count);
    for token in tokens {
        let done = rig.shell.ask(&rig.kernel, Op::Ask { token });
        assert!(matches!(done, Reply::Ready(Ok(_))), "{done:?}");
    }
    assert_eq!(rig.ran.len(), ran + count);
}

/// A Module offering one declaration, whose reads never answer.
struct Slow(Decl);

impl Module for Slow {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("slow"))?;
        ctx.report(rd, Flags::READ, core::slice::from_ref(&self.0))
    }
}

impl Driver for Slow {
    fn open(&self, _: &dyn Calls, _: Rd, _: Rights) -> Reply<u64> {
        Reply::Pending(Token(1))
    }
}

fn slow(decl: Decl) -> Booted {
    let it = std::rc::Rc::new(Slow(decl));
    Booted { module: it.clone(), drivers: vec![it] }
}

#[test]
fn a_module_keeps_its_time() {
    let mut rig = rig();
    let Booted { module, drivers } = slow(api(Ty::Bool, Rights::READ));
    rig.kernel.load("slow", module, drivers).unwrap();
    let mut at = ROOT;
    for name in ["module", "slow", "slow"] {
        let Ok(Out::Rd(rd)) = rig.shell.lookup(&rig.kernel, at, name) else {
            panic!("{name}")
        };
        at = rd;
    }
    let open = Op::Open { rd: at, rights: Rights::READ };
    let token = rig.shell.waits(&rig.kernel, open);
    pass(60 * SECOND);
    let still = rig.shell.ask(&rig.kernel, Op::Ask { token });
    assert_eq!(still, Reply::Pending(token));
}

#[test]
fn a_client_and_a_module_may_declare_the_same_name() {
    let mut rig = rig();
    let Booted { module, drivers } = slow(api(Ty::Bool, Rights::READ));
    rig.kernel.load("slow", module, drivers).unwrap();
    let mode = rig.mode();
    let Reply::Ready(Ok(Out::Info(info))) =
        rig.shell.ask(&rig.kernel, Op::Info { rd: mode })
    else {
        panic!("no info")
    };
    assert_eq!(info.apis, [rig.api.hash()]);
    let h = rig.open(mode, Rights::READ);
    let call =
        Op::Call { h, api: rig.api.hash(), method: 1, input: Vec::new() };
    assert_eq!(rig.served(call), Ok(Out::Bytes(vec![1])));
    // The name stays the Module's, and a second Module still may not
    // give it another meaning.
    let Booted { module, drivers } = slow(api(Ty::U64, Rights::READ));
    assert_eq!(rig.kernel.load("other", module, drivers), Err(Error::Invalid));
}

#[test]
fn a_clients_role_is_a_cell_it_is_given_once() {
    let mut rig = rig();
    rig.kernel.role(rig.at, "tui");
    rig.kernel.role(rig.at, "cli");
    let Ok(Out::Rd(role)) = rig.shell.lookup(&rig.kernel, rig.at, "role")
    else {
        panic!("no role")
    };
    let h = rig.open(role, Rights::READ);
    let read = rig.served(Op::Read { h, at: 0, len: 9 });
    assert_eq!(read, Ok(Out::Bytes(b"tui".to_vec())));
    let write = Op::Open { rd: role, rights: Rights::WRITE };
    assert_eq!(rig.served(write), Err(Error::Denied));
}
