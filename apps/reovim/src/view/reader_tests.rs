use super::*;
use reovim_client::Carrier;
use reovim_kernel_interface::Event;
use reovim_kernel_interface::wire::{self, Message};
use std::cell::RefCell;
use std::rc::Rc;

struct Held(Rc<RefCell<Vec<Op>>>);

impl Carrier for Held {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let (seq, message) = wire::decode(bytes).unwrap();
        let reply = match message {
            Message::Connect { .. } => Reply::ok(Out::Rds(vec![Rd(1), Rd(2)])),
            Message::Request(op) => {
                self.0.borrow_mut().push(op.clone());
                answer(&op)
            }
            _ => panic!("unexpected message"),
        };
        Ok(wire::encode(seq, &Message::Reply(reply)))
    }
}

const fn answer(op: &Op) -> Reply<Out> {
    match op {
        Op::Cancel { .. } | Op::Close { .. } => Reply::ok(Out::Unit),
        _ => Reply::Pending(Token(7)),
    }
}

#[test]
fn a_stalled_source_yields_and_cancels_without_waiting_for_it() {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let mut client = Client::connect(
        Box::new(Held(asked.clone())),
        Vec::new(),
        None,
        reovim_host::clock::monotonic,
    )
    .unwrap();
    let mut reader = Reader::new("/peer/display/0");
    assert!(!reader.step(&mut client).unwrap());
    assert!(reader.waiting());
    assert_eq!(
        *asked.borrow(),
        [Op::Lookup { rd: walk::ROOT, name: "peer".into() }]
    );
    assert!(!reader.step(&mut client).unwrap());
    assert_eq!(asked.borrow().last(), Some(&Op::Ask { token: Token(7) }));
    reader.close(&mut client);
    assert_eq!(asked.borrow().last(), Some(&Op::Cancel { token: Token(7) }));
}

fn event(kind: Kind, rd: Rd) -> Out {
    Out::Events {
        events: vec![Event { seq: 1, rd, kind, child: None }],
        cursor: 1,
        serve: Vec::new(),
    }
}

#[test]
fn overflow_resnapshots_and_gone_ends_the_viewer() {
    let mut reader = Reader::new("/peer/display/0");
    reader.text = Rd(40);
    reader.watch = Some(Handle(7));
    reader.stage = Stage::Events;
    assert!(!reader.received(event(Kind::Overflow, walk::ROOT)).unwrap());
    assert_eq!(reader.next(), Op::Read { h: Handle(7), at: 0, len: 64 * 1024 });
    assert!(!reader.ended());
    reader.stage = Stage::Events;
    reader.received(event(Kind::Gone, Rd(40))).unwrap();
    assert!(reader.ended());
}

#[test]
fn a_stream_that_exceeds_the_snapshot_allowance_is_refused() {
    let mut reader = Reader::new("/peer/display/0");
    reader.stage = Stage::Read(Part::Text);
    reader.bytes = vec![0; MAX_SNAPSHOT_BYTES];
    assert_eq!(
        reader.received(Out::Bytes(vec![1])),
        Err(Fault::Kernel(Error::NoSpace))
    );
}

#[test]
fn the_snapshot_allowance_fits_every_declared_screen() {
    use reovim_sdk::Typed;
    assert!(maximum(&display::Screen::ty()) <= MAX_SNAPSHOT_BYTES);
}

fn maximum(ty: &reovim_kernel_interface::Ty) -> usize {
    use reovim_kernel_interface::Ty;
    match ty {
        Ty::Unit => 0,
        Ty::Bool | Ty::U8 => 1,
        Ty::U32 => 4,
        Ty::U64 | Ty::I64 | Ty::F64 | Ty::Rd => 8,
        Ty::Bytes(n) | Ty::Utf8(n) | Ty::Rest(n) => 4 + *n as usize,
        Ty::Record(_, fields) => fields.iter().map(|f| maximum(&f.ty)).sum(),
        Ty::Sequence(n, item) => 4 + *n as usize * maximum(item),
        Ty::Array(n, item) => *n as usize * maximum(item),
        Ty::Choice(_, fields) => {
            1 + fields.iter().map(|f| maximum(&f.ty)).max().unwrap_or(0)
        }
    }
}

#[test]
fn overflow_reuses_handles_and_preserves_a_source_refusal() {
    let mut reader = Reader::new("/peer/display/0");
    reader.watch = Some(Handle(7));
    reader.opened = Some(Handle(8));
    reader.bytes.extend_from_slice(b"old snapshot");
    reader.stage = Stage::Events;
    reader.received(event(Kind::Overflow, walk::ROOT)).unwrap();
    assert_eq!(reader.next(), Op::Read { h: Handle(7), at: 0, len: 64 * 1024 });
    assert_eq!(reader.ready(Err(Error::Denied)), Err(Error::Denied.into()));
    assert!(!reader.ended());
    reader.stage = Stage::Open(Part::Cols);
    assert_eq!(reader.next(), Op::Read { h: Handle(8), at: 0, len: 64 * 1024 });
    reader.ready(Err(Error::Gone)).unwrap();
    assert!(reader.ended());
}
