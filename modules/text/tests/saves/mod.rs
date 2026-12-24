//! A streamed job seals between two reads. Cancellation never advances it.

use super::{
    DONE, Error, Handle, Op, Out, Rd, Reply, Rig, Rights, bytes, decode,
    encode, publish, raw_replace,
};

impl Rig {
    pub(super) fn start_save(&self, h: Handle, revision: u64) -> Handle {
        let deadline = std::time::Instant::now() + reovim_rig::DISK_WAIT;
        let mut result = self.call(h, "publish", 2, encode(&revision));
        while result == Reply::err(Error::Busy) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
            result = self.call(h, "publish", 2, encode(&revision));
        }
        match result {
            Reply::Ready(Ok(Out::Bytes(wire))) => {
                self.open(decode(&wire).unwrap(), Rights::READ)
            }
            other => panic!("start save: {other:?}"),
        }
    }

    pub(super) fn save_status(&self, job: Handle) -> publish::Status {
        let len = reovim_text_api::SAVE_STATUS_BYTES;
        let Out::Bytes(wire) = self.ok(Op::Read { h: job, at: 0, len }) else {
            panic!("save status")
        };
        decode(&wire).unwrap()
    }

    pub(super) fn finish_save(&self, job: Handle) -> publish::Status {
        let deadline = std::time::Instant::now() + reovim_rig::DISK_WAIT;
        let mut status = self.save_status(job);
        while !status.done {
            assert!(
                std::time::Instant::now() < deadline,
                "save did not finish"
            );
            std::thread::yield_now();
            status = self.save_status(job);
        }
        status
    }
}

fn start(rig: &Rig, h: Handle) -> (Rd, Handle) {
    let Reply::Ready(Ok(Out::Bytes(wire))) =
        rig.call(h, "publish", 2, encode(&2_u64))
    else {
        panic!("save did not start")
    };
    let job = decode(&wire).unwrap();
    (job, rig.open(job, Rights::READ))
}

fn staged(rig: &Rig) -> (Rd, Handle, Rd, Handle) {
    let (buffer, h) = rig.large();
    let edit = bytes::Edit { at: 0, len: 5, bytes: b"new".to_vec() };
    assert_eq!(
        raw_replace(rig, h, 1, vec![edit]),
        Reply::ok(Out::Bytes(encode(&2_u64)))
    );
    let (job, reader) = start(rig, h);
    assert!(!rig.save_status(reader).done);
    (buffer, h, job, reader)
}

/// Whether each unsaved Buffer is just being saved.
fn listed(rig: &Rig) -> Vec<bool> {
    let opener = rig.open(rig.open, Rights::READ);
    let Reply::Ready(Ok(Out::Bytes(wire))) =
        rig.call(opener, "open", 2, encode(&()))
    else {
        panic!("no list")
    };
    let texts = decode::<Vec<reovim_text_api::open::Unsaved>>(&wire).unwrap();
    texts.iter().map(|text| text.saving).collect()
}

#[test]
fn unsaved_text_says_that_it_is_on_its_way_to_its_file() {
    let rig = Rig::new("unsaved-stream");
    let (_, h, _, reader) = staged(&rig);
    assert_eq!(listed(&rig), [true]);
    let edit = bytes::Edit { at: 0, len: 0, bytes: b"x".to_vec() };
    let edited = raw_replace(&rig, h, 2, vec![edit]);
    assert_eq!(edited, Reply::ok(Out::Bytes(encode(&3_u64))));
    assert_eq!(listed(&rig), [false], "typed after the save began");
    assert_eq!(rig.finish_save(reader).error, "");
    assert_eq!(listed(&rig), [false]);
}

#[test]
fn a_copy_under_another_name_does_not_take_the_text_to_its_file() {
    let rig = Rig::new("unsaved-copy");
    let (_, h) = rig.large();
    let edit = bytes::Edit { at: 0, len: 5, bytes: b"new".to_vec() };
    raw_replace(&rig, h, 1, vec![edit]);
    let target = rig.file("copy", b"");
    let ask = publish::SaveAs { expected: 2, target, guarded: false };
    let Reply::Ready(Ok(Out::Bytes(wire))) =
        rig.call(h, "publish", 3, encode(&ask))
    else {
        panic!("no copy")
    };
    let reader = rig.open(decode(&wire).unwrap(), Rights::READ);
    assert!(!rig.save_status(reader).done);
    assert_eq!(listed(&rig), [false]);
}

