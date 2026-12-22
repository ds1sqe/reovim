//! A large file's states are patches on their parent: what its
//! children, a running save and the budget keep of a dropped one.

use super::super::{Out, Reply, Rig, Rights, bytes, encode, raw_replace};
use super::{DONE, Error, Handle, Op, STATES, goto};

fn letter(at: u64, text: &str) -> Vec<bytes::Edit> {
    vec![bytes::Edit { at, len: 1, bytes: text.into() }]
}

fn edited(rig: &Rig, h: Handle, head: u64, edits: Vec<bytes::Edit>) {
    let made = Reply::ok(Out::Bytes(encode(&(head + 1))));
    assert_eq!(raw_replace(rig, h, head, edits), made);
}

/// Empty edits, each a state, from `head` up to `to`.
fn filled(rig: &Rig, h: Handle, head: u64, to: u64) {
    for head in head..to {
        edited(rig, h, head, vec![]);
    }
}

fn saved(rig: &Rig, job: Handle, revision: u64) {
    let status = rig.finish_save(job);
    assert_eq!((status.error.as_str(), status.revision), ("", revision));
    rig.ok(Op::Close { h: job });
}

#[test]
fn a_large_save_started_before_a_drop_still_reports_done() {
    let rig = Rig::new("large-bound-save");
    let (_, h) = rig.large();
    edited(&rig, h, 1, letter(0, "S"));
    let job = rig.start_save(h, 2);
    filled(&rig, h, 2, STATES + 1);
    let ids: Vec<u64> = rig.tree(h).0.iter().map(|n| n.0).collect();
    assert_eq!(ids[..3], [1, 2, 4], "3 went, not what the save publishes");
    saved(&rig, job, 2);
    assert_eq!(rig.tree(h).2, 2);
}

/// 4 and 5 are children of 3, and 6 of 2. 3 is dropped before its own
/// parent 2, which a save had published. Each branch keeps the patches
/// of what it was made on, once and in order.
#[test]
fn every_branch_keeps_the_patches_of_every_state_dropped_before_them() {
    let rig = Rig::new("large-bound-shared");
    let (_, h) = rig.large();
    edited(&rig, h, 1, letter(0, "S"));
    saved(&rig, rig.start_save(h, 2), 2);
    edited(&rig, h, 2, letter(1, "T"));
    edited(&rig, h, 3, letter(2, "A"));
    assert_eq!(goto(&rig, h, 3), DONE);
    let made = raw_replace(&rig, h, 3, letter(3, "R"));
    assert_eq!(made, Reply::ok(Out::Bytes(encode(&5_u64))));
    assert_eq!(goto(&rig, h, 2), DONE);
    let made = raw_replace(&rig, h, 2, letter(4, "!"));
    assert_eq!(made, Reply::ok(Out::Bytes(encode(&6_u64))));
    filled(&rig, h, 6, STATES + 2);
    let (nodes, ..) = rig.tree(h);
    let kept: Vec<_> = nodes[..4].iter().map(|n| (n.0, n.1)).collect();
    assert_eq!(kept, [(2, 0), (4, 2), (5, 2), (6, 2)], "1 and 3 went");
    saved(&rig, rig.start_save(h, STATES + 2), STATES + 2);
    filled(&rig, h, STATES + 2, STATES + 3);
    let (nodes, ..) = rig.tree(h);
    let kept: Vec<_> = nodes[..3].iter().map(|n| (n.0, n.1)).collect();
    assert_eq!(kept, [(4, 0), (5, 0), (6, 0)], "2 went");
    for (revision, text) in
        [(4, b"STArt"), (6, b"Star!"), (5, b"STaRt"), (6, b"Star!")]
    {
        assert_eq!(goto(&rig, h, revision), DONE);
        assert_eq!(rig.raw_read(h, revision, 0, 5), text);
    }
}

/// The patches of an edit cost more than its bytes alone, so one that
/// passes the first look at the budget can still find no room. It is
/// refused at every limit where it would go past.
#[test]
fn a_large_edit_never_takes_more_than_the_budget() {
    let (mut taken, mut refused) = (0, 0);
    for limit in ((4 << 16)..(4 << 16) + 1600).step_by(16) {
        let rig = Rig::with_limit("large-bound-budget", limit);
        let file = std::fs::File::create(rig.dir.0.join("large")).unwrap();
        file.set_len(100_000_000).unwrap();
        let opened = rig.open_call(rig.lookup(rig.root, "large"));
        let Reply::Ready(Ok(Out::Bytes(buffer))) = opened else { continue };
        let buffer = reovim_sdk::decode(&buffer).unwrap();
        let h = rig.open(buffer, Rights::READ | Rights::WRITE);
        match raw_replace(&rig, h, 1, letter(0, "S")) {
            Reply::Ready(Ok(_)) => taken += 1,
            _ => refused += 1,
        }
        let past = rig.open_call(rig.file("past", &[b'x'; 1600]));
        assert_eq!(past, Reply::err(Error::NoSpace), "limit {limit}");
    }
    assert!(taken > 0 && refused > 0, "{taken} taken, {refused} refused");
}

/// An edit taken back and made anew leaves a state without children
/// each time: once dropped, such a state costs nothing more.
#[test]
fn undone_edits_of_a_large_file_never_fill_the_budget() {
    let rig = Rig::with_limit("large-bound-leaves", 4 << 20);
    let (_, h) = rig.large();
    let mut head = 1_u64;
    for _ in 0..20_000 {
        let made = raw_replace(&rig, h, 1, letter(0, "S"));
        head += 1;
        assert_eq!(made, Reply::ok(Out::Bytes(encode(&head))));
        assert_eq!(goto(&rig, h, 1), DONE);
    }
    assert_eq!(rig.tree(h).0.len() as u64, STATES);
}

/// A reload starts a tree of its own. When its first state and the last
/// of the old one are dropped, no walk reaches the old bytes, and the
/// branches made since still reach each other.
#[test]
fn a_reloaded_large_file_stays_apart_from_its_old_states_at_the_bound() {
    let rig = Rig::new("large-bound-reload");
    let (_, h) = rig.large();
    edited(&rig, h, 1, letter(0, "S"));
    saved(&rig, rig.start_save(h, 2), 2);
    assert_eq!(super::super::refresh::reload_large(&rig, h, 2), Ok(()));
    edited(&rig, h, 3, letter(1, "T"));
    assert_eq!(goto(&rig, h, 3), DONE);
    let made = raw_replace(&rig, h, 3, letter(2, "A"));
    assert_eq!(made, Reply::ok(Out::Bytes(encode(&5_u64))));
    let old = Reply::err(Error::Invalid);
    assert_eq!((goto(&rig, h, 1), goto(&rig, h, 2)), (old.clone(), old));
    saved(&rig, rig.start_save(h, 5), 5);
    filled(&rig, h, 5, STATES + 3);
    let (nodes, ..) = rig.tree(h);
    let kept: Vec<_> = nodes[..3].iter().map(|n| (n.0, n.1)).collect();
    assert_eq!(kept, [(4, 0), (5, 0), (6, 5)], "1, 2 and 3 went");
    for (revision, text) in [(4, b"STart"), (5, b"StArt"), (4, b"STart")] {
        assert_eq!(goto(&rig, h, revision), DONE);
        assert_eq!(rig.raw_read(h, revision, 0, 5), text);
    }
}
