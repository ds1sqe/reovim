use super::*;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::vec;
use reovim_kernel_interface::{Event, Handle};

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
        shown: 2,
        edits: reovim_text_api::seen::hash(),
        tree: None,
        cursor: 0,
        tries: 0,
        spoilt: 0,
        uncertain: false,
        error: None,
    }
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

#[test]
fn events_that_the_server_dropped_start_no_read_over() {
    let event = Event { seq: 1, rd: Rd(9), kind: Kind::Overflow, child: None };
    let lost =
        Out::Events { events: vec![event], cursor: 5, serve: Vec::new() };
    let mut command = Command { stage: Stage::Events, ..moving() };
    assert_eq!(command.events(lost, Rd(1)), Ok(()));
    assert!(matches!(command.stage, Stage::Ready(Ok(()))));
}

#[test]
fn a_text_that_goes_on_and_on_is_given_up() {
    let mut command = moving();
    for _ in 1..TRIES {
        command.stage = Stage::Read;
        assert!(!command.failed(Error::Stale));
        assert!(matches!(command.stage, Stage::Baseline));
    }
    command.stage = Stage::Read;
    assert!(command.failed(Error::Stale));
    let mut long = Command { bytes: vec![0; SPOILT + 1], ..moving() };
    long.stage = Stage::Read;
    assert!(long.failed(Error::Stale));
}

pub(in crate::buffers) fn candidate(tree: history::Tree) -> Draft {
    Draft {
        over: Rd(1),
        h: Handle(1),
        source: None,
        bytes: Rc::new(b"accepted local".to_vec()),
        utf8: core::cell::RefCell::default(),
        generation: 7,
        byte_source: false,
        paging: None,
        inherited: None,
        whose: crate::buffers::Whose::Unknown,
        anchor: None,
        tree: Some(history::Tree { head: 2, ..tree }),
        #[cfg(feature = "test-counters")]
        tree_copies: core::cell::Cell::new(0),
        pending: Vec::new(),
        working: None,
        stale: None,
        automatic_eol: None,
        readback: true,
        raw: false,
        edits: reovim_text_api::seen::hash(),
        corrections: None,
        syntax: None,
        flush: None,
        queued: VecDeque::new(),
        freeze: super::super::Freeze::Idle,
        flush_error: None,
        refused: None,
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

fn node(id: u64, parent: u64, label: &str) -> history::Node {
    history::Node { id, parent, label: label.into() }
}

/// Only a step over dropped states says so, whichever way it goes.
#[test]
fn a_step_over_dropped_states_says_so_both_ways() {
    let nodes = alloc::vec![
        node(1, 0, "open"),
        node(5, 1, SEVERAL),
        node(6, 5, "replace"),
    ];
    let mut draft = candidate(history::Tree { nodes, head: 1, published: 1 });
    for (before, head, says) in [
        (5, 1, true),
        (1, 5, true),
        (6, 5, false),
        (5, 6, false),
        (5, 5, false),
    ] {
        draft.tree.as_mut().unwrap().head = head;
        draft.flush_notice = None;
        draft.stepped(before);
        let said = draft.flush_notice.as_ref().map(|notice| &*notice.1);
        assert_eq!(said, says.then_some(PASSED), "{before} to {head}");
    }
}

/// A move a frame started says so when its reply is taken.
#[test]
fn an_undo_in_a_frame_over_dropped_states_says_so() {
    let nodes = vec![node(1, 0, "open"), node(2, 1, SEVERAL)];
    let tree = history::Tree { nodes, head: 1, published: 1 };
    let mut draft = candidate(tree.clone());
    let mut command = Command {
        projection: Projection::new(&draft),
        stage: Stage::Posted(Ok(())),
        tree: Some(tree),
        ..moving()
    };
    assert_eq!(command.install(&mut draft), Ok(()));
    let said = draft.flush_notice.map(|notice| notice.1);
    assert_eq!(said.as_deref(), Some(PASSED));
}