/// A Client that dies closes the job it reads.
#[test]
fn a_whole_save_ends_for_the_buffer_without_a_reader() {
    let rig = Rig::new("unread-save");
    let buffer = rig.buffer(rig.file("whole", b"old\n"));
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert_eq!(rig.replace(h, 0, 3, "new"), DONE);
    let (job, reader) = start(&rig, h);
    rig.ok(Op::Close { h: reader });
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !listed(&rig).is_empty() {
        assert!(std::time::Instant::now() < end, "never saved");
        std::thread::yield_now();
    }
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (2, 2));
    assert_eq!(rig.disk("whole"), b"new\n");
    let gone = rig.call(h, "publish", 4, encode(&job));
    assert_eq!(gone, Reply::err(Error::Gone));
}

/// Without its reader nobody asks for the rest of the copy.
#[test]
fn an_unsealed_save_is_given_up_with_its_reader() {
    let rig = Rig::new("unread-stream");
    let (_, h, job, reader) = staged(&rig);
    assert_eq!(listed(&rig), [true]);
    rig.ok(Op::Close { h: reader });
    let cancelled = rig.call(h, "publish", 4, encode(&job));
    assert_eq!(cancelled, Reply::err(Error::Gone));
    assert_eq!(listed(&rig), [false]);
    assert!(rig.disk("large").starts_with(b"start"));
}

#[test]
fn only_the_writable_buffer_can_cancel_its_unsealed_job() {
    let rig = Rig::new("cancel-stream");
    let (buffer, h, job, reader) = staged(&rig);
    let other = rig.open(rig.new_buffer(), Rights::WRITE);
    let readonly = rig.open(buffer, Rights::READ);
    let cancel = |h| rig.call(h, "publish", 4, encode(&job));
    assert_eq!(cancel(readonly), Reply::err(Error::Denied));
    assert_eq!(cancel(other), Reply::err(Error::Invalid));
    assert_eq!(cancel(h), Reply::ok(Out::Bytes(encode(&true))));
    let status = rig.save_status(reader);
    assert!(status.done);
    assert_eq!(status.error, "cancelled");
    assert_eq!(status.revision, 2);
    assert_eq!(cancel(h), Reply::ok(Out::Bytes(encode(&false))));
    assert_eq!(rig.save_status(reader), status);
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (2, 1));
    assert_eq!(rig.raw_read(h, 2, 0, 3), b"new");
    rig.ok(Op::Close { h: reader });
    assert_eq!(cancel(h), Reply::err(Error::Gone));
    let disk = rig.disk("large");
    assert!(disk.starts_with(b"start") && disk.ends_with(b"end"));
}

#[test]
fn a_sealed_stream_still_installs_and_publishes() {
    let rig = Rig::new("already-sealed");
    let (_, h, job, reader) = staged(&rig);
    // Observe the seal at the store, before another read can publish.
    let end = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while !rig.sealed.get() {
        assert!(std::time::Instant::now() < end, "no seal");
        assert!(!rig.save_status(reader).done);
        std::thread::yield_now();
    }
    assert_eq!(
        rig.call(h, "publish", 4, encode(&job)),
        Reply::ok(Out::Bytes(encode(&false)))
    );
    assert_eq!(rig.finish_save(reader).error, "");
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (2, 2));
    let disk = rig.disk("large");
    assert!(disk.starts_with(b"new") && disk.ends_with(b"end"));
    rig.ok(Op::Close { h: reader });
}

#[test]
fn a_whole_write_is_sealed_from_the_start() {
    let rig = Rig::new("whole-write");
    let buffer = rig.buffer(rig.file("whole", b"old\n"));
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert_eq!(rig.replace(h, 0, 3, "new"), DONE);
    let (job, reader) = start(&rig, h);
    assert_eq!(
        rig.call(h, "publish", 4, encode(&job)),
        Reply::ok(Out::Bytes(encode(&false)))
    );
    assert_eq!(rig.finish_save(reader).error, "");
    assert_eq!(rig.disk("whole"), b"new\n");
    rig.ok(Op::Close { h: reader });
}

