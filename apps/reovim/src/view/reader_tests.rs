use super::*;
use reovim_client::Carrier;
use reovim_kernel_interface::wire::{self, Message};
use reovim_kernel_interface::{Event, Reply, Token};
use std::cell::RefCell;
use std::rc::Rc;

struct Held {
    asked: Rc<RefCell<Vec<Op>>>,
    queued: Option<Vec<u8>>,
}

impl Carrier for Held {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let (seq, message) = wire::decode(bytes).unwrap();
        assert!(
            matches!(message, Message::Connect { .. }),
            "blocking viewer exchange"
        );
        let reply = Reply::ok(Out::Rds(vec![Rd(1), Rd(2)]));
        Ok(wire::encode(seq, &Message::Reply(reply)))
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        assert!(self.queued.is_none());
        self.queued = Some(bytes);
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        let Some(bytes) = self.queued.take() else { return Ok(None) };
        let (seq, Message::Request(op)) = wire::decode(&bytes).unwrap() else {
            panic!("owned viewer request");
        };
        self.asked.borrow_mut().push(op.clone());
        Ok(Some(wire::encode(seq, &Message::Reply(answer(&op)))))
    }
}

const fn answer(op: &Op) -> Reply<Out> {
    match op {
        Op::Cancel { .. } | Op::Close { .. } => Reply::ok(Out::Unit),
        _ => Reply::Pending(Token(7)),
    }
}

#[test]
fn a_stalled_source_yields_without_entering_the_blocking_carrier() {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let mut client = Client::connect(
        Box::new(Held { asked: asked.clone(), queued: None }),
        Vec::new(),
        None,
        reovim_host::clock::monotonic,
    )
    .unwrap();
    let _frame = client.frame_scope();
    let mut reader = Reader::new("/peer/display/0");
    assert!(!reader.step(&mut client).unwrap());
    assert!(reader.waiting());
    assert!(asked.borrow().is_empty());
    let request = reader.request;
    for _ in 0..32 {
        client.poll_owned();
        assert!(!reader.step(&mut client).unwrap());
        assert_eq!(reader.request, request);
    }
    assert_eq!(
        asked.borrow().first(),
        Some(&Op::Lookup { rd: walk::ROOT, name: "peer".into() })
    );
    assert_eq!(asked.borrow().last(), Some(&Op::Ask { token: Token(7) }));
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
