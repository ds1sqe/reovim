//! Undo and redo that a frame leaves to a later turn, in a draft that is
//! behind another Client.

use super::super::{
    Drafts, Error, Reply, Rights, Server, flush_status, history,
    history_finished, history_started, text,
};

#[test]
fn a_deferred_step_behind_another_client_moves_nothing() {
    for method in [2, 3] {
        let server = Server::new();
        let it = Drafts::hosted(server.host());
        let draft = it.scratch();
        it.edit(draft, 0, 0, "mine").unwrap();
        it.sync(draft).unwrap();
        let over = it.points(draft, "over");
        let mut other = server.client();
        let h = other.open(over, Rights::READ.union(Rights::WRITE)).unwrap();
        let edit = text::Edit { at: 0, len: 0, text: "theirs ".into() };
        text::Call(other.tree(), h).replace(edit).unwrap();
        let mut shared = history::Call(other.tree(), h);
        if method == 3 {
            // There is a state to go on to.
            shared.undo().unwrap();
            shared.undo().unwrap();
        }
        let before = shared.tree().unwrap();
        let _frame = it.host.wire().frame_scope();
        let step = history_started(&it, draft, method);
        let stale = Reply::err(Error::Stale);
        assert_eq!(history_finished(&it, step), stale, "{method}");
        let mut shared = history::Call(other.tree(), h);
        assert_eq!(shared.tree().unwrap(), before, "{method}");
        assert_eq!(it.bytes(draft.rd), b"mine", "{method}");
        assert_eq!(flush_status(&it, draft).error, "stale", "{method}");
    }
}
