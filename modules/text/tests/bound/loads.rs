//! A load of the file takes room as an edit does, once it is read whole.

use super::super::{DONE, Error, Handle, Op, Out, Rd, Reply, Rig, encode};
use super::openings::{BOTH, LINK, closed, edits, four, ids};
use super::{INVALID, draft, reloaded, undo};
use reovim_kernel_interface::Rights;
use reovim_text_api::recovery::{Guard, hash};

/// `:e!` with `text` in the file: what the load said.
fn load(rig: &Rig, source: Rd, h: Handle, text: &[u8]) -> String {
    rig.file("f", text);
    let (_, head, published) = rig.tree(h);
    let guard = Guard { source, head, published };
    reloaded(rig, h, 1, encode(&guard)).error
}

#[test]
fn loads_in_a_row_take_the_place_of_the_oldest_states() {
    let (rig, source, _, h) = four("loads-row");
    edits(&rig, h, 3);
    assert_eq!(load(&rig, source, h, b"first"), "");
    assert_eq!(
        (ids(&rig, h), draft(&rig, h)),
        (vec![1, 3, 4, 5], "first".into())
    );
    assert_eq!(load(&rig, source, h, b"again"), "");
    assert_eq!(
        (ids(&rig, h), draft(&rig, h)),
        (vec![3, 4, 5, 6], "again".into())
    );
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (6, 6));
    for text in ["first", "x0001", "x0001"] {
        assert_eq!(undo(&rig, h), DONE);
        assert_eq!(draft(&rig, h), text);
    }
    assert_eq!(undo(&rig, h), INVALID, "as far as the states that are left");
}

#[test]
fn a_grown_file_takes_all_that_may_go_and_a_refused_one_nothing() {
    let (rig, source, _, h) = four("loads-grown");
    edits(&rig, h, 3);
    let before = rig.tree(h);
    // Over the whole limit, and one byte past the two states free to go.
    for length in [21, 11] {
        let read = rig.source_reads.get();
        let error = load(&rig, source, h, &vec![b'n'; length]);
        assert_eq!(error, "NoSpace", "{length}");
        assert_eq!(rig.source_reads.get(), read, "refused before it is read");
        assert_eq!(rig.tree(h), before, "{length}");
    }
    assert_eq!(load(&rig, source, h, b"0123456789"), "");
    assert_eq!(ids(&rig, h), [1, 4, 5]);
    // Nothing is left over: an edit has to drop the first state.
    edits(&rig, h, 1);
    assert_eq!(ids(&rig, h), [5, 6]);
    // The loaded text gives all its ten bytes back when it goes.
    assert_eq!(rig.save(h), DONE);
    edits(&rig, h, 1);
    assert_eq!(ids(&rig, h), [6, 7]);
}

#[test]
fn a_load_keeps_what_another_client_opened_on() {
    let (rig, source, buffer, h) = four("loads-opened");
    edits(&rig, h, 1);
    let peer = rig.open(buffer, LINK);
    edits(&rig, h, 2);
    let (before, read) = (rig.tree(h), rig.source_reads.get());
    assert_eq!(load(&rig, source, h, b"sixsix"), "NoSpace", "3 may go");
    assert_eq!(rig.source_reads.get(), read);
    assert_eq!(rig.tree(h), before);
    assert_eq!(load(&rig, source, h, b"fives"), "");
    assert_eq!(ids(&rig, peer), [1, 2, 4, 5]);
    closed(&rig, peer);
}

