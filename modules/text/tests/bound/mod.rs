//! Past its declared 4,096 states a History drops its oldest ones: an
//! edit is still taken, the tree still reads and ids are never reused.

use super::{
    DONE, Error, Handle, Node, Op, Out, Reply, Rig, Rights, bytes, encode,
    node, raw_replace,
};
use reovim_text_api::SEVERAL;

mod loads;
mod model;
mod openings;
mod patches;
mod room;

const STATES: u64 = reovim_text_api::HISTORY_STATES as u64;
const INVALID: Reply<Out> = Reply::Ready(Err(Error::Invalid));

/// What revision `n` of [`filled`] holds.
fn text(n: u64) -> String {
    format!("{n:05}")
}

/// A Buffer over `00001` and a handle on it.
fn opened(rig: &Rig) -> Handle {
    let buffer = rig.buffer(rig.file("note", text(1).as_bytes()));
    rig.open(buffer, Rights::READ | Rights::WRITE)
}

/// One `text.replace` for each revision after `head` up to `to`.
fn filled(rig: &Rig, h: Handle, head: u64, to: u64) {
    for n in head + 1..=to {
        assert_eq!(rig.replace(h, 0, 5, &text(n)), DONE, "revision {n}");
    }
}

fn draft(rig: &Rig, h: Handle) -> String {
    let Out::Bytes(bytes) = rig.ok(Op::Read { h, at: 0, len: 64 }) else {
        panic!("draft")
    };
    String::from_utf8(bytes).unwrap()
}

fn goto(rig: &Rig, h: Handle, revision: u64) -> Reply<Out> {
    rig.history(h, 1, encode(&revision))
}

fn undo(rig: &Rig, h: Handle) -> Reply<Out> {
    rig.history(h, 2, Vec::new())
}

/// The end of a reload: `refresh.start` as method 0 of its own api, or
/// the forced one as method 1 of `recovery`.
fn reloaded(
    rig: &Rig,
    h: Handle,
    method: u16,
    input: Vec<u8>,
) -> reovim_module_text::refresh::Status {
    let api = match method {
        0 => reovim_module_text::refresh::hash(),
        _ => reovim_text_api::recovery::hash(),
    };
    let Out::Bytes(wire) = rig.ok(Op::Call { h, api, method, input }) else {
        panic!("reload");
    };
    ended(rig, rig.open(reovim_sdk::decode(&wire).unwrap(), Rights::READ))
}

fn ended(rig: &Rig, job: Handle) -> reovim_module_text::refresh::Status {
    loop {
        let read = rig.ok(Op::Read { h: job, at: 0, len: 128 });
        let Out::Bytes(wire) = read else { panic!("reload status") };
        let status: reovim_module_text::refresh::Status =
            reovim_sdk::decode(&wire).unwrap();
        if status.done {
            rig.ok(Op::Close { h: job });
            return status;
        }
    }
}

/// The tree after one edit past the bound, however it was made: the
/// oldest state that is neither head nor published is gone, its child
/// hangs from the state before it and the new one is numbered on.
fn dropped_one(rig: &Rig, h: Handle, label: &str) {
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (STATES + 1, 1), "{label}");
    assert_eq!(nodes.len() as u64, STATES, "{label}: the declared bound");
    assert_eq!(nodes[..2], [node(1, 0, "open"), node(3, 1, SEVERAL)]);
    assert_eq!(nodes.last(), Some(&node(STATES + 1, STATES, label)));
}

#[test]
fn every_edit_path_takes_a_state_past_the_bound() {
    let rig = Rig::new("bound-paths");
    let fresh = |name: &str| {
        let buffer = rig.buffer(rig.file(name, text(1).as_bytes()));
        let h = rig.open(buffer, Rights::READ | Rights::WRITE);
        filled(&rig, h, 1, STATES);
        h
    };
    let h = fresh("replace");
    assert_eq!(rig.replace(h, 0, 5, "after"), DONE);
    dropped_one(&rig, h, "replace");
    let h = fresh("many");
    assert_eq!(rig.replace_many(h, STATES, &[(0, 5, "after")]), DONE);
    dropped_one(&rig, h, "replace");
    let h = fresh("write");
    assert_eq!(rig.write(h, 0, b"after"), Reply::ok(Out::Len(5)));
    dropped_one(&rig, h, "write");
    let h = fresh("raw");
    let edit = bytes::Edit { at: 0, len: 5, bytes: b"after".to_vec() };
    assert_eq!(
        raw_replace(&rig, h, STATES, vec![edit]),
        Reply::ok(Out::Bytes(encode(&(STATES + 1))))
    );
    dropped_one(&rig, h, "replace");
    assert_eq!(draft(&rig, h), "after");
}

