//! An undo that a slow server answers late.

use super::super::{
    Drafts, Out, Reply, Server, encode, flush_status, history_finished,
    history_read, history_started, ops,
};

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
fn an_undo_whose_events_the_server_dropped_reads_again() {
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
}
