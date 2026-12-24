//! A draft across the history's 4,096 states: the revision it predicts
//! is the one the Server makes, so no flush past the bound is Stale.

use super::super::{
    Client, Draft, Drafts, Entry, Error, Rd, Rig, Rights, Server, flush_status,
    history_of, text,
};
use super::BATCHES;
use reovim_client_api::draft;

const STATES: u64 = reovim_text_api::HISTORY_STATES as u64;

/// A draft over a note whose history another Client has filled, that
/// Client and the Server's Buffer.
fn full(rig: &Rig, it: &Drafts) -> (Draft, Client, Rd) {
    rig.file("note", b"one\n");
    let mut other = rig.client();
    let source = other.resolve("/module/fs/root/note").unwrap();
    let draft = it.open(source);
    let over = it.points(draft, "over");
    let h = other.open(over, Rights::WRITE).unwrap();
    for _ in 1..STATES {
        let edit = text::Edit { at: 0, len: 1, text: "o".into() };
        text::Call(other.tree(), h).replace(edit).unwrap();
    }
    other.close(h).unwrap();
    it.reload(draft).unwrap();
    let tree = it.tree(draft);
    assert_eq!((tree.head, tree.nodes.len() as u64), (STATES, STATES));
    (draft, other, over)
}

/// Owned flushes run to their end, a refused one included.
fn drained(it: &Drafts, draft: Draft) {
    for _ in 0..64 * BATCHES {
        it.host.poll_owned();
        match it.sync(draft) {
            Ok(()) | Err(Error::NoSpace) => {}
            other => panic!("flush: {other:?}"),
        }
        if !flush_status(it, draft).pending {
            return;
        }
    }
    panic!("owned draft did not finish its finite schedule")
}

#[test]
fn a_flush_across_the_bound_makes_the_revision_the_draft_predicted() {
    let rig = Rig::new("bound-flush");
    let it = Drafts::over(&rig);
    let (draft, mut other, over) = full(&rig, &it);
    for n in 1..=3 {
        it.edit(draft, 0, 0, "x").unwrap();
        let predicted = it.tree(draft);
        assert_eq!(predicted.head, STATES + n);
        assert_eq!(predicted.nodes.len() as u64, STATES);
        it.sync(draft).unwrap();
        assert_eq!(flush_status(&it, draft).error, "");
        assert_eq!(it.tree(draft), predicted);
        assert_eq!(history_of(&mut other, over), predicted);
    }
    it.walk(draft, true).unwrap();
    assert_eq!(it.tree(draft).head, STATES + 2);
    it.edit(draft, 0, 0, "y").unwrap();
    assert_eq!(it.tree(draft).head, STATES + 4, "past the newest, not head");
    it.sync(draft).unwrap();
    assert_eq!(it.tree(draft), history_of(&mut other, over));
    it.save(draft, None);
    assert_eq!(rig.disk("note"), b"yxxone\n");
}

#[test]
fn queued_flushes_across_the_bound_land_behind_a_held_reply() {
    let rig = Rig::new("bound-queued");
    let it = Drafts::over(&rig);
    let (draft, mut other, over) = full(&rig, &it);
    let _frame = it.host.wire().frame_scope();
    rig.hold_flush(true);
    for (n, text) in ["A", "B", "C"].into_iter().enumerate() {
        it.edit(draft, n as u64, 0, text).unwrap();
        it.sync(draft).unwrap();
        let tree = it.tree(draft);
        assert_eq!(tree.head, STATES + 1 + n as u64);
        assert_eq!(tree.nodes.len() as u64, STATES);
    }
    assert!(flush_status(&it, draft).pending);
    rig.hold_flush(false);
    drained(&it, draft);
    assert_eq!(flush_status(&it, draft).error, "");
    let tree = it.tree(draft);
    assert_eq!(tree.head, STATES + 3);
    assert_eq!(tree, history_of(&mut other, over));
    assert_eq!(other.read_all(over).unwrap(), b"ABCone\n");
}

/// With every frozen batch waiting on a held reply, more edits than
/// one call carries are composed into one write: at the bound that is
/// one more state like any other.
#[test]
fn typing_past_the_edit_budget_at_the_bound_is_composed_not_refused() {
    let rig = Rig::new("bound-composed");
    let it = Drafts::over(&rig);
    let (draft, mut other, over) = full(&rig, &it);
    let _frame = it.host.wire().frame_scope();
    rig.hold_flush(true);
    // The history is full, so its copies leave room for fewer batches.
    let mut queued = 0_usize;
    while it.sync(draft).is_ok() {
        it.edit(draft, queued as u64, 0, "q").unwrap();
        queued += 1;
    }
    assert!(queued > 16, "{queued}");
    for _ in 0..300 {
        it.edit(draft, 0, 0, "x").unwrap();
    }
    assert_eq!(it.sync(draft), Err(Error::NoSpace), "no batch is free");
    rig.hold_flush(false);
    drained(&it, draft);
    assert_eq!(flush_status(&it, draft).error, "");
    let tree = it.tree(draft);
    assert_eq!(
        (tree.head, tree.nodes.len() as u64),
        (STATES + queued as u64, STATES)
    );
    assert_eq!(tree, history_of(&mut other, over));
    let text = format!("{}{}one\n", "x".repeat(300), "q".repeat(queued));
    assert_eq!(other.read_all(over).unwrap(), text.as_bytes());
}

/// Past the byte limit a draft still lists states the Server dropped.
/// A reply lost there is found out all the same: the write landed, or
/// it did not and goes again, and typing goes on either way.
#[test]
fn a_reply_lost_at_the_byte_limit_is_found_out() {
    for entry in [Entry::Committed, Entry::Withdrawn] {
        let server = Server::holding(100);
        let it = Drafts::hosted(server.host());
        let draft = it.scratch();
        let over = it.points(draft, "over");
        let mut other = server.client();
        it.edit(draft, 0, 0, &"x".repeat(20)).unwrap();
        it.sync(draft).unwrap();
        for _ in 0..7 {
            it.edit(draft, 0, 1, "").unwrap();
            it.sync(draft).unwrap();
        }
        let kept = history_of(&mut other, over).nodes.len();
        assert!(kept < it.tree(draft).nodes.len(), "the draft lists more");
        let _frame = it.host.wire().frame_scope();
        server.entry.set(entry);
        it.edit(draft, 0, 0, "A").unwrap();
        it.sync(draft).unwrap();
        for _ in 0..8 {
            it.host.poll_owned();
        }
        it.on(|ctx| draft::Call(ctx, draft.h).cancel()).unwrap();
        server.entry.set(Entry::Normal);
        for _ in 0..64 {
            it.host.poll_owned();
        }
        let landed = entry == Entry::Committed;
        let status = flush_status(&it, draft);
        let error = if landed { "" } else { "cancelled" };
        assert_eq!((status.error.as_str(), status.uncertain), (error, false));
        assert_eq!(other.read_all(over).unwrap()[0] == b'A', landed);
        it.edit(draft, 1, 0, "B").unwrap();
        for _ in 0..64 {
            it.host.poll_owned();
            let _ = it.sync(draft);
        }
        assert_eq!(flush_status(&it, draft).error, "");
        assert_eq!(other.read_all(over).unwrap(), it.bytes(draft.rd));
        assert_eq!(it.bytes(draft.rd), b"ABxxxxxxxxxxxxx");
        assert_eq!(it.tree(draft), history_of(&mut other, over));
    }
}