/// The first state stays while it is the published one, so each child
/// left without its parent shows that first state: its closest kept
/// ancestor. Ids keep counting, undo and redo follow them, and undo
/// ends at the first state.
#[test]
fn a_child_shows_its_closest_kept_ancestor_and_ids_keep_counting() {
    let rig = Rig::new("bound-ancestor");
    let h = opened(&rig);
    filled(&rig, h, 1, STATES + 4);
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (STATES + 4, 1));
    assert_eq!(nodes.len() as u64, STATES);
    assert_eq!(nodes[..2], [node(1, 0, "open"), node(6, 1, SEVERAL)]);
    assert!(nodes.windows(2).all(|pair| pair[0].0 < pair[1].0), "ascending");
    assert_eq!(goto(&rig, h, 5), INVALID, "a dropped id is never reused");
    assert_eq!(undo(&rig, h), DONE);
    assert_eq!(draft(&rig, h), text(STATES + 3));
    assert_eq!(rig.history(h, 3, Vec::new()), DONE, "redo");
    assert_eq!(draft(&rig, h), text(STATES + 4));
    assert_eq!(goto(&rig, h, 6), DONE);
    assert_eq!(draft(&rig, h), text(6));
    assert_eq!(undo(&rig, h), DONE, "to the closest kept ancestor");
    assert_eq!(draft(&rig, h), text(1));
    assert_eq!(undo(&rig, h), INVALID, "the oldest change");
    filled(&rig, h, STATES + 4, STATES + 5);
    let (nodes, head, _) = rig.tree(h);
    assert_eq!(head, STATES + 5);
    assert_eq!(nodes.last(), Some(&node(STATES + 5, 1, "replace")));
    assert_eq!(nodes[1], node(7, 1, SEVERAL), "6 made way for it");
}

/// Once a save has moved `published` off the first state, that state
/// can go too: its children show parent 0, so a reader sees a gap in
/// the ids and more than one root, and undo stops at each of them.
#[test]
fn after_a_drop_a_reader_sees_gaps_and_roots_and_undo_stops_at_each() {
    let rig = Rig::new("bound-roots");
    let h = opened(&rig);
    filled(&rig, h, 1, 2);
    assert_eq!(undo(&rig, h), DONE);
    filled(&rig, h, 2, STATES);
    assert_eq!(rig.save(h), DONE);
    filled(&rig, h, STATES, STATES + 1);
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (STATES + 1, STATES));
    let roots: Vec<&Node> = nodes.iter().filter(|n| n.1 == 0).collect();
    assert_eq!(roots, [&node(2, 0, SEVERAL), &node(3, 0, SEVERAL)]);
    assert_eq!(nodes[2], node(4, 3, "replace"));
    for root in [2, 3] {
        assert_eq!(goto(&rig, h, root), DONE);
        assert_eq!(draft(&rig, h), text(root));
        assert_eq!(undo(&rig, h), INVALID, "root {root} is an oldest change");
    }
    assert_eq!(goto(&rig, h, STATES + 1), DONE);
    filled(&rig, h, STATES + 1, STATES + 3);
    let (nodes, ..) = rig.tree(h);
    assert_eq!(nodes[0], node(4, 0, SEVERAL), "2 and 3 went in turn");
    assert_eq!(rig.disk("note"), text(STATES).as_bytes());
}

#[test]
fn a_save_started_before_a_drop_still_reports_done() {
    let rig = Rig::new("bound-save");
    let h = opened(&rig);
    filled(&rig, h, 1, 2);
    let job = rig.start_save(h, 2);
    filled(&rig, h, 2, STATES + 1);
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (STATES + 1, 1), "not yet published");
    assert_eq!(
        nodes[..3],
        [node(1, 0, "open"), node(2, 1, "replace"), node(4, 2, SEVERAL)],
        "3 went: 2 is what the running save will publish"
    );
    let status = rig.finish_save(job);
    assert_eq!((status.error.as_str(), status.revision), ("", 2));
    assert_eq!(rig.tree(h).2, 2);
    assert_eq!(rig.disk("note"), text(2).as_bytes());
    rig.ok(Op::Close { h: job });
    filled(&rig, h, STATES + 1, STATES + 3);
    let (nodes, ..) = rig.tree(h);
    assert_eq!(nodes[..2], [node(2, 0, SEVERAL), node(5, 2, SEVERAL)]);
}

