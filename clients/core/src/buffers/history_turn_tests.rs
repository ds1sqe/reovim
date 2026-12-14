use super::*;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::vec;
use reovim_kernel_interface::Handle;

fn projected() -> Projection {
    let tree = history::Tree { nodes: Vec::new(), head: 2, published: 1 };
    Projection::new(&candidate(tree))
}

fn receipt(result: Result<Out, Fault>, delivery: Delivery) -> Completion {
    Completion {
        sequence: Some(3),
        token: Some(Token(4)),
        cancelled: delivery == Delivery::Uncertain,
        delivery,
        result,
    }
}

fn moving() -> Command {
    Command {
        token: Token(1),
        method: 2,
        generation: 7,
        stage: Stage::Move,
        request: None,
        bytes: Vec::new(),
        projection: projected(),
        tree: None,
        cursor: 0,
        uncertain: false,
        error: None,
    }
}

#[test]
fn a_replayed_move_resolves_transport_uncertainty() {
    let mut command = moving();
    command.uncertain = true;
    let reply = receipt(Ok(Out::Bytes(encode(&()))), Delivery::Delivered);
    command.received(reply, Rd(1)).unwrap();
    assert!(!command.uncertain());
}

#[test]
fn an_uncertain_undo_installs_fenced_readback_and_reports_uncertainty() {
    let mut command = moving();
    command
        .received(
            receipt(Err(Fault::Kernel(Error::Cancelled)), Delivery::Uncertain),
            Rd(1),
        )
        .unwrap();
    let baseline = Op::Since { cursor: 0 };
    assert_eq!(command.operation(Handle(1)).unwrap(), baseline);
    command
        .received(
            receipt(Err(Fault::Kernel(Error::Busy)), Delivery::Delivered),
            Rd(1),
        )
        .unwrap();
    assert_eq!(command.operation(Handle(1)).unwrap(), baseline);
    let tree = history::Tree {
        nodes: vec![
            history::Node { id: 1, parent: 0, label: "new".into() },
            history::Node { id: 2, parent: 1, label: "replace".into() },
        ],
        head: 1,
        published: 1,
    };
    let events =
        Out::Events { events: Vec::new(), cursor: 5, serve: Vec::new() };
    for out in [
        events.clone(),
        Out::Bytes(encode(&tree)),
        Out::Bytes(b"server".to_vec()),
        Out::Bytes(Vec::new()),
        Out::Bytes(encode(&tree)),
        events,
    ] {
        command.received(receipt(Ok(out), Delivery::Delivered), Rd(1)).unwrap();
    }
    assert!(matches!(command.stage, Stage::Ready(Ok(()))));
    command.stage = Stage::Posted(Ok(()));
    let mut draft = candidate(tree.clone());
    let generation = draft.generation;
    assert_eq!(command.install(&mut draft), Err(Error::Cancelled));
    assert_eq!(draft.bytes.as_slice(), b"server");
    assert_eq!(draft.tree.unwrap(), tree);
    assert_eq!(draft.generation, generation + 1);
}

pub(in crate::buffers) fn candidate(tree: history::Tree) -> Draft {
    Draft {
        over: Rd(1),
        h: Handle(1),
        source: None,
        bytes: Rc::new(b"accepted local".to_vec()),
        generation: 7,
        byte_source: false,
        paging: None,
        tree: Some(history::Tree { head: 2, ..tree }),
        pending: Vec::new(),
        working: None,
        stale: None,
        readback: true,
        raw: false,
        corrections: None,
        syntax: None,
        flush: None,
        queued: VecDeque::new(),
        freeze: super::super::Freeze::Idle,
        flush_error: None,
        flush_notice: None,
        command: None,
    }
}

#[test]
fn a_bad_readback_is_stale_and_never_reports_the_oldest_revision() {
    let mut command = moving();
    assert!(!command.failed(Error::Invalid));
    assert!(matches!(command.stage, Stage::Ready(Err(Error::Invalid))));
    command.stage = Stage::Tree;
    let error = command
        .received(
            receipt(Ok(Out::Bytes(vec![0xff])), Delivery::Delivered),
            Rd(1),
        )
        .unwrap_err();
    assert!(command.failed(error));
    assert!(matches!(command.stage, Stage::Ready(Err(Error::Stale))));
}

#[test]
fn paged_history_rejects_early_eof_and_overlong_readback() {
    let tree = history::Tree { nodes: Vec::new(), head: 2, published: 1 };
    let mut draft = candidate(tree);
    draft.paging = Some(crate::buffers::paging::Paging {
        shape: reovim_text_api::pages::Shape {
            generation: 1,
            stride: 4,
            rows: 1000,
            length: 4000,
        },
        first: 500,
    });
    let projection = Projection::new(&draft);
    assert_eq!(projection.received_read(0, 512), Ok(false));
    assert_eq!(projection.received_read(512, 512), Ok(true));
    assert_eq!(projection.received_read(512, 0), Err(Error::Invalid));
    assert_eq!(projection.received_read(0, 1025), Err(Error::Invalid));
    assert_eq!(projection.received_read(usize::MAX, 1), Err(Error::Invalid));
}
