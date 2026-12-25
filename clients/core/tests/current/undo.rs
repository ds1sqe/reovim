//! An undo that a slow server answers late.

use super::super::{
    Drafts, Op, Out, Reply, Rights, Server, bytes, decode, encode,
    flush_status, history, history_finished, history_started, ops,
};

/// Where the piece of a text begins that `op` asks for.
fn piece(op: &Op) -> Option<u64> {
    match op {
        Op::Read { at, .. } => Some(*at),
        Op::Call { api, method: 1, input, .. } if *api == bytes::hash() => {
            decode::<bytes::Read>(input).ok().map(|read| read.at)
        }
        _ => None,
    }
}

fn history_read(it: &Drafts, server: &Server, at: u64) {
    for _ in 0..512 {
        it.host.poll_owned();
        it.host.serve();
        let sent = server.owned.borrow().iter().any(|op| piece(op) == Some(at));
        if sent {
            it.host.poll_owned();
            return;
        }
    }
    panic!("History did not reach the requested read offset")
}

/// How many events the readers of a draft of `len` bytes get while its undo
/// is on the way.
fn events_of_an_undo(len: usize) -> usize {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    it.edit(draft, 0, 0, &"a".repeat(len)).unwrap();
    it.sync(draft).unwrap();
    it.edit(draft, 0, 0, "B").unwrap();
    it.sync(draft).unwrap();
    ops::watch(&it.calls(), draft.rd).unwrap();
    let _frame = it.host.wire().frame_scope();
    let from = ops::since(&it.calls(), 0).unwrap().1;
    let token = history_started(&it, draft, 2);
    assert_eq!(
        history_finished(&it, token),
        Reply::ok(Out::Bytes(encode(&())))
    );
    assert_eq!(it.bytes(draft.rd), "a".repeat(len).into_bytes());
    let (events, _) = ops::since(&it.calls(), from).unwrap();
    events.iter().filter(|event| event.rd == draft.rd).count()
}

/// The screen reads the whole text again at each of them.
#[test]
fn a_long_text_makes_an_undo_no_more_events_than_a_short_one() {
    let short = events_of_an_undo(10);
    assert!(short > 0);
    assert_eq!(events_of_an_undo(10 * 65_536), short);
}

#[test]
fn an_undo_whose_events_the_server_dropped_reads_once() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let original = "a".repeat(80_000);
    it.edit(draft, 0, 0, &original).unwrap();
    it.sync(draft).unwrap();
    let mut other = server.client();
    let limit = other.resolve("/sys/limit/watch_ring").unwrap();
    let _frame = it.host.wire().frame_scope();
    it.edit(draft, 0, 0, "B").unwrap();
    it.sync(draft).unwrap();
    let token = history_started(&it, draft, 2);
    history_read(&it, &server, 65_536);
    for _ in 0..9 {
        other.write_all(limit, b"8".to_vec()).unwrap();
    }
    assert_eq!(
        history_finished(&it, token),
        Reply::ok(Out::Bytes(encode(&())))
    );
    assert_eq!(it.bytes(draft.rd), original.into_bytes());
    assert_eq!(flush_status(&it, draft).error, "");
    let asked = server.owned.borrow();
    let starts = asked.iter().filter(|op| piece(op) == Some(0)).count();
    assert_eq!(starts, 1, "a long text would lose events each time");
}

#[test]
fn a_peers_undo_and_redo_during_a_readback_leave_no_mixed_text() {
    let server = Server::new();
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let original = "a".repeat(80_000);
    it.edit(draft, 0, 0, &original).unwrap();
    it.sync(draft).unwrap();
    let over = it.points(draft, "over");
    let mut other = server.client();
    let h = other.open(over, Rights::READ.union(Rights::WRITE)).unwrap();
    let _frame = it.host.wire().frame_scope();
    it.edit(draft, original.len() as u64, 0, "B").unwrap();
    it.sync(draft).unwrap();
    let token = history_started(&it, draft, 2);
    history_read(&it, &server, 0);
    let before = history::Call(other.tree(), h).tree().unwrap();
    history::Call(other.tree(), h).undo().unwrap();
    history_read(&it, &server, 65_536);
    history::Call(other.tree(), h).redo().unwrap();
    assert_eq!(history::Call(other.tree(), h).tree().unwrap(), before);
    // The piece asked for in between was refused, so all was read again.
    assert_eq!(
        history_finished(&it, token),
        Reply::ok(Out::Bytes(encode(&())))
    );
    assert_eq!(it.bytes(draft.rd), original.into_bytes());
    assert_eq!(flush_status(&it, draft).error, "");
    let asked = server.owned.borrow();
    assert_eq!(asked.iter().filter(|op| piece(op) == Some(0)).count(), 2);
}
