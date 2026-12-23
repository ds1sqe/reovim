//! The room itself: large texts, and several Buffers in one budget.

use super::{
    DONE, Handle, Op, Out, Reply, Rig, Rights, STATES, bytes, encode, ended,
    filled, raw_replace, reloaded, text, undo,
};
use crate::{Error, Rd};
use reovim_text_api::leaving::{self, Left};
use std::time::Duration;

const MIB: usize = 1 << 20;
const FULL: Reply<Out> = Reply::Ready(Err(Error::NoSpace));

fn opened(rig: &Rig, name: &str, content: &[u8]) -> (Rd, Handle) {
    let buffer = rig.buffer(rig.file(name, content));
    (buffer, rig.open(buffer, Rights::READ | Rights::WRITE))
}

/// `name` opened as it is on the disk.
fn opened_now(rig: &Rig, name: &str) -> (Rd, Handle) {
    let buffer = rig.buffer(rig.lookup(rig.root, name));
    (buffer, rig.open(buffer, Rights::READ | Rights::WRITE))
}

fn ids(rig: &Rig, h: Handle) -> Vec<u64> {
    rig.tree(h).0.iter().map(|node| node.0).collect()
}

/// The files of `rig` this process has open.
#[cfg(target_os = "linux")]
fn descriptors(rig: &Rig) -> usize {
    let ours = |entry: &std::io::Result<std::fs::DirEntry>| {
        let link = entry.as_ref().unwrap().path();
        let to = std::fs::read_link(link);
        to.is_ok_and(|to| to.starts_with(&rig.dir.0))
    };
    std::fs::read_dir("/proc/self/fd").unwrap().filter(ours).count()
}

/// Opening a text and asking how long its file is leave no file open.
/// Only one read a part at a time holds its own.
#[cfg(target_os = "linux")]
#[test]
fn a_length_and_a_text_leave_no_file_open() {
    let rig = Rig::with_limit("room-descriptors", 20);
    let idle = descriptors(&rig);
    let (_, h) = opened(&rig, "f", b"12345678");
    assert_eq!(descriptors(&rig), idle, "opened");
    let next = rig.file("next", &[b'.'; 16]);
    assert_eq!(rig.open_call(next), FULL);
    assert_eq!(descriptors(&rig), idle, "refused");
    assert!(leaving(&rig, next, &[]).is_ok());
    assert_eq!(descriptors(&rig), idle, "asked");
    rig.ok(Op::Close { h });
    // Another time, so the bytes are compared.
    std::fs::remove_file(rig.dir.0.join("f")).unwrap();
    rig.file("f", b"12345678");
    rig.buffer(next);
    assert_eq!(descriptors(&rig), idle, "compared");
    let rig = Rig::new("room-descriptor");
    rig.buffer(rig.file("large", &vec![b'.'; 64 * MIB + 1]));
    assert_eq!(descriptors(&rig), idle + 1, "the count sees one");
}

/// The first `len` bytes of the draft.
fn start(rig: &Rig, h: Handle, len: u32) -> Vec<u8> {
    match rig.ok(Op::Read { h, at: 0, len }) {
        Out::Bytes(bytes) => bytes,
        other => panic!("{other:?}"),
    }
}

