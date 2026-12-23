//! The room itself: large texts, and several Buffers in one budget.

use super::{
    DONE, Handle, Op, Out, Reply, Rig, Rights, STATES, bytes, encode, filled,
    raw_replace, reloaded, text, undo,
};
use crate::{Error, Rd};

const MIB: usize = 1 << 20;
const FULL: Reply<Out> = Reply::Ready(Err(Error::NoSpace));

fn opened(rig: &Rig, name: &str, content: &[u8]) -> (Rd, Handle) {
    let buffer = rig.buffer(rig.file(name, content));
    (buffer, rig.open(buffer, Rights::READ | Rights::WRITE))
}

fn ids(rig: &Rig, h: Handle) -> Vec<u64> {
    rig.tree(h).0.iter().map(|node| node.0).collect()
}

/// The first `len` bytes of the draft.
fn start(rig: &Rig, h: Handle, len: u32) -> Vec<u8> {
    match rig.ok(Op::Read { h, at: 0, len }) {
        Out::Bytes(bytes) => bytes,
        other => panic!("{other:?}"),
    }
}

/// The largest file that opens as a text takes an edit at either end
/// again and again. Four texts of its size are all that is held: the
/// saved one, the one shown and two to go back to.
#[test]
fn the_largest_text_takes_edit_after_edit_in_four_texts_of_memory() {
    let rig = Rig::new("room-largest");
    let (_, h) = opened(&rig, "f", &vec![b'.'; 64 * MIB]);
    for turn in 0..10 {
        let at = if turn % 2 == 0 { turn } else { 64 * MIB as u64 - turn };
        assert_eq!(rig.replace(h, at, 1, "x"), DONE, "edit {turn}");
        let held = ids(&rig, h).len() * 64 * MIB;
        assert!(held <= 256 * MIB, "{held} bytes held after edit {turn}");
    }
    assert_eq!(ids(&rig, h), [1, 9, 10, 11]);
    assert_eq!(undo(&rig, h), DONE);
    assert_eq!(undo(&rig, h), DONE);
    assert_eq!(start(&rig, h, 10), b"x.x.x.x...");
}

/// A text that grew past what opens as one is still written whole.
#[test]
fn a_text_that_grew_past_the_largest_is_saved() {
    let rig = Rig::new("room-grown");
    let (_, h) = opened(&rig, "f", &vec![b'.'; 64 * MIB - 1]);
    assert_eq!(rig.replace(h, 0, 0, "grown "), DONE);
    let status = rig.finish_save(rig.start_save(h, 2));
    assert_eq!((status.error.as_str(), status.revision), ("", 2));
    let saved = rig.disk("f");
    assert_eq!((saved.len(), &saved[..8]), (64 * MIB + 5, &b"grown .."[..]));
}

/// Two files that fill the open texts between them are edited in turn,
/// and each still takes its last edit back.
#[test]
fn two_large_texts_are_edited_in_turn() {
    let rig = Rig::new("room-two");
    let half = vec![b'.'; 32 * MIB];
    let (_, one) = opened(&rig, "one", &half);
    let (_, two) = opened(&rig, "two", &half);
    for turn in 0..8 {
        assert_eq!(rig.replace(one, turn, 1, "a"), DONE, "one, {turn}");
        assert_eq!(rig.replace(two, turn, 1, "b"), DONE, "two, {turn}");
    }
    let held = ids(&rig, one).len() + ids(&rig, two).len();
    assert_eq!(held * 32 * MIB, 256 * MIB);
    assert_eq!(undo(&rig, one), DONE);
    assert_eq!(undo(&rig, two), DONE);
    assert_eq!(start(&rig, one, 9), b"aaaaaaa..");
    assert_eq!(start(&rig, two, 9), b"bbbbbbb..");
}