/// 16 bytes for every state: `abc` published, then one byte more each
/// edit. The edit that no longer fits takes the place of the oldest
/// states that are neither head nor published, and their bytes come
/// back to the budget.
#[test]
fn a_buffer_at_its_byte_limit_drops_its_oldest_states_for_an_edit() {
    let rig = Rig::with_limit("bound-bytes", 16);
    let buffer = rig.buffer(rig.file("f", b"abc"));
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert_eq!(rig.replace(h, 3, 0, "d"), DONE, "3 + 4 held");
    assert_eq!(rig.replace(h, 4, 0, "e"), DONE, "3 + 4 + 5 held");
    assert_eq!(rig.replace(h, 5, 0, "f"), DONE, "6 past the 4 left");
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (4, 1));
    assert_eq!(
        nodes,
        [node(1, 0, "open"), node(3, 1, SEVERAL), node(4, 3, "replace")]
    );
    assert_eq!(rig.read(buffer), b"abcdef");
    rig.buffer(rig.file("two", b"12"));
    assert_eq!(rig.tree(h).0, nodes, "3 + 5 + 6 held, 2 left");
    assert_eq!(undo(&rig, h), DONE);
    assert_eq!(rig.read(buffer), b"abcde");
    let full = rig.open_call(rig.file("one", b"1"));
    assert_eq!(full, Reply::err(Error::NoSpace), "the newest stays");
}

/// One edit may take the place of several states. All their bytes come
/// back: 3 + 6 + 10 of 20 are held after it, and one is left.
#[test]
fn an_edit_that_displaces_several_states_gets_all_their_bytes() {
    let rig = Rig::with_limit("bound-several", 20);
    let buffer = rig.buffer(rig.file("f", b"abc"));
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    for at in 3..6 {
        assert_eq!(rig.replace(h, at, 0, "x"), DONE, "3 + 4 + 5 + 6 held");
    }
    assert_eq!(rig.write(h, 0, b"0123456789"), Reply::ok(Out::Len(10)));
    let kept = [node(1, 0, "open"), node(4, 1, SEVERAL), node(5, 4, "write")];
    assert_eq!(rig.tree(h).0, kept);
    rig.buffer(rig.file("one", b"1"));
    assert_eq!(rig.tree(h).0, kept);
    rig.buffer(rig.file("more", b"1"));
    assert_eq!(rig.tree(h).0, [node(1, 0, "open"), node(5, 1, SEVERAL)]);
}

/// A running save holds back its own Buffer's revision, not the one
/// of the same number in another Buffer.
#[test]
fn a_save_of_one_buffer_keeps_no_state_of_another() {
    let rig = Rig::with_limit("bound-other", 20);
    let open = |name: &str| {
        let buffer = rig.buffer(rig.file(name, b"abc"));
        rig.open(buffer, Rights::READ | Rights::WRITE)
    };
    let (one, two) = (open("one"), open("two"));
    assert_eq!(rig.replace(two, 0, 1, ""), DONE);
    let job = rig.start_save(two, 2);
    assert_eq!(rig.replace(one, 3, 0, "d"), DONE, "8 and 4 held");
    assert_eq!(rig.replace(one, 4, 0, "e"), DONE, "and 5: 3 left");
    assert_eq!(rig.replace(one, 5, 0, "f"), DONE);
    let ids: Vec<u64> = rig.tree(one).0.iter().map(|n| n.0).collect();
    assert_eq!(ids, [1, 3, 4]);
    assert_eq!(rig.finish_save(job).error, "");
}

/// A reloaded text is charged like any other: once a save published a
/// later one it makes way, and gives its six bytes back.
#[test]
fn a_dropped_reload_gives_its_bytes_back() {
    let rig = Rig::with_limit("bound-reload", 20);
    let buffer = rig.buffer(rig.file("f", b"abcd"));
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    rig.file("f", b"123456");
    assert_eq!(reloaded(&rig, h, 0, encode(&1_u64)).error, "");
    assert_eq!(rig.replace(h, 6, 0, "7"), DONE, "4 + 6 + 7 held");
    assert_eq!(rig.save(h), DONE);
    assert_eq!(rig.replace(h, 7, 0, "8"), DONE, "8 past 3 left and 4 back");
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (4, 3));
    assert_eq!(nodes, [node(3, 0, SEVERAL), node(4, 3, "replace")]);
}

#[test]
fn an_edit_no_drop_can_fit_is_refused_and_loses_no_history() {
    let rig = Rig::with_limit("bound-refused", 16);
    let buffer = rig.buffer(rig.file("f", b"abc"));
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert_eq!(rig.replace(h, 3, 0, "d"), DONE);
    assert_eq!(rig.replace(h, 4, 0, "e"), DONE, "3 + 4 + 5 held");
    let before = rig.tree(h);
    let big = rig.write(h, 0, b"0123456789");
    assert_eq!(big, Reply::err(Error::NoSpace), "10 past 4 left and 4 back");
    assert_eq!(rig.tree(h), before, "nothing was dropped for it");
    assert_eq!(rig.read(buffer), b"abcde");
    assert_eq!(rig.write(h, 0, b"01234567"), Reply::ok(Out::Len(8)));
    assert_eq!(rig.tree(h).0.len(), 3, "2 made way for the 8 that fit");
}