fn known(rig: &Rig, buffer: Rd) -> bool {
    matches!(rig.submit(Op::Info { rd: buffer }), Reply::Ready(Ok(_)))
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
    let source = rig.file("f", &vec![b'.'; 64 * MIB + 1]);
    assert_eq!(leaving(&rig, source, &[]), Err(Error::NoSpace));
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

/// A Client numbers the next state from the newest of its Buffer. So a
/// reload takes that one only as it makes the next, and numbers go on.
#[test]
fn a_reload_takes_the_newest_state_only_for_the_next() {
    let rig = Rig::with_limit("room-reload-newest", 12);
    let (_, h) = opened(&rig, "f", b"12345");
    assert_eq!(rig.replace(h, 0, 1, "x"), DONE);
    assert_eq!(undo(&rig, h), DONE);
    rig.file("f", b"123456");
    let status = reloaded(&rig, h, 0, encode(&1_u64));
    assert_eq!((status.error.as_str(), status.revision), ("", 3));
    assert_eq!(ids(&rig, h), [1, 3]);
    rig.file("f", b"12345678");
    let status = reloaded(&rig, h, 0, encode(&3_u64));
    assert_eq!((status.error.as_str(), status.revision), ("NoSpace", 3));
    assert_eq!(ids(&rig, h), [1, 3]);
}

/// Texts that grew past 256 MiB together bring no more room than that.
#[test]
fn grown_texts_are_held_in_1_gib() {
    let rig = Rig::new("room-grown-many");
    let content = vec![b'.'; 64 * MIB];
    let open = |i: usize| opened(&rig, &format!("f{i}"), &content).1;
    let all: Vec<Handle> = (0..4).map(open).collect();
    let more = vec![b'+'; 16 * MIB];
    for &h in &all {
        let made = rig.write(h, 64 << 20, &more);
        assert_eq!(made, Reply::ok(Out::Len(16 << 20)));
    }
    for turn in 0..3 {
        for &h in &all {
            assert_eq!(rig.replace(h, turn, 1, "x"), DONE);
        }
    }
    let bytes = |id: &u64| if *id == 1 { 64 * MIB } else { 80 * MIB };
    let texts = all.iter().flat_map(|&h| ids(&rig, h));
    let held: usize = texts.map(|id| bytes(&id)).sum();
    assert!(held <= 1024 * MIB, "{held} bytes held");
}

/// A closed text goes when another needs its place, the one closed
/// first before the others; one with unsaved edits, one that is open
/// and one whose file is gone stay.
#[test]
fn closed_texts_give_their_place_to_the_next_ones() {
    let rig = Rig::new("room-closed");
    let content = vec![b'.'; 40 * MIB];
    let (_, open) = opened(&rig, "open", b"open");
    let (unsaved, h) = opened(&rig, "unsaved", b"abc");
    assert_eq!(rig.replace(h, 0, 0, "new "), DONE);
    rig.ok(Op::Close { h });
    let (gone, h) = opened(&rig, "gone", b"only here");
    rig.ok(Op::Close { h });
    std::fs::remove_file(rig.dir.0.join("gone")).unwrap();
    let mut seen = Vec::new();
    for turn in 0..10 {
        let (buffer, h) = opened(&rig, &format!("f{turn}"), &content);
        assert_eq!(start(&rig, h, 3), b"...", "file {turn}");
        assert_eq!(rig.replace(h, 0, 1, "x"), DONE, "file {turn}");
        assert_eq!(rig.save(h), DONE, "file {turn}");
        rig.ok(Op::Close { h });
        seen.push(buffer);
    }
    let left: Vec<bool> = seen.iter().map(|&rd| known(&rig, rd)).collect();
    assert_eq!(left, [[false; 4].as_slice(), &[true; 6]].concat());
    assert_eq!(start(&rig, open, 9), b"open");
    let h = rig.open(unsaved, Rights::READ);
    assert_eq!(start(&rig, h, 9), b"new abc");
    let h = rig.open(gone, Rights::READ);
    assert_eq!(start(&rig, h, 9), b"only here");
    // The file is opened again as it was saved.
    let (_, h) = opened(&rig, "f0", b"x..");
    assert_eq!((start(&rig, h, 9), ids(&rig, h)), (b"x..".to_vec(), vec![1]));
}

/// Where all that is closed is too little, all of it stays.
#[test]
fn closed_texts_stay_where_they_are_too_few() {
    let rig = Rig::new("room-too-few");
    let (buffer, closed) = opened(&rig, "closed", b"abc");
    assert_eq!(rig.replace(closed, 0, 1, "x"), DONE);
    assert_eq!(rig.save(closed), DONE);
    let content = vec![b'.'; 64 * MIB];
    for i in 0..3 {
        opened(&rig, &format!("f{i}"), &content);
    }
    opened(&rig, "last", &content[..64 * MIB - 5]);
    rig.ok(Op::Close { h: closed });
    assert_eq!(rig.open_call(rig.file("six", b"123456")), FULL);
    let h = rig.open(buffer, Rights::READ);
    assert_eq!(ids(&rig, h), [1, 2], "its undo too");
    rig.ok(Op::Close { h });
    rig.buffer(rig.file("five", b"12345"));
    assert!(!known(&rig, buffer));
}

/// A text that grew past the largest is closed and its file changed
/// outside: opening it again shows the file.
#[test]
fn a_grown_text_is_opened_again_from_its_file() {
    let rig = Rig::new("room-grown-again");
    let (old, h) = opened(&rig, "f", &vec![b'.'; 64 * MIB]);
    assert_eq!(rig.replace(h, 0, 0, "more"), DONE);
    assert_eq!(rig.save(h), DONE);
    assert_eq!(rig.buffer(rig.file("f", b"theirs")), old, "still open");
    rig.ok(Op::Close { h });
    let (new, h) = opened(&rig, "f", b"theirs");
    assert_ne!(new, old);
    assert_eq!(start(&rig, h, 9), b"theirs");
}

/// What goes gives its bytes back too: twenty are held at most.
#[test]
fn closed_texts_give_their_bytes_back() {
    let rig = Rig::with_limit("room-closed-bytes", 20);
    for turn in 0..9 {
        let (_, h) = opened(&rig, &format!("f{turn}"), b"12345678");
        assert_eq!(start(&rig, h, 9), b"12345678", "file {turn}");
        rig.ok(Op::Close { h });
    }
}

/// A closed text that is opened again stays, and so does one whose save
/// still runs, though what it shows is the saved text.
#[test]
fn a_text_in_use_does_not_go() {
    let rig = Rig::with_limit("room-in-use", 20);
    let (again, h) = opened(&rig, "again", b"1234");
    rig.ok(Op::Close { h });
    let (_, h) = opened(&rig, "again", b"1234");
    let (saving, other) = opened(&rig, "saving", b"1234");
    assert_eq!(rig.replace(other, 0, 1, "x"), DONE);
    let job = rig.start_save(other, 2);
    assert_eq!(undo(&rig, other), DONE);
    rig.ok(Op::Close { h: other });
    assert_eq!(rig.open_call(rig.file("next", b"1234567890123")), FULL);
    assert_eq!((known(&rig, again), known(&rig, saving)), (true, true));
    assert_eq!(start(&rig, h, 9), b"1234");
    let status = rig.finish_save(job);
    assert_eq!((status.error.as_str(), status.revision), ("", 2));
    assert_eq!(rig.disk("saving"), b"x234");
}

/// The text of a file that was changed and saved here and then changed
/// outside may be the last copy: it stays, and the answer names it. Once
/// it is read again it goes as any other.
#[test]
fn a_text_saved_here_and_changed_outside_stays_and_is_named() {
    let rig = Rig::with_limit("room-changed", 20);
    let (old, h) = opened(&rig, "f", b"12345678");
    assert_eq!(rig.replace(h, 0, 1, "x"), DONE);
    assert_eq!(rig.save(h), DONE);
    rig.ok(Op::Close { h });
    let f = rig.file("f", b"new");
    let (_, next) = opened(&rig, "next", b"123456789");
    let four = rig.file("four", b"1234");
    assert_eq!(rig.open_call(four), FULL);
    let left = || Ok(Left { going: vec![], stays: f });
    assert_eq!(leaving(&rig, four, &[]), left());
    rig.file("f", b"y2345678");
    assert_eq!(leaving(&rig, four, &[]), left(), "of the same length");
    rig.file("f", b"new");
    let (same, h) = opened(&rig, "f", b"new");
    assert_eq!((same, start(&rig, h, 9)), (old, b"x2345678".to_vec()));
    let status = reloaded(&rig, h, 0, encode(&2_u64));
    assert_eq!((status.error.as_str(), status.revision), ("", 3));
    assert_eq!(start(&rig, h, 9), b"new");
    assert_eq!(undo(&rig, h), DONE);
    assert_eq!(start(&rig, h, 9), b"x2345678");
    assert_eq!(rig.history(h, 3, Vec::new()), DONE);
    rig.ok(Op::Close { h });
    rig.file("f", b"newer");
    rig.buffer(rig.file("nine", b"123456789"));
    assert!(!known(&rig, old));
    assert_eq!(start(&rig, next, 3), b"123");
}

/// The text of a file that is gone, or that cannot be read, stays and is
/// named, edited here or not: opening the file again still shows it.
/// Saved, it is a file as any other.
#[test]
fn a_text_whose_file_cannot_be_read_stays_and_is_named() {
    let rig = Rig::with_limit("room-gone", 20);
    let source = rig.file("f", b"12345678");
    let (f, h) = opened(&rig, "f", b"12345678");
    rig.ok(Op::Close { h });
    let path = rig.dir.0.join("f");
    opened(&rig, "next", b"123456789");
    let four = rig.file("four", b"1234");
    std::fs::remove_file(&path).unwrap();
    assert_eq!(rig.open_call(four), FULL);
    let left = || Ok(Left { going: vec![], stays: source });
    assert_eq!(leaving(&rig, four, &[]), left(), "gone");
    std::fs::create_dir(&path).unwrap();
    assert_eq!(rig.open_call(four), FULL);
    assert_eq!(leaving(&rig, four, &[]), left(), "not to be read");
    std::fs::remove_dir(&path).unwrap();
    let h = rig.open(f, Rights::READ | Rights::WRITE);
    assert_eq!(start(&rig, h, 9), b"12345678");
    assert_eq!(rig.save(h), DONE);
    rig.ok(Op::Close { h });
    rig.buffer(four);
    assert!(!known(&rig, f));
}

/// Of several that stay the largest is named, the one closed first where
/// two are the same, and none where all of them would not be enough.
#[test]
fn the_text_named_is_the_one_that_gives_most() {
    let rig = Rig::with_limit("room-named", 40);
    let gone = |name: &str, content: &[u8]| {
        let source = rig.file(name, content);
        let (_, h) = opened(&rig, name, content);
        rig.ok(Op::Close { h });
        std::fs::remove_file(rig.dir.0.join(name)).unwrap();
        source
    };
    gone("small", b"1");
    let first = gone("first", b"12345678");
    gone("second", b"12345678");
    opened(&rig, "open", &[b'.'; 20]);
    let next = |len: usize| rig.file("next", &vec![b'.'; len]);
    let told = |stays| Ok(Left { going: vec![], stays });
    assert_eq!(leaving(&rig, next(4), &[]), told(first));
    assert_eq!(leaving(&rig, next(20), &[]), told(first), "all of them");
    assert_eq!(leaving(&rig, next(21), &[]), told(Rd::NONE), "too few");
}

/// Of two whose files changed the one closed first goes first.
#[test]
fn changed_texts_go_in_the_order_they_were_closed() {
    let rig = Rig::with_limit("room-changed-two", 20);
    let closed = |name: &str| {
        let (buffer, h) = opened(&rig, name, b"12345678");
        rig.ok(Op::Close { h });
        buffer
    };
    let both = [closed("one"), closed("two")];
    rig.file("one", b"theirs");
    rig.file("two", b"theirs");
    rig.buffer(rig.file("next", b"12345678"));
    assert_eq!(both.map(|rd| known(&rig, rd)), [false, true]);
}

/// A file that grew past what opens as a text is opened as a large one
/// where the closed text was only read. One that was saved here stays.
#[test]
fn a_closed_text_whose_file_grew_past_the_largest_goes_when_only_read() {
    let rig = Rig::new("room-outgrown");
    let grown = vec![b'+'; 64 * MIB + 1];
    let (read, h) = opened(&rig, "read", b"abc");
    rig.ok(Op::Close { h });
    rig.file("read", &grown);
    let (now, h) = opened_now(&rig, "read");
    assert_ne!(now, read);
    assert_eq!(start(&rig, h, 3), b"+++");
    let (saved, h) = opened(&rig, "saved", b"abc");
    assert_eq!(rig.replace(h, 0, 1, "x"), DONE);
    assert_eq!(rig.save(h), DONE);
    rig.ok(Op::Close { h });
    rig.file("saved", &grown);
    let (now, h) = opened_now(&rig, "saved");
    assert_eq!((now, start(&rig, h, 9)), (saved, b"xbc".to_vec()));
}

/// The text kept of a file that grew past the largest gives nothing when
/// it is opened again: another is named, or none.
#[test]
fn a_text_whose_file_grew_past_the_largest_is_not_named() {
    let rig = Rig::with_limit("room-outgrown-named", 40);
    let (_, h) = opened(&rig, "grown", b"1234567890");
    assert_eq!(rig.replace(h, 0, 1, "x"), DONE);
    assert_eq!(rig.save(h), DONE);
    rig.ok(Op::Close { h });
    rig.file("grown", &vec![b'+'; 64 * MIB + 1]);
    opened(&rig, "open", &[b'.'; 20]);
    let next = rig.file("next", &[b'.'; 14]);
    let told = |stays| Ok(Left { going: vec![], stays });
    assert_eq!(leaving(&rig, next, &[]), told(Rd::NONE));
    let gone = rig.file("gone", b"12345678");
    let h = rig.open(rig.buffer(gone), Rights::READ);
    rig.ok(Op::Close { h });
    std::fs::remove_file(rig.dir.0.join("gone")).unwrap();
    let next = rig.file("next", &[b'.'; 6]);
    assert_eq!(leaving(&rig, next, &[]), told(gone));
}

/// A file with another time and the same bytes gives its room as one
/// nobody touched. One with other bytes that was only read goes too, but
/// after all others, and only when they are too few.
#[test]
fn a_touched_file_goes_in_its_turn_and_a_changed_one_last() {
    let rig = Rig::with_limit("room-touched", 40);
    let (same, h) = opened(&rig, "same", b"12345678");
    assert_eq!(rig.replace(h, 0, 1, "x"), DONE);
    assert_eq!(rig.save(h), DONE);
    rig.ok(Op::Close { h });
    let closed = |name: &str| {
        let (buffer, h) = opened(&rig, name, b"12345678");
        rig.ok(Op::Close { h });
        buffer
    };
    let grown = closed("grown");
    let touched = closed("touched");
    let replaced = closed("replaced");
    let saved = closed("saved");
    let later = std::time::SystemTime::now() + Duration::from_secs(9);
    let touch = |name: &str| {
        let file =
            std::fs::File::options().write(true).open(rig.dir.0.join(name));
        file.unwrap().set_modified(later).unwrap();
    };
    rig.file("grown", b"12345678 and more");
    touch("touched");
    std::fs::remove_file(rig.dir.0.join("replaced")).unwrap();
    rig.file("replaced", b"12345678");
    touch("same");
    let left =
        || [same, grown, touched, replaced, saved].map(|rd| known(&rig, rd));
    rig.buffer(rig.file("one", b"12345678"));
    assert_eq!(left(), [false, true, true, true, true]);
    rig.buffer(rig.file("two", b"1234567890123456"));
    assert_eq!(left(), [false, true, false, false, true]);
    rig.buffer(rig.file("three", b"12345678"));
    assert_eq!(left(), [false, true, false, false, false]);
    rig.buffer(rig.file("four", b"12345678"));
    assert_eq!(left(), [false; 5]);
}

/// A text that is closed while it is read again does not go, and has
/// its own room for that.
#[test]
fn a_text_closed_while_it_is_read_again_is_the_new_one() {
    let rig = Rig::with_limit("room-reading", 20);
    let (buffer, h) = opened(&rig, "f", b"12345678");
    opened(&rig, "next", b"1234");
    let begun = rig.call(h, "refresh", 0, encode(&1_u64));
    let Reply::Ready(Ok(Out::Bytes(job))) = begun else { panic!("{begun:?}") };
    let job = rig.open(reovim_sdk::decode(&job).unwrap(), Rights::READ);
    rig.ok(Op::Close { h });
    assert_eq!(rig.open_call(rig.file("nine", b"123456789")), FULL);
    rig.file("f", b"abcdefgh");
    let status = ended(&rig, job);
    assert_eq!((status.error.as_str(), status.revision), ("", 2));
    let h = rig.open(buffer, Rights::READ);
    assert_eq!(start(&rig, h, 9), b"abcdefgh");
}

fn leaving(rig: &Rig, source: Rd, held: &[Rd]) -> Result<Left, Error> {
    let h = rig.open(rig.open, Rights::WRITE);
    let ask = leaving::Ask { source, held: held.to_vec() };
    match rig.call(h, "leaving", 0, encode(&ask)) {
        Reply::Ready(Ok(Out::Bytes(wire))) => {
            Ok(reovim_sdk::decode(&wire).unwrap())
        }
        Reply::Ready(Err(error)) => Err(error),
        other => panic!("{other:?}"),
    }
}

/// What a caller has to close: as many as it takes in its order, none
/// where all are too few, never one that is not saved, that another has
/// open too or the one the room is for, and one that changed outside last.
#[test]
fn a_caller_is_told_which_texts_have_to_leave() {
    let rig = Rig::with_limit("room-leaving", 34);
    let file = |name: &str, content: &[u8]| {
        let source = rig.file(name, content);
        (source, opened(&rig, name, content).1)
    };
    let (unsaved, h) = file("unsaved", b"1234");
    assert_eq!(rig.replace(h, 0, 1, "x"), DONE);
    let (shared, _) = file("shared", b"1234");
    let (_, other) = opened(&rig, "shared", b"1234");
    let (changed, _) = file("changed", b"1234");
    rig.file("changed", b"123");
    let (one, _) = file("one", b"1234");
    let (two, _) = file("two", b"1234");
    let (three, last) = file("three", b"1234");
    // Each Client has a second handle, which counts for the same one.
    let bound = [shared, shared, two].map(|source| {
        rig.open(rig.buffer(source), Rights::READ | Rights::LINK)
    });
    let held = [unsaved, shared, changed, two, two, one, three];
    let next = |len: usize| rig.file("next", &vec![b'.'; len]);
    let told = |going: &[Rd]| Ok(Left { going: going.into(), stays: Rd::NONE });
    assert_eq!(leaving(&rig, next(10), &held), told(&[]));
    assert_eq!(leaving(&rig, next(14), &held), told(&[two, two]));
    assert_eq!(leaving(&rig, next(15), &held), told(&[two, two, one]));
    assert_eq!(
        leaving(&rig, next(23), &held),
        told(&[changed, two, two, one, three])
    );
    assert_eq!(leaving(&rig, next(27), &held), told(&[]), "too few");
    assert_eq!(rig.open_call(next(14)), FULL);
    rig.ok(Op::Close { h: other });
    rig.ok(Op::Close { h: bound[0] });
    assert_eq!(leaving(&rig, next(14), &held), told(&[shared]));
    // A larger one in its own place.
    rig.file("one", &[b'.'; 30]);
    assert_eq!(
        leaving(&rig, one, &held),
        told(&[shared, changed, two, two, three])
    );
    rig.file("one", &[b'.'; 31]);
    assert_eq!(leaving(&rig, one, &held), told(&[]));
    // What nobody has open goes before what the caller has.
    rig.ok(Op::Close { h: last });
    assert_eq!(leaving(&rig, next(14), &[two]), told(&[]));
}