/// Files that are far more than one file may be, all open at once, take
/// edit after edit as one alone does, and each takes its last one back.
#[test]
fn many_texts_are_edited_as_one_is() {
    for (count, size) in [(3, 14 * MIB), (5, 30 * MIB)] {
        let rig = Rig::new("room-many");
        let content = vec![b'.'; size];
        let open = |i: usize| opened(&rig, &format!("f{i}"), &content).1;
        let all: Vec<Handle> = (0..count).map(open).collect();
        // Round after round, each file once in every one.
        for (turn, &h) in all.iter().cycle().take(4 * count).enumerate() {
            let at = (turn / count) as u64;
            assert_eq!(rig.replace(h, at, 1, "x"), DONE, "{count}");
        }
        let held: usize = all.iter().map(|&h| ids(&rig, h).len()).sum();
        let room = (256 * MIB).max(4 * count * size);
        assert!(held * size <= room, "{count}: {held} texts");
        for &h in &all {
            assert_eq!(undo(&rig, h), DONE, "{count}");
            assert_eq!(start(&rig, h, 5), b"xxx..", "{count}");
        }
    }
}

/// Texts emptied and not saved still have the saved ones to keep, and
/// take another edit.
#[test]
fn emptied_texts_still_take_an_edit() {
    let rig = Rig::new("room-emptied");
    let content = vec![b'.'; 64 * MIB];
    let open = |i: usize| opened(&rig, &format!("f{i}"), &content).1;
    let all: Vec<Handle> = (0..4).map(open).collect();
    for &h in &all {
        assert_eq!(rig.replace(h, 0, 64 << 20, ""), DONE);
        assert_eq!(rig.replace(h, 0, 0, "new"), DONE);
        assert_eq!(start(&rig, h, 9), b"new");
    }
}

/// The worst case in memory: 256 MiB of open texts and four times as
/// much held for them. Another byte does not open, nor read again.
#[test]
fn open_texts_are_bounded_and_so_is_what_is_held() {
    let rig = Rig::new("room-open");
    let content = vec![b'.'; 64 * MIB];
    let open = |i: usize| opened(&rig, &format!("f{i}"), &content).1;
    let all: Vec<Handle> = (0..3).map(open).collect();
    let (_, last) = opened(&rig, "last", &vec![b'.'; 64 * MIB - 3]);
    let (_, small) = opened(&rig, "small", b"abc");
    let past = rig.file("past", b"x");
    assert_eq!(rig.open_call(past), FULL);
    rig.file("small", b"four");
    let status = reloaded(&rig, small, 0, encode(&1_u64));
    assert_eq!(status.error, "NoSpace");
    for turn in 0..6 {
        for &h in all.iter().chain([&last]) {
            assert_eq!(rig.replace(h, turn, 1, "x"), DONE);
        }
        assert_eq!(rig.replace(small, 0, 1, "x"), DONE);
    }
    let large = all.iter().chain([&last]);
    let held: usize = large.map(|&h| ids(&rig, h).len()).sum();
    assert!(held <= 16, "{held} texts of 64 MiB, 1 GiB at most");
}

/// A file that grew past what opens as a text is not read again as one.
#[test]
fn a_file_that_grew_past_the_largest_is_not_read_again() {
    let rig = Rig::new("room-regrown");
    let (_, h) = opened(&rig, "f", b"abc");
    rig.file("f", &vec![b'.'; 64 * MIB + 1]);
    let status = reloaded(&rig, h, 0, encode(&1_u64));
    assert_eq!((status.error.as_str(), status.revision), ("NoSpace", 1));
    rig.file("f", &vec![b'.'; 64 * MIB]);
    let status = reloaded(&rig, h, 0, encode(&1_u64));
    assert_eq!((status.error.as_str(), status.revision), ("", 2));
}

