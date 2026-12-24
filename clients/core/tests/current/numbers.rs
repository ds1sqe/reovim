//! The number the Server gives an edit is not one past the newest that
//! the draft knows, once another Client typed something and undid it.

use super::super::{
    Client, Handle, Reply, Rights, Server, history_finished, history_started,
    text,
};
use super::{Draft, Drafts, Rig, flush_status, history, history_of, settle};

/// The Buffer of `draft`, opened by another Client.
pub fn shared(it: &Drafts, draft: Draft, other: &mut Client) -> Handle {
    let over = it.points(draft, "over");
    other.open(over, Rights::READ.union(Rights::WRITE)).unwrap()
}

/// `count` edits of the other Client, each of them undone again.
fn undone(other: &mut Client, h: Handle, count: usize) {
    for _ in 0..count {
        let edit = text::Edit { at: 0, len: 0, text: "theirs ".into() };
        text::Call(other.tree(), h).replace(edit).unwrap();
    }
    for _ in 0..count {
        history::Call(other.tree(), h).undo().unwrap();
    }
}

fn same_head(it: &Drafts, draft: Draft, other: &mut Client, h: Handle) {
    let shared = history::Call(other.tree(), h).current().unwrap();
    super::check(it, draft, shared.head, shared.published);
}

#[test]
fn a_draft_takes_the_number_its_edit_got() {
    for count in 1..4 {
        let rig = Rig::new("numbers");
        rig.file("note", b"one\n");
        let it = Drafts::over(&rig);
        let mut other = rig.client();
        let draft = it.open(other.resolve("/module/fs/root/note").unwrap());
        let h = shared(&it, draft, &mut other);
        undone(&mut other, h, count);
        it.edit(draft, 0, 0, "A").unwrap();
        it.sync(draft).unwrap();
        same_head(&it, draft, &mut other, h);
        it.walk(draft, true).unwrap();
        undone(&mut other, h, count);
        it.edit(draft, 0, 0, "B").unwrap();
        it.sync(draft).unwrap();
        it.edit(draft, 0, 0, "C").unwrap();
        it.sync(draft).unwrap();
        same_head(&it, draft, &mut other, h);
        assert_eq!(it.bytes(draft.rd), b"CBone\n", "{count}");
    }
}

/// Four edits on their way, and the other Client types and undoes at
/// every turn between them.
#[test]
fn edits_on_their_way_take_the_numbers_they_get() {
    for count in 1..4 {
        let server = Server::new();
        let it = Drafts::hosted(server.host());
        let draft = it.scratch();
        let mut other = server.client();
        let h = shared(&it, draft, &mut other);
        undone(&mut other, h, count);
        let _frame = it.host.wire().frame_scope();
        for (at, letter) in ["A", "B", "C", "D"].into_iter().enumerate() {
            it.edit(draft, at as u64, 0, letter).unwrap();
            it.sync(draft).unwrap();
        }
        for _ in 0..128 {
            it.host.poll_owned();
            undone(&mut other, h, count);
        }
        let status = flush_status(&it, draft);
        assert_eq!((status.pending, &*status.error), (false, ""), "{count}");
        same_head(&it, draft, &mut other, h);
        let step = history_started(&it, draft, 2);
        let moved = history_finished(&it, step);
        assert!(matches!(moved, Reply::Ready(Ok(_))), "{count}: {moved:?}");
        assert_eq!(it.bytes(draft.rd), b"ABC", "{count}");
        it.edit(draft, 3, 0, "E").unwrap();
        settle(&it, draft);
        let over = it.points(draft, "over");
        assert_eq!(other.read_all(over).unwrap(), b"ABCE", "{count}");
        let tree = history_of(&mut other, over);
        assert_eq!(tree.head, it.tree(draft).head, "{count}");
    }
}
