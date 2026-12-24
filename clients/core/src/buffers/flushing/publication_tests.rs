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

const PAGED: Rd = Rd(42);

#[derive(Clone, Copy, Debug)]
enum CompletionOwner {
    Turn,
    History,
    Install,
    Corrected,
}

fn paged_completion() -> State {
    let tree = history::Tree {
        nodes: alloc::vec![history::Node {
            id: 2,
            parent: 0,
            label: "base".into(),
        }],
        head: 2,
        published: 1,
    };
    let mut draft = super::super::history_turn::tests::candidate(tree.clone());
    draft.bytes = Rc::new(b"a\n".to_vec());
    draft.paging = Some(super::super::paging::Paging {
        shape: pages::Shape {
            generation: 1,
            length: 2000,
            rows: 1000,
            stride: 2,
        },
        first: 0,
    });
    let mut flush = Box::new(Flush::new(&mut draft).unwrap());
    flush.tree = Some(history::Tree { published: 2, ..tree });
    flush.page_shape = Some(pages::Shape {
        generation: 2,
        length: 2000,
        rows: 1000,
        stride: 2,
    });
    flush.stage = Stage::Ready;
    draft.paging.as_mut().unwrap().first = 500;
    draft.pending.push(text::Edit { at: 1000, len: 1, text: "b".into() });
    let mut state = State::default();
    state.frozen_credit.retain(&flush);
    draft.flush = Some(flush);
    state.nodes.insert(PAGED, Node::Draft(draft));
    state
}

fn candidate(state: &mut State) -> &mut Draft {
    let Some(Node::Draft(draft)) = state.nodes.get_mut(&PAGED) else {
        panic!("paged draft");
    };
    draft
}

fn complete(state: &mut State, owner: CompletionOwner) -> Result<(), Error> {
    match owner {
        CompletionOwner::Turn => {
            let flush = candidate(state).flush.take().unwrap();
            finish_turn(state, PAGED, flush, Ok(true))
        }
        CompletionOwner::History => history_ack(state, PAGED).map(|_| ()),
        CompletionOwner::Install | CompletionOwner::Corrected => {
            let draft = candidate(state);
            let mut flush = draft.flush.take().unwrap();
            if matches!(owner, CompletionOwner::Corrected) {
                flush.corrections = Some(readback::Changed {
                    revision: 2,
                    length: 2000,
                    edits: Vec::new(),
                });
            }
            let result = flush.install(draft);
            draft.flush = Some(flush);
            result
        }
    }
}

#[test]
fn metadata_completions_install_provider_generation_and_keep_later_edits() {
    for owner in [
        CompletionOwner::Turn,
        CompletionOwner::History,
        CompletionOwner::Install,
        CompletionOwner::Corrected,
    ] {
        let mut state = paged_completion();
        let later = Box::new(Flush::new(candidate(&mut state)).unwrap());
        state.frozen_credit.retain(&later);
        let draft = candidate(&mut state);
        draft.queued.push_back(later);
        draft.pending.push(text::Edit { at: 1001, len: 1, text: "c".into() });
        complete(&mut state, owner).unwrap();
        let draft = candidate(&mut state);
        let page = draft.paging.as_ref().unwrap();
        assert_eq!(page.shape.generation, 2, "{owner:?}");
        assert_eq!(page.first, 500, "{owner:?}");
        assert_eq!(draft.generation, 7, "{owner:?}");
        assert_eq!(draft.tree.as_ref().unwrap().published, 2, "{owner:?}");
        assert_eq!(draft.bytes.as_slice(), b"a\n", "{owner:?}");
        assert_eq!(draft.pending[0].text, "c", "{owner:?}");
        let later = match owner {
            CompletionOwner::Turn | CompletionOwner::History => {
                draft.flush.as_ref().unwrap()
            }
            CompletionOwner::Install | CompletionOwner::Corrected => {
                draft.queued.front().unwrap()
            }
        };
        assert_eq!(later.edits[0].text, "b", "{owner:?}");
    }
}