#[test]
fn an_older_publish_caller_is_refused_before_starting_a_save() {
    let rig = Rig::new("old-save-caller");
    let buffer = rig.buffer(rig.file("note", b"old\n"));
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert_eq!(rig.replace(h, 0, 3, "new"), DONE);
    let mut previous = publish::decl();
    previous.ver = 5;
    let call =
        Op::Call { h, api: previous.hash(), method: 2, input: encode(&2_u64) };
    assert_eq!(rig.submit(call), Reply::err(Error::Unsupported));
    assert_eq!(rig.disk("note"), b"old\n");
    assert_eq!((rig.tree(h).1, rig.tree(h).2), (2, 1));
}

/// The first save has put its file in place and nobody has read its job.
#[test]
fn a_guarded_save_behind_a_save_that_has_just_ended_is_no_outside_edit() {
    let rig = Rig::new("save-behind-save");
    let buffer = rig.buffer(rig.file("note", b"old\n"));
    let first = rig.open(buffer, Rights::READ | Rights::WRITE);
    let second = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert_eq!(rig.replace(first, 0, 3, "new"), DONE);
    let (_, reader) = start(&rig, first);
    let end = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while rig.disk("note") != b"new\n" {
        assert!(std::time::Instant::now() < end, "no first file");
        std::thread::yield_now();
    }
    assert_eq!(rig.replace(second, 0, 3, "newer"), DONE);
    let guarded = |rig: &Rig| {
        rig.submit(Op::Call {
            h: second,
            api: reovim_text_api::write_guard::hash(),
            method: 0,
            input: encode(&3_u64),
        })
    };
    let mut answer = guarded(&rig);
    // The name is there before the writer has ended.
    while answer == Reply::err(Error::Busy) {
        assert!(std::time::Instant::now() < end, "no second save");
        std::thread::yield_now();
        answer = guarded(&rig);
    }
    let Reply::Ready(Ok(Out::Bytes(job))) = answer else {
        panic!("{answer:?}")
    };
    let job: Rd = decode(&job).unwrap();
    assert_ne!(job, Rd::NONE, "refused as another program's file");
    let job = rig.open(job, Rights::READ);
    assert_eq!(rig.finish_save(job).error, "");
    assert_eq!(rig.disk("note"), b"newer\n");
    assert_eq!(rig.finish_save(reader).error, "");
}

/// A forced save goes over the version it was told of and over no other,
/// also where the file changes once the save has begun.
#[test]
fn a_forced_save_goes_over_no_change_but_the_one_told() {
    use reovim_sdk::store::version;
    use reovim_text_api::write_guard;
    let rig = Rig::new("told-save");
    let source = rig.file("f", b"old\n");
    let h = rig.open(rig.buffer(source), Rights::READ | Rights::WRITE);
    assert_eq!(rig.replace(h, 0, 3, "new"), DONE);
    let file = rig.open(source, Rights::READ);
    let version = || -> u64 {
        let (api, input) = (version::hash(), encode(&()));
        let ask = Op::Call { h: file, api, method: 0, input };
        let Out::Bytes(bytes) = rig.ok(ask) else { panic!("no version") };
        decode(&bytes).unwrap()
    };
    let over = |told| {
        let input = encode(&write_guard::Over { expected: 0, told });
        let api = write_guard::hash();
        let Out::Bytes(job) = rig.ok(Op::Call { h, api, method: 2, input })
        else {
            panic!("no job")
        };
        decode::<Rd>(&job).unwrap()
    };
    let theirs = |bytes: &[u8]| rig.file("f", bytes);
    theirs(b"theirs\n");
    assert_eq!(over(0), Rd::NONE, "nobody was told");
    let told = version();
    theirs(b"theirs too\n");
    assert_eq!(over(told), Rd::NONE, "another change came");
    assert_eq!(rig.disk("f"), b"theirs too\n");
    let job = rig.open(over(version()), Rights::READ);
    assert_eq!(rig.finish_save(job).error, "");
    assert_eq!(rig.disk("f"), b"new\n");
    // Nothing has changed since, so nothing has to be told of.
    assert_eq!(rig.replace(h, 0, 3, "own"), DONE);
    let job = rig.open(over(0), Rights::READ);
    assert_eq!(rig.finish_save(job).error, "");
    assert_eq!(rig.disk("f"), b"own\n");
}
