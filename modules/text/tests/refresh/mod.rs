//! Source refresh preserves edits, History, leases and owner responsiveness.

use super::Rig;
use reovim_kernel_interface::{Error, Handle, Op, Out, Rd, Reply, Rights};
use reovim_module_text::refresh;
use reovim_sdk::{decode, encode};
use std::time::{Duration, Instant};

fn start(rig: &Rig, buffer: Handle, expected: u64) -> Handle {
    let Reply::Ready(Ok(Out::Bytes(bytes))) =
        rig.call(buffer, "refresh", 0, encode(&expected))
    else {
        panic!("refresh admission failed");
    };
    let rd: Rd = decode(&bytes).unwrap();
    rig.open(rd, Rights::READ)
}

fn status(rig: &Rig, h: Handle) -> refresh::Status {
    let Out::Bytes(bytes) = rig.ok(Op::Read { h, at: 0, len: 128 }) else {
        panic!("refresh status was not bytes");
    };
    decode(&bytes).unwrap()
}

fn finish(rig: &Rig, h: Handle) -> refresh::Status {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let before = rig.source_reads.get();
        let status = status(rig, h);
        assert!(rig.source_reads.get() - before <= 16384);
        if status.done {
            return status;
        }
        assert!(Instant::now() < deadline, "refresh did not settle");
    }
}

#[test]
fn clean_refresh_is_one_published_child_and_undo_restores_the_old_source() {
    let rig = Rig::new("refresh-clean");
    let source = rig.file("file", b"before\n");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    std::fs::write(rig.dir.0.join("file"), b"after\n").unwrap();
    let before = rig.source_reads.get();
    let job = start(&rig, h, 1);
    assert_eq!(rig.source_reads.get(), before, "admission performs no read");
    let status = finish(&rig, job);
    assert_eq!((status.error.as_str(), status.changed), ("", true));
    assert_eq!(rig.read(buffer), b"after\n");
    let (nodes, head, published) = rig.tree(h);
    assert_eq!((head, published), (status.revision, status.revision));
    assert_eq!(nodes.last().unwrap(), &(status.revision, 1, "refresh".into()));
    assert_eq!(
        rig.call(h, "history", 2, encode(&())),
        Reply::ok(Out::Bytes(vec![]))
    );
    assert_eq!(rig.read(buffer), b"before\n");
    rig.ok(Op::Close { h: job });
}

#[test]
fn dirty_unchanged_source_succeeds_and_changed_source_preserves_edits() {
    let rig = Rig::new("refresh-dirty");
    let source = rig.file("file", b"saved");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert_eq!(rig.replace(h, 0, 5, "unsaved"), Reply::ok(Out::Bytes(vec![])));
    let unchanged = start(&rig, h, 2);
    assert_eq!(
        finish(&rig, unchanged),
        refresh::Status {
            done: true,
            error: String::new(),
            revision: 2,
            changed: false,
        }
    );
    std::fs::write(rig.dir.0.join("file"), b"external").unwrap();
    let changed = start(&rig, h, 2);
    let status = finish(&rig, changed);
    assert_eq!((status.error.as_str(), status.changed), ("Stale", true));
    assert_eq!(rig.read(buffer), b"unsaved");
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (2, 1));
    for h in [unchanged, changed] {
        rig.ok(Op::Close { h });
    }
}

#[test]
fn deleted_source_and_edits_during_capture_keep_the_buffer() {
    let rig = Rig::new("refresh-deleted-stale");
    let source = rig.file("file", b"before");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    std::fs::remove_file(rig.dir.0.join("file")).unwrap();
    let gone = start(&rig, h, 1);
    assert_ne!(finish(&rig, gone).error, "");
    assert_eq!(rig.read(buffer), b"before");
    let source = rig.file("other", b"before");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    std::fs::write(rig.dir.0.join("other"), vec![b'x'; 40000]).unwrap();
    let stale = start(&rig, h, 1);
    assert!(!status(&rig, stale).done);
    assert!(!status(&rig, stale).done);
    assert_eq!(rig.replace(h, 0, 6, "typed"), Reply::ok(Out::Bytes(vec![])));
    assert_eq!(finish(&rig, stale).error, "Stale");
    assert_eq!(rig.read(buffer), b"typed");
    for h in [gone, stale] {
        rig.ok(Op::Close { h });
    }
}