#[test]
fn invalid_metadata_keeps_the_flush_and_its_credit() {
    for owner in [
        CompletionOwner::Turn,
        CompletionOwner::History,
        CompletionOwner::Install,
        CompletionOwner::Corrected,
    ] {
        let mut state = paged_completion();
        let draft = candidate(&mut state);
        let shape = draft.flush.as_mut().unwrap().page_shape.as_mut().unwrap();
        shape.rows = 999;
        shape.length = 1998;
        let result = complete(&mut state, owner);
        if matches!(owner, CompletionOwner::Turn) {
            result.unwrap();
        } else {
            assert_eq!(result, Err(Error::Stale));
        }
        let draft = candidate(&mut state);
        assert!(draft.flush.is_some(), "{owner:?}");
        assert_eq!(draft.tree.as_ref().unwrap().published, 1, "{owner:?}");
        assert_eq!(draft.paging.as_ref().unwrap().shape.generation, 1);
        assert_eq!(draft.paging.as_ref().unwrap().first, 500);
        assert_eq!(draft.pending[0].text, "b");
        assert_eq!(draft.bytes.as_slice(), b"a\n");
        if matches!(owner, CompletionOwner::Turn) {
            assert_eq!(draft.flush_error, Some(Error::Stale));
        }
        let State { nodes, frozen_credit, .. } = &mut state;
        let Some(Node::Draft(draft)) = nodes.get(&PAGED) else {
            panic!("paged draft");
        };
        frozen_credit.release(draft.flush.as_ref().unwrap());
    }
}

struct Refusal(Option<Vec<u8>>);

impl Carrier for Refusal {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        Handshake.exchange(bytes)
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        let (seq, _) = wire::decode(&bytes).unwrap();
        let reply = Message::Reply(Reply::err(Error::Stale));
        self.0 = Some(wire::encode(seq, &reply));
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        Ok(self.0.take())
    }
}

#[test]
fn failed_newline_retirement_reaches_draft_status() {
    let mut state = paged_completion();
    let draft = candidate(&mut state);
    draft.generation = u64::MAX;
    draft.automatic_eol = Some(draft.generation);
    let flush = draft.flush.as_mut().unwrap();
    flush.generation = draft.generation;
    flush.tree = None;
    let mut client =
        Client::connect(Box::new(Refusal(None)), Vec::new(), None, || 0)
            .unwrap();
    let id = client.submit_owned(flush.operation(Handle(1))).unwrap();
    flush.stage = Stage::Waiting(id);
    for _ in 0..3 {
        client.poll_owned();
    }
    let host = Rc::new(Host::over(client, || 0));
    let buffers = Buffers::new(Rc::downgrade(&host));
    buffers.state.replace(state);
    buffers.poll(&host.calls(reovim_kernel_interface::ModuleId(0)));
    let mut state = buffers.state.borrow_mut();
    let draft = candidate(&mut state);
    assert_eq!(draft.flush_status().error, "no space");
    assert_eq!(draft.bytes.as_slice(), b"a\n");
}

/// Another draft has all the room, and the server has these edits already.
#[test]
fn edits_on_their_way_are_kept_without_room_for_them() {
    let draft = || {
        super::super::history_turn::tests::candidate(history::Tree {
            nodes: alloc::vec![],
            head: 0,
            published: 0,
        })
    };
    let mut other = draft();
    other.bytes = Rc::new(Vec::with_capacity(65 << 20));
    let mut credit = Credit::default();
    credit.retain(&Flush::new(&mut other).unwrap());
    let mut sent = draft();
    sent.bytes = Rc::new(b"ab".to_vec());
    sent.pending.push(text::Edit { at: 0, len: 1, text: String::new() });
    assert_eq!(freeze_draft(&mut sent, &mut credit), Err(Error::NoSpace));
    freeze_as(&mut sent, &mut credit, false).unwrap();
    assert_eq!(sent.pending.len(), 0);
    let kept = sent.flush.unwrap();
    assert_eq!((kept.edits.len(), kept.bytes.as_slice()), (1, &b"ab"[..]));
}
