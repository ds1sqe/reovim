//! Interleave a remote or local change while the live image is captured.
use super::super::*;
use crate::{Carrier, Client, Fault};
use core::cell::Cell;
use reovim_kernel_interface::{
    Module, Op, Out,
    wire::{self, Message},
};

enum Change {
    Head,
    Draft,
    Neither,
}

struct Peer {
    change: Change,
    captured: bool,
    local: Rc<Local>,
}

struct Local {
    buffers: RefCell<Weak<Buffers>>,
    draft: Cell<Rd>,
}

impl Module for Local {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.draft.set(ctx.register(DriverId(0), home, Some("draft"))?);
        Ok(())
    }
}

impl Peer {
    fn capture(&mut self) -> Out {
        self.captured = true;
        if matches!(self.change, Change::Draft) {
            let buffers = self.local.buffers.borrow().upgrade().unwrap();
            let rd = self.local.draft.get();
            buffers
                .on(rd, |d| d.content(b"changed".to_vec()))
                .unwrap()
                .unwrap();
        }
        Out::Bytes(b"peer".to_vec())
    }
}

fn tree(head: u64) -> history::Tree {
    history::Tree { head, published: 1, nodes: Vec::new() }
}

impl Carrier for Peer {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let (seq, message) = wire::decode(bytes).unwrap();
        let out = match message {
            Message::Connect { .. } => Out::Rds(alloc::vec![Rd(7), Rd(8)]),
            Message::Request(Op::Call { api, .. })
                if api == history::hash() =>
            {
                let moved =
                    self.captured && matches!(self.change, Change::Head);
                Out::Bytes(encode(&tree(3 + u64::from(moved))))
            }
            Message::Request(Op::Read { at: 0, h: Handle(1), .. }) => {
                self.capture()
            }
            Message::Request(Op::Read { at: 0, h: Handle(2), .. }) => {
                Out::Bytes(encode(&Rd(3)))
            }
            Message::Request(Op::Read { .. }) => Out::Bytes(Vec::new()),
            Message::Request(Op::Lookup { name, .. }) if name == "self" => {
                Out::Rd(Rd(9))
            }
            Message::Request(Op::Lookup { .. }) => Out::Rd(Rd(5)),
            Message::Request(Op::Open { .. }) => Out::Handle(Handle(2)),
            Message::Request(Op::Close { .. }) => Out::Unit,
            other => panic!("{other:?}"),
        };
        Ok(wire::encode(seq, &Message::Reply(Reply::ok(out))))
    }
}

fn stage(change: Change, head: u64) -> (Result<bool, Error>, Draft) {
    let local = Rc::new(Local {
        buffers: RefCell::default(),
        draft: Cell::new(Rd::NONE),
    });
    let peer = Peer { change, captured: false, local: local.clone() };
    let client =
        Client::connect(Box::new(peer), Vec::new(), None, || 0).unwrap();
    let host = Rc::new(Host::over(client, || 0));
    let buffers = Rc::new(Buffers::new(Rc::downgrade(&host)));
    local.buffers.replace(Rc::downgrade(&buffers));
    let id =
        host.load("test", local.clone(), alloc::vec![buffers.clone()]).unwrap();
    let rd = local.draft.get();
    let mut draft = history_turn::tests::candidate(tree(2));
    draft.stale = Some(Conflict::Concurrent);
    draft.flush_error = Some(Error::Stale);
    draft.source = Some(Rd(3));
    draft.readback = false;
    buffers.state.borrow_mut().nodes.insert(rd, Node::Draft(draft));
    let asked = reovim_client_api::outside::Over { head, fix_eol: false };
    let result = buffers.stage_overwrite(&host.calls(id), rd, &asked);
    let Some(Node::Draft(draft)) = buffers.state.borrow_mut().nodes.remove(&rd)
    else {
        panic!("draft lost")
    };
    (result, draft)
}

#[test]
fn rejects_a_head_moved_during_capture() {
    let (result, draft) = stage(Change::Head, 3);
    assert_eq!(result, Err(Error::Stale));
    assert_eq!(draft.bytes.as_slice(), b"accepted local");
    assert_eq!(draft.tree, Some(tree(2)));
    assert_eq!(draft.flush_error, Some(Error::Stale));
}

/// The caller was told of head 2, and the shared text is at 3.
#[test]
fn rejects_a_head_the_caller_never_saw() {
    let (result, draft) = stage(Change::Neither, 2);
    assert_eq!(result, Err(Error::Stale));
    assert_eq!(draft.bytes.as_slice(), b"accepted local");
    assert_eq!(draft.tree, Some(tree(2)));
}

#[test]
fn rejects_a_draft_changed_during_capture() {
    let (result, draft) = stage(Change::Draft, 3);
    assert_eq!(result, Err(Error::Stale));
    assert_eq!(draft.bytes.as_slice(), b"changed");
    assert_eq!(draft.tree, Some(tree(2)));
    assert_eq!(draft.flush_error, Some(Error::Stale));
}

#[test]
fn retires_the_failed_flush_after_capture() {
    let (result, draft) = stage(Change::Neither, 3);
    assert_eq!(result, Ok(true));
    assert_eq!(draft.tree, Some(tree(3)));
    assert_eq!(draft.bytes.as_slice(), b"accepted local");
    assert_eq!(draft.flush_status().error, "");
}
