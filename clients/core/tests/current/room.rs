//! A text whose edits wait for room behind those of a large one.

use super::super::{Draft, Drafts, Error, Op, Rights, Server, flush_status};

/// A server that holds its answers, a text whose copy uses up the room for
/// edits on their way, and a small one.
fn beside_a_large_one() -> (Server, Drafts, Draft, Draft) {
    let server = Server::holding(512 << 20);
    let it = Drafts::hosted(server.host());
    let (large, small) = (it.scratch(), it.scratch());
    let mut other = server.client();
    let h = other.open(it.points(large, "over"), Rights::WRITE).unwrap();
    for at in 0..5 {
        other.write(h, at * (13 << 20), vec![b'.'; 13 << 20]).unwrap();
    }
    other.close(h).unwrap();
    it.reload(large).unwrap();
    (server, it, large, small)
}

/// The first text is answered while the second still waits. The second is
/// sent at once then, and nothing of it is left waiting.
#[test]
fn an_edit_that_waited_for_room_goes_without_it() {
    let (server, it, large, small) = beside_a_large_one();
    let frame = it.host.wire().frame_scope();
    server.hold.set(true);
    it.edit(large, 0, 0, "A").unwrap();
    it.sync(large).unwrap();
    it.edit(small, 0, 0, "B").unwrap();
    assert_eq!(it.sync(small), Err(Error::NoSpace));
    server.hold.set(false);
    for _ in 0..128 {
        it.host.poll_owned();
    }
    it.sync(large).unwrap();
    assert!(!flush_status(&it, large).pending);
    assert!(flush_status(&it, small).pending);
    drop(frame);
    it.sync(small).unwrap();
    assert!(!flush_status(&it, small).pending);
    let over = it.points(small, "over");
    assert_eq!(server.client().read_all(over).unwrap(), b"B");
}

/// No room for a request, none for frozen edits, and then no answer. Each
/// edit is kept, and all are sent in the end.
#[test]
fn edits_without_any_room_are_kept_through_a_silence() {
    let (server, it, large, small) = beside_a_large_one();
    it.host.bound_waits();
    let ask = || {
        it.host.wire().submit_owned(Op::Info { rd: reovim_client::ROOT }).ok()
    };
    let asked: Vec<_> = std::iter::from_fn(ask).collect();
    assert_ne!(asked, []);
    for _ in 0..128 {
        it.host.wire().poll_owned();
    }
    it.edit(large, 0, 0, "A").unwrap();
    it.sync(large).unwrap();
    it.edit(small, 0, 0, "B").unwrap();
    it.sync(small).unwrap();
    assert!(flush_status(&it, large).pending);
    assert!(flush_status(&it, small).pending);
    server.hold.set(true);
    for id in asked {
        it.host.wire().take_completion(id).unwrap();
    }
    for _ in 0..200 {
        it.host.poll_owned();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    it.edit(small, 1, 0, "C").unwrap();
    let kept = it.sync(small);
    assert!(matches!(kept, Ok(()) | Err(Error::NoSpace)), "{kept:?}");
    server.hold.set(false);
    for _ in 0..512 {
        it.host.poll_owned();
    }
    it.sync(large).unwrap();
    it.sync(small).unwrap();
    assert!(!flush_status(&it, large).pending);
    assert!(!flush_status(&it, small).pending);
    let over = it.points(small, "over");
    assert_eq!(server.client().read_all(over).unwrap(), b"BC");
}