#[test]
fn pending_source_returns_to_the_owner_and_saves_refuse_the_inflight_refresh() {
    let rig = Rig::new("refresh-pending");
    let source = rig.file("file", b"before");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    std::fs::write(rig.dir.0.join("file"), b"external").unwrap();
    let job = start(&rig, h, 1);
    assert!(!status(&rig, job).done); // Acquire the source lease.
    rig.source_busy.set(true);
    assert!(!status(&rig, job).done);
    assert_eq!(
        rig.call(h, "publish", 2, encode(&1_u64)),
        Reply::err(Error::Busy)
    );
    assert_eq!(rig.replace(h, 0, 6, "typed"), Reply::ok(Out::Bytes(vec![])));
    assert_eq!(rig.read(buffer), b"typed");
    rig.source_busy.set(false);
    assert_eq!(finish(&rig, job).error, "Stale");
    rig.ok(Op::Close { h: job });
}

#[test]
fn last_reader_cancels_and_releases_storage_and_a_second_reader_keeps_work() {
    let rig = Rig::with_limit("refresh-cancel", 100_000);
    let source = rig.file("file", b"before");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    std::fs::write(rig.dir.0.join("file"), vec![b'x'; 60000]).unwrap();
    let job = start(&rig, h, 1);
    assert!(!status(&rig, job).done);
    assert!(!status(&rig, job).done);
    rig.ok(Op::Close { h: job });
    assert_eq!(rig.read(buffer), b"before");
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (1, 1));
    let job = start(&rig, h, 1);
    let Out::Info(info) = rig.ok(Op::Info { rd: buffer }) else {
        panic!("missing Buffer");
    };
    assert!(info.apis.contains(&refresh::hash()));
    let Out::Rds(children) = rig.ok(Op::Children { rd: buffer }) else {
        panic!("missing jobs");
    };
    let root = *children
        .iter()
        .find(|&&rd| rd != rig.lookup(buffer, "source"))
        .unwrap();
    let second = rig.open(root, Rights::READ);
    rig.ok(Op::Close { h: job });
    assert_eq!(finish(&rig, second).error, "");
    rig.ok(Op::Close { h: second });
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (2, 2));
}

#[test]
fn in_place_source_changes_are_stale_and_admission_rejects_wrong_heads() {
    use std::os::unix::fs::FileExt;
    let rig = Rig::new("refresh-source-fence");
    let source = rig.file("file", b"before");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert_eq!(
        rig.call(h, "refresh", 0, encode(&0_u64)),
        Reply::err(Error::Invalid)
    );
    assert_eq!(
        rig.call(h, "refresh", 0, encode(&2_u64)),
        Reply::err(Error::Stale)
    );
    std::fs::write(rig.dir.0.join("file"), vec![b'x'; 40000]).unwrap();
    let job = start(&rig, h, 1);
    assert!(!status(&rig, job).done);
    assert!(!status(&rig, job).done);
    std::fs::OpenOptions::new()
        .write(true)
        .open(rig.dir.0.join("file"))
        .unwrap()
        .write_all_at(b"changed", 30000)
        .unwrap();
    assert_eq!(finish(&rig, job).error, "Stale");
    assert_eq!(rig.read(buffer), b"before");
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (1, 1));
    rig.ok(Op::Close { h: job });
}

#[test]
fn recovery_checks_source_head_and_publication_before_discard() {
    use reovim_text_api::recovery::{Guard, Restore, hash};
    let rig = Rig::new("guard-discard");
    let source = rig.file("file", b"before");
    let other = rig.file("other", b"another");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert_eq!(rig.replace(h, 0, 6, "typed"), super::DONE);
    let guard = Guard { source, head: 2, published: 1 };
    for stale in [
        Guard { head: 1, ..guard },
        Guard { published: 2, ..guard },
        Guard { source: other, ..guard },
    ] {
        let reload =
            Op::Call { h, api: hash(), method: 1, input: encode(&stale) };
        assert_eq!(rig.submit(reload), Reply::err(Error::Stale));
        let input = encode(&Restore { guard: stale, target: 1 });
        let restore = Op::Call { h, api: hash(), method: 2, input };
        assert_eq!(rig.submit(restore), Reply::err(Error::Stale));
        assert_eq!(rig.read(buffer), b"typed");
    }
    let input = encode(&guard);
    let Out::Bytes(job) = rig.ok(Op::Call { h, api: hash(), method: 1, input })
    else {
        panic!("expected a refresh job");
    };
    let job = rig.open(decode(&job).unwrap(), Rights::READ);
    assert!(!status(&rig, job).done);
    assert_eq!(rig.replace(h, 0, 5, "peer"), super::DONE);
    assert_eq!(finish(&rig, job).error, "Stale");
    assert_eq!(rig.read(buffer), b"peer");
    rig.ok(Op::Close { h: job });
}

