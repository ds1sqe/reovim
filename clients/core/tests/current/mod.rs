//! The revision a Client sees while it types, even behind a held write.

use super::{Draft, Drafts, Rig, flush_status, history, history_of, settle};

/// As many as the drafts let wait, `FROZEN_BATCHES`.
pub const BATCHES: usize = 256;

mod between;
mod bound;
mod numbers;
mod older;
mod refused;
mod room;
mod step;
mod undo;

fn check(it: &Drafts, draft: Draft, head: u64, published: u64) {
    let now = it.on(|ctx| history::Call(ctx, draft.h).current()).unwrap();
    assert_eq!(now, history::Current { head, published });
    let tree = it.tree(draft);
    assert_eq!((now.head, now.published), (tree.head, tree.published));
}

#[test]
fn current_keeps_the_published_revision_when_an_undo_branches() {
    let rig = Rig::new("branch-current");
    rig.file("note", b"one\n");
    let it = Drafts::over(&rig);
    let mut other = rig.client();
    let source = other.resolve("/module/fs/root/note").unwrap();
    let draft = it.open(source);
    check(&it, draft, 1, 1);
    it.edit(draft, 0, 0, "A").unwrap();
    check(&it, draft, 2, 1);
    it.save(draft, None);
    check(&it, draft, 2, 2);
    it.walk(draft, true).unwrap();
    check(&it, draft, 1, 2);
    it.edit(draft, 0, 0, "B").unwrap();
    check(&it, draft, 3, 2);
    let branch = it.tree(draft);
    assert_eq!(branch.nodes[1].parent, 1);
    assert_eq!(branch.nodes[2].parent, 1);
    it.sync(draft).unwrap();
    let shared = it.points(draft, "over");
    assert_eq!(history_of(&mut other, shared), branch);
    assert_eq!(rig.disk("note"), b"Aone\n");
}

#[test]
fn current_follows_queued_edits_before_the_first_reply_arrives() {
    let rig = Rig::new("queued-current");
    let it = Drafts::over(&rig);
    let draft = it.scratch();
    let _frame = it.host.wire().frame_scope();
    rig.hold_flush(true);
    it.edit(draft, 0, 0, "A").unwrap();
    it.sync(draft).unwrap();
    for _ in 0..8 {
        it.host.poll_owned();
    }
    assert!(flush_status(&it, draft).pending);
    let before = rig.sent();
    check(&it, draft, 2, 1);
    it.edit(draft, 1, 0, "B").unwrap();
    it.sync(draft).unwrap();
    check(&it, draft, 3, 1);
    it.edit(draft, 2, 0, "C").unwrap();
    check(&it, draft, 4, 1);
    assert_eq!(rig.sent(), before, "the draft answered locally");
    rig.hold_flush(false);
    settle(&it, draft);
    check(&it, draft, 4, 1);
    assert_eq!(it.bytes(draft.rd), b"ABC");
}