/// A discarded branch stays closed to redo when its first state is
/// dropped: the child that takes its place is as discarded as it was.
#[test]
fn redo_still_stops_at_a_discarded_branch_whose_first_state_went() {
    use reovim_text_api::recovery::{Guard, Restore, hash};
    let rig = Rig::new("bound-discard");
    let source = rig.file("note", text(1).as_bytes());
    let h = rig.open(rig.buffer(source), Rights::READ | Rights::WRITE);
    filled(&rig, h, 1, 3);
    let guard = Guard { source, head: 3, published: 1 };
    let input = encode(&Restore { guard, target: 1 });
    assert_eq!(rig.submit(Op::Call { h, api: hash(), method: 2, input }), DONE);
    assert_eq!(rig.history(h, 3, Vec::new()), INVALID, "2 is discarded");
    assert_eq!(goto(&rig, h, 3), DONE);
    filled(&rig, h, 3, STATES + 1);
    assert_eq!(rig.tree(h).0[1], node(3, 1, SEVERAL), "2 made way");
    assert_eq!(goto(&rig, h, 1), DONE);
    assert_eq!(rig.history(h, 3, Vec::new()), INVALID, "3 took its place");
}

/// A reload at the bound is one more state like any other, and the
/// state it displaces gives its five bytes back: 4,096 of five are
/// held, nine are left, and the reload's seven leave seven again.
#[test]
fn a_refresh_at_the_bound_installs_and_drops_the_oldest_state() {
    let limit = 5 * usize::try_from(STATES).unwrap() + 9;
    let rig = Rig::with_limit("bound-refresh", limit);
    let h = opened(&rig);
    filled(&rig, h, 1, STATES);
    assert_eq!(rig.save(h), DONE);
    std::fs::write(rig.dir.0.join("note"), b"outside").unwrap();
    let status = reloaded(&rig, h, 0, encode(&STATES));
    assert_eq!((status.error.as_str(), status.revision), ("", STATES + 1));
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (STATES + 1, STATES + 1));
    assert_eq!(nodes.len() as u64, STATES);
    assert_eq!(nodes[0], node(2, 0, SEVERAL));
    assert_eq!(nodes.last(), Some(&node(STATES + 1, STATES, "refresh")));
    assert_eq!(draft(&rig, h), "outside");
    rig.buffer(rig.file("seven", b"1234567"));
    assert_eq!(rig.tree(h).0, nodes, "seven were left");
    rig.buffer(rig.file("one", b"1"));
    assert_eq!(rig.tree(h).0[0], node(3, 0, SEVERAL));
}

/// A large file's states are patches on their parent, so the oldest
/// one hands its patches to each child: both branches still restore.
#[test]
fn a_large_history_gives_a_dropped_states_patches_to_its_children() {
    let rig = Rig::new("large-history-bound");
    let (_, h) = rig.large();
    let edit = |at, text: &[u8]| {
        vec![bytes::Edit { at, len: 1, bytes: text.to_vec() }]
    };
    let made = |head| Reply::ok(Out::Bytes(encode(&head)));
    assert_eq!(raw_replace(&rig, h, 1, edit(0, b"S")), made(2_u64));
    assert_eq!(raw_replace(&rig, h, 2, edit(0, b"X")), made(3));
    assert_eq!(goto(&rig, h, 2), DONE);
    assert_eq!(raw_replace(&rig, h, 2, edit(2, b"A")), made(4));
    for head in 4..STATES {
        assert_eq!(raw_replace(&rig, h, head, vec![]), made(head + 1));
    }
    assert_eq!(raw_replace(&rig, h, STATES, edit(4, b"T")), made(STATES + 1));
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (STATES + 1, 1));
    assert_eq!(nodes.len() as u64, STATES);
    assert_eq!(
        nodes[..3],
        [node(1, 0, "open"), node(3, 1, SEVERAL), node(4, 1, SEVERAL)],
        "both children of 2 hang from 1"
    );
    assert_eq!(rig.raw_read(h, STATES + 1, 0, 5), b"StArT");
    assert_eq!(goto(&rig, h, 2), INVALID);
    assert_eq!(goto(&rig, h, 3), DONE);
    assert_eq!(rig.raw_read(h, 3, 0, 5), b"Xtart", "S, then X over it");
    assert_eq!(undo(&rig, h), DONE, "one step over the dropped state");
    assert_eq!(rig.raw_read(h, 1, 0, 5), b"start");
    assert_eq!(goto(&rig, h, 4), DONE);
    assert_eq!(rig.raw_read(h, 4, 0, 5), b"StArt");
    assert_eq!(goto(&rig, h, STATES + 1), DONE);
    assert_eq!(rig.raw_read(h, STATES + 1, 0, 5), b"StArT");
}