#[test]
fn refresh_rechecks_the_stamp_after_acquiring_the_lease() {
    let rig = Rig::new("refresh-lease");
    let source = rig.file("file", b"before");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    let path = rig.dir.0.join("file");
    std::fs::write(path.with_extension("new"), b"replacement").unwrap();
    rig.replace_at_lease.set(Some(path));
    let job = start(&rig, h, 1);
    assert_eq!(finish(&rig, job).error, "Stale");
    assert_eq!(rig.disk("file"), b"replacement");
    assert_eq!(rig.read(buffer), b"before");
    rig.ok(Op::Close { h: job });
}

#[test]
fn a_large_source_is_read_again_only_by_a_forced_reload() {
    use reovim_text_api::{SOURCE_CHANGED, recovery};
    use std::os::unix::fs::FileExt;
    let rig = Rig::new("large-reload");
    let (_, h) = rig.large();
    let source = rig.lookup(rig.root, "large");
    let edit = |expected, byte| {
        let edits =
            vec![super::bytes::Edit { at: 0, len: 1, bytes: vec![byte] }];
        super::raw_replace(&rig, h, expected, edits)
    };
    let revision = |n: u64| Reply::ok(Out::Bytes(encode(&n)));
    let step = |method| rig.call(h, "history", method, encode(&()));
    assert_eq!(edit(1, b'S'), revision(2));
    let file = std::fs::File::options()
        .write(true)
        .open(rig.dir.0.join("large"))
        .unwrap();
    file.write_all_at(b"THEIRS", 0).unwrap();
    file.set_len(99_000_000).unwrap();
    assert_eq!(
        rig.call(h, "refresh", 0, encode(&2_u64)),
        Reply::err(Error::Unsupported)
    );
    let guard = recovery::Guard { source, head: 2, published: 1 };
    let reload =
        Op::Call { h, api: recovery::hash(), method: 1, input: encode(&guard) };
    let Out::Bytes(job) = rig.ok(reload) else { panic!("no reload job") };
    let job = rig.open(decode(&job).unwrap(), Rights::READ);
    let status = finish(&rig, job);
    assert_eq!((status.error.as_str(), status.changed), ("", true));
    rig.ok(Op::Close { h: job });
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (3, 3));
    assert_eq!(rig.tree(h).0, [(3, 0, "refresh".into())]);
    assert_eq!(super::snapshot(&rig, h).length, 99_000_000);
    assert_eq!(rig.raw_read(h, 3, 0, 6), b"THEIRS");
    // Edits of the old bytes are out of reach, new ones have their undo.
    assert_eq!(step(2), Reply::err(Error::Invalid));
    assert_eq!(
        rig.call(h, "history", 1, encode(&2_u64)),
        Reply::err(Error::Invalid)
    );
    assert_eq!(edit(3, b't'), revision(4));
    assert_eq!(rig.raw_read(h, 4, 0, 6), b"tHEIRS");
    assert_eq!(step(2), Reply::ok(Out::Bytes(vec![])));
    assert_eq!(rig.raw_read(h, 3, 0, 6), b"THEIRS");
    // A guarded save looks again once every byte is staged.
    let save = Op::Call {
        h,
        api: reovim_text_api::write_guard::hash(),
        method: 0,
        input: encode(&3_u64),
    };
    let Out::Bytes(job) = rig.ok(save) else { panic!("no save job") };
    let job = rig.open(decode(&job).unwrap(), Rights::READ);
    let path = rig.dir.0.join("large");
    std::fs::write(path.with_extension("new"), b"newer").unwrap();
    std::fs::rename(path.with_extension("new"), &path).unwrap();
    assert_eq!(rig.finish_save(job).error, SOURCE_CHANGED);
    assert_eq!(rig.disk("large"), b"newer");
    rig.ok(Op::Close { h: job });
}

pub fn reload_large(rig: &Rig, h: Handle, head: u64) -> Result<(), String> {
    use reovim_text_api::recovery;
    let source = rig.lookup(rig.root, "large");
    let guard = recovery::Guard { source, head, published: head };
    let input = encode(&guard);
    let Out::Bytes(job) =
        rig.ok(Op::Call { h, api: recovery::hash(), method: 1, input })
    else {
        panic!("no reload job")
    };
    let job = rig.open(decode(&job).unwrap(), Rights::READ);
    let status = finish(rig, job);
    rig.ok(Op::Close { h: job });
    if status.error.is_empty() { Ok(()) } else { Err(status.error) }
}

#[test]
fn reloads_of_a_large_source_let_the_old_file_go() {
    let rig = Rig::new("large-reloads");
    let (_, h) = rig.large();
    // The Fs provider serves 64 leases at a time.
    for head in 1..=70 {
        assert_eq!(reload_large(&rig, h, head), Ok(()), "{head}");
    }
    assert_eq!(rig.raw_read(h, 71, 0, 5), b"start");
}