/// Room comes from the Buffer with the most undo, its oldest state
/// first, and not from the one that asks.
#[test]
fn the_buffer_with_the_most_undo_gives_way_first() {
    let rig = Rig::with_limit("room-most", 30);
    let (_, long) = opened(&rig, "long", b"12345");
    let (_, short) = opened(&rig, "short", b"a");
    for at in 0..3 {
        assert_eq!(rig.replace(long, at, 1, "x"), DONE, "20 and 1");
    }
    for _ in 0..9 {
        assert_eq!(rig.replace(short, 0, 1, "b"), DONE, "20 and 10");
    }
    assert_eq!(ids(&rig, long), [1, 2, 3, 4], "the limit is full");
    assert_eq!(rig.replace(short, 0, 1, "c"), DONE, "one past it");
    assert_eq!(ids(&rig, long), [1, 3, 4]);
    assert_eq!(ids(&rig, short).len(), 11, "it lost nothing");
    // Six more than are left: five of its own, and then the most is
    // in the other one again.
    assert_eq!(rig.write(short, 0, b"0123456789"), Reply::ok(Out::Len(10)));
    assert_eq!(ids(&rig, long), [1, 4]);
    assert_eq!(ids(&rig, short), [1, 7, 8, 9, 10, 11, 12]);
}

/// A Client numbers the next state from the newest one it was told
/// of, so no other Buffer takes that one, and no number comes twice.
#[test]
fn another_buffer_never_takes_the_newest_state() {
    let rig = Rig::with_limit("room-newest", 20);
    let (_, one) = opened(&rig, "one", b"12345");
    assert_eq!(rig.replace(one, 0, 1, "x"), DONE);
    assert_eq!(undo(&rig, one), DONE);
    let (_, two) = opened(&rig, "two", b"123456");
    let before = (rig.tree(one), rig.tree(two));
    assert_eq!(rig.replace(two, 0, 1, "x"), FULL, "16 and 6");
    assert_eq!((rig.tree(one), rig.tree(two)), before);
    // Its own change may take it, and still counts on from it.
    assert_eq!(rig.replace(one, 0, 1, "12345"), DONE, "9 for 5 and 4 left");
    assert_eq!(ids(&rig, one), [1, 3]);
}

/// A state that goes because there are too many gives its bytes back:
/// nine are left before the last edits and after them.
#[test]
fn a_state_past_the_most_gives_its_bytes_back() {
    let limit = 5 * usize::try_from(STATES).unwrap() + 9;
    let rig = Rig::with_limit("room-states", limit);
    let (_, h) = opened(&rig, "f", text(1).as_bytes());
    filled(&rig, h, 1, STATES + 3);
    let kept = ids(&rig, h);
    rig.buffer(rig.file("nine", b"123456789"));
    assert_eq!(ids(&rig, h), kept);
    rig.buffer(rig.file("one", b"1"));
    assert_eq!(ids(&rig, h).len(), kept.len() - 1);
}

/// The patches of a file kept as patches take their room the same way.
#[test]
fn a_large_files_patches_take_a_texts_undo() {
    let rig = Rig::with_limit("room-patches", 600_000);
    let (_, h) = opened(&rig, "f", &vec![b'.'; 100_000]);
    for at in 0..3 {
        assert_eq!(rig.replace(h, at, 1, "x"), DONE);
    }
    let (_, large) = rig.large();
    assert_eq!(ids(&rig, h), [1, 3, 4], "its blocks took one");
    let edit = bytes::Edit { at: 0, len: 0, bytes: vec![b'x'; 60_000] };
    let made = raw_replace(&rig, large, 1, vec![edit]);
    assert_eq!(made, Reply::ok(Out::Bytes(encode(&2_u64))));
    assert_eq!(ids(&rig, h), [1, 4]);
}

/// A reload that needs room takes the oldest states for it.
#[test]
fn a_reload_in_a_full_budget_takes_undo() {
    let rig = Rig::with_limit("room-reload", 20);
    let (_, h) = opened(&rig, "f", b"abcde");
    for at in 0..3 {
        assert_eq!(rig.replace(h, at, 1, "x"), DONE, "20 held");
    }
    assert_eq!(rig.save(h), DONE);
    rig.file("f", b"new");
    let status = reloaded(&rig, h, 0, encode(&4_u64));
    assert_eq!((status.error.as_str(), status.revision), ("", 5));
    assert_eq!(ids(&rig, h), [2, 3, 4, 5]);
    assert_eq!(start(&rig, h, 9), b"new");
}
