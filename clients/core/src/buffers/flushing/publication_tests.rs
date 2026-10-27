//! A previously issued tree cannot replace a newly observed publication.

use super::*;
use crate::{Carrier, Client, Fault};
use reovim_kernel_interface::{
    Handle, Reply,
    wire::{self, Message},
};

struct Handshake;

impl Carrier for Handshake {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let (seq, Message::Connect { .. }) = wire::decode(bytes).unwrap()
        else {
            panic!("only the initial handshake may block");
        };
        let reply = Reply::ok(Out::Rds(alloc::vec![Rd(1), Rd(2)]));
        Ok(wire::encode(seq, &Message::Reply(reply)))
    }
}

#[test]
fn an_issued_tree_is_read_again_after_publication_changes() {
    let nodes = alloc::vec![
        history::Node { id: 1, parent: 0, label: "new".into() },
        history::Node { id: 2, parent: 1, label: "replace".into() },
    ];
    let base = history::Tree { nodes, head: 2, published: 1 };
    let mut draft = super::super::history_turn::tests::candidate(base);
    draft.pending.push(text::Edit { at: 0, len: 0, text: "C".into() });
    let mut flush = Flush::new(&mut draft).unwrap();
    flush.part = Part::History;
    let mut client =
        Client::connect(Box::new(Handshake), Vec::new(), None, || 0).unwrap();
    let id = client.submit_owned(flush.operation(Handle(1))).unwrap();
    flush.stage = Stage::Waiting(id);
    let old = flush.predicted.clone();
    flush.published(2);
    flush.received(receipt(&old), true).unwrap();
    assert!(matches!(flush.stage, Stage::Submit));
    assert_eq!(
        flush.operation(Handle(1)),
        Op::Call {
            h: Handle(1),
            api: history::hash(),
            method: 0,
            input: Vec::new(),
        }
    );
    let fresh = history::Tree { published: 2, ..old };
    flush.received(receipt(&fresh), true).unwrap();
    assert!(matches!(flush.stage, Stage::Ready));
    let actual = flush.tree.unwrap();
    assert_eq!(actual, fresh);
}

fn receipt(tree: &history::Tree) -> Completion {
    Completion {
        sequence: Some(5),
        token: None,
        cancelled: false,
        delivery: Delivery::Delivered,
        result: Ok(Out::Bytes(encode(tree))),
    }
}