/// The states before a reload read bytes that are gone, so they go.
#[test]
fn reloads_of_a_large_source_never_run_out_of_room() {
    let rig = Rig::with_limit("large-reload-limit", (4 << 16) + 4096);
    let (_, h) = rig.large();
    for head in 1..=63 {
        assert_eq!(reload_large(&rig, h, head), Ok(()), "{head}");
        assert_eq!(rig.tree(h).0, [(head + 1, 0, "refresh".into())]);
    }
    assert_eq!(rig.raw_read(h, 64, 0, 5), b"start");
}

/// Opens files until no byte is left: how many there were.
fn fill(rig: &Rig) -> usize {
    let opens = |bit: &u32| {
        let file = rig.file(&format!("fill-{bit}"), &vec![b'n'; 1 << bit]);
        matches!(rig.open_call(file), Reply::Ready(Ok(_)))
    };
    let filled = (0..12).rev().filter(opens).map(|bit| 1 << bit).sum();
    let full = rig.open_call(rig.file("past", b"n"));
    assert_eq!(full, Reply::err(Error::NoSpace));
    filled
}

#[test]
fn a_large_source_is_read_again_with_no_byte_left() {
    let rig = Rig::with_limit("large-reload-full", (4 << 16) + 4096);
    let (_, h) = rig.large();
    assert_ne!(fill(&rig), 0);
    assert_eq!(reload_large(&rig, h, 1), Ok(()));
    let past = rig.lookup(rig.root, "past");
    let full = rig.open_call(past);
    assert_eq!(full, Reply::err(Error::NoSpace), "as much as before");
}

#[test]
fn a_large_source_read_again_gives_all_its_edits_back() {
    let left = |edits: u64| {
        let rig = Rig::with_limit("large-reload-back", (4 << 16) + 4096);
        let (_, h) = rig.large();
        for head in 1..=edits {
            let edit = super::bytes::Edit { at: 0, len: 1, bytes: vec![b'S'] };
            let made = super::raw_replace(&rig, h, head, vec![edit]);
            assert_eq!(made, Reply::ok(Out::Bytes(encode(&(head + 1)))));
        }
        let saved = rig.finish_save(rig.start_save(h, edits + 1));
        assert_eq!(saved.error, "");
        assert_eq!(reload_large(&rig, h, edits + 1), Ok(()));
        fill(&rig)
    };
    assert_eq!(left(3), left(0));
}

#[test]
fn a_step_from_another_head_moves_nothing() {
    use super::{DONE, Kind};
    use reovim_text_api::seen::Step;
    let rig = Rig::new("guarded-step");
    let buffer = rig.buffer(rig.file("f", b"abc"));
    let (h, cursor) = rig.watch(buffer);
    assert_eq!(rig.replace(h, 0, 1, "X"), DONE);
    let step = |expected, back| {
        rig.call(h, "seen", 0, encode(&Step { expected, back }))
    };
    for expected in [1, 3] {
        for back in [true, false] {
            let stale = Reply::err(Error::Stale);
            assert_eq!(step(expected, back), stale, "{expected} {back}");
        }
    }
    let (events, cursor) = rig.since(cursor);
    assert_eq!((rig.tree(h).1, events.len()), (2, 1));
    assert_eq!(step(2, true), DONE);
    assert_eq!(rig.read(buffer), b"abc");
    assert_eq!(step(1, true), Reply::err(Error::Invalid));
    assert_eq!(step(1, false), DONE);
    assert_eq!(rig.read(buffer), b"Xbc");
    // No head named is any head, as an edit has it.
    assert_eq!(step(0, true), DONE);
    assert_eq!(rig.since(cursor).0, [(buffer, Kind::Modify); 3]);
}

#[test]
fn guarded_edits_answer_the_revision_they_made() {
    use super::{DONE, text};
    let rig = Rig::new("guarded-edits");
    let buffer = rig.buffer(rig.file("f", b"abc"));
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    let edits = |expected| {
        let edit = text::Edit { at: 0, len: 1, text: "X".into() };
        let many = text::Many { expected, edits: vec![edit] };
        rig.call(h, "seen", 1, encode(&many))
    };
    let made = |revision: u64| Reply::ok(Out::Bytes(encode(&revision)));
    assert_eq!(edits(1), made(2));
    assert_eq!(edits(1), Reply::err(Error::Stale));
    assert_eq!(rig.history(h, 2, Vec::new()), DONE);
    assert_eq!(edits(1), made(3), "not one past the head");
    assert_eq!(edits(0), made(4), "0 is any");
    assert_eq!(rig.read(buffer), b"Xbc");
}