#[test]
fn a_load_that_fails_on_its_way_drops_nothing() {
    let rig = Rig::with_limit("loads-failed", 130_000);
    let source = rig.file("f", &vec![b'a'; 40_000]);
    let h = rig.open(rig.buffer(source), BOTH);
    edits(&rig, h, 2);
    let before = rig.tree(h);
    let guard = Guard { source, head: 3, published: 1 };
    let start = |guard: &Guard| {
        let input = encode(guard);
        let call = Op::Call { h, api: hash(), method: 1, input };
        let Out::Bytes(job) = rig.ok(call) else { panic!("no job") };
        rig.open(reovim_sdk::decode(&job).unwrap(), Rights::READ)
    };
    rig.file("f", &vec![b'b'; 40_000]);
    let job = start(&guard);
    // The source, then a first part of it.
    for _ in 0..2 {
        rig.ok(Op::Read { h: job, at: 0, len: 128 });
    }
    assert_eq!(rig.tree(h), before, "not before the file is read");
    let full = rig.open_call(rig.file("other", &vec![b'o'; 45_000]));
    assert_eq!(full, Reply::err(Error::NoSpace), "the load holds 10,000");
    assert_eq!(rig.tree(h), before);
    std::fs::write(rig.dir.0.join("f"), b"changed").unwrap();
    let status = loop {
        let Out::Bytes(wire) = rig.ok(Op::Read { h: job, at: 0, len: 128 })
        else {
            panic!("no status")
        };
        let status: reovim_module_text::refresh::Status =
            reovim_sdk::decode(&wire).unwrap();
        if status.done {
            break status;
        }
    };
    assert_eq!(status.error, "Stale");
    assert_eq!(rig.tree(h), before);
    // One that is closed on its way gives its room back as well.
    rig.file("f", &vec![b'c'; 40_000]);
    let left = start(&guard);
    for _ in 0..2 {
        rig.ok(Op::Read { h: left, at: 0, len: 128 });
    }
    closed(&rig, left);
    assert_eq!(rig.tree(h), before);
    rig.buffer(rig.file("small", b"s"));
    assert_eq!(load(&rig, source, h, &vec![b'c'; 49_999]), "");
    assert_eq!(ids(&rig, h), [1, 3, 4]);
}

#[test]
fn a_load_waits_for_a_running_save_and_leaves_its_state() {
    let (rig, source, _, h) = four("loads-saving");
    edits(&rig, h, 3);
    let save = rig.start_save(h, 4);
    let input = encode(&Guard { source, head: 4, published: 1 });
    let call = Op::Call { h, api: hash(), method: 1, input };
    assert_eq!(rig.submit(call), Reply::err(Error::Busy));
    assert_eq!(rig.finish_save(save).error, "");
    assert_eq!(ids(&rig, h), [1, 2, 3, 4]);
    assert_eq!(load(&rig, source, h, b"after"), "");
    assert_eq!(ids(&rig, h), [2, 3, 4, 5], "4 is the saved one");
}

/// The newest state goes too when it is an undone one: the load is a
/// change of its own Buffer and makes the next.
#[test]
fn a_load_takes_the_place_of_an_undone_edit() {
    let (rig, source, _, h) = four("loads-undone");
    edits(&rig, h, 3);
    assert_eq!((undo(&rig, h), undo(&rig, h)), (DONE, DONE));
    assert_eq!(load(&rig, source, h, b"0123456789"), "");
    assert_eq!(ids(&rig, h), [1, 2, 5]);
}

/// A closed text that has to go for the load goes when the file is read
/// whole, so a load that fails costs it no undo.
#[test]
fn a_closed_text_makes_way_only_for_a_load_that_ends() {
    let (rig, source, _, h) = four("loads-closed");
    let old = rig.file("old", b"1234567");
    let left = rig.buffer(old);
    let handle = rig.open(left, BOTH);
    edits(&rig, handle, 1);
    assert_eq!(rig.save(handle), DONE);
    closed(&rig, handle);
    let load_on = |text: &[u8]| {
        rig.file("f", text);
        let guard = Guard { source, head: 1, published: 1 };
        let call =
            Op::Call { h, api: hash(), method: 1, input: encode(&guard) };
        let Out::Bytes(job) = rig.ok(call) else { panic!("no job") };
        let job = rig.open(reovim_sdk::decode(&job).unwrap(), Rights::READ);
        // The source, then all of it.
        for _ in 0..2 {
            rig.ok(Op::Read { h: job, at: 0, len: 128 });
        }
        job
    };
    let job = load_on(b"12345678901234");
    std::fs::write(rig.dir.0.join("f"), b"changed").unwrap();
    let wire = rig.ok(Op::Read { h: job, at: 0, len: 128 });
    let Out::Bytes(wire) = wire else { panic!("no status") };
    let status: reovim_module_text::refresh::Status =
        reovim_sdk::decode(&wire).unwrap();
    assert_eq!((status.done, status.error.as_str()), (true, "Stale"));
    closed(&rig, job);
    let again = rig.open(left, BOTH);
    assert_eq!(ids(&rig, again), [1, 2], "its undo too");
    closed(&rig, again);
    assert_eq!(load(&rig, source, h, b"12345678901234"), "");
    assert_eq!(draft(&rig, h), "12345678901234");
    let gone = rig.open_call(old);
    assert_eq!(gone, Reply::err(Error::NoSpace), "it went for that");
}
