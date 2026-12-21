//! Only the draft that started a save can ask its Buffer to stop it.

use super::{
    Calls, Draft, Drafts, Error, Op, Out, Rd, Reply, Rig, Rights, encode, ops,
    publish, save_finished, save_status, settle,
};

fn cancel(it: &Drafts, draft: Draft, job: Rd) -> Reply<Out> {
    it.calls().submit(Op::Call {
        h: draft.h,
        api: publish::hash(),
        method: 4,
        input: encode(&job),
    })
}

fn stream(rig: &Rig) -> (Drafts, Draft) {
    std::fs::File::create(rig.dir().join("note"))
        .unwrap()
        .set_len(100_000_000)
        .unwrap();
    let it = Drafts::over(rig);
    let source = rig.client().resolve("/module/fs/root/note").unwrap();
    let draft = it.open(source);
    (it, draft)
}

#[test]
fn a_draft_cancels_its_own_stream_and_keeps_the_job_readable() {
    let rig = Rig::new("draft-cancel-stream");
    let (it, draft) = stream(&rig);
    let other = it.scratch();
    let job = it.on(|ctx| publish::Call(ctx, draft.h).start_save(0)).unwrap();
    let h = it.calls().open(job, Rights::READ).unwrap();
    let started = save_status(&it, h);
    assert!(!started.done);
    assert_eq!(cancel(&it, other, job), Reply::err(Error::Invalid));
    assert_eq!(cancel(&it, draft, job), Reply::ok(Out::Bytes(encode(&true))));
    let saved = save_status(&it, h);
    assert_eq!(saved.revision, started.revision);
    assert!(saved.done);
    assert_eq!(saved.error, "cancelled");
    assert_eq!(cancel(&it, draft, job), Reply::ok(Out::Bytes(encode(&false))));
    ops::close(&it.calls(), h).unwrap();
    assert_eq!(cancel(&it, draft, job), Reply::err(Error::Gone));
}

#[test]
fn cancelling_before_capture_does_not_cancel_the_held_edit() {
    let rig = Rig::new("draft-cancel-held");
    rig.file("note", b"first\n");
    let it = Drafts::over(&rig);
    let source = rig.client().resolve("/module/fs/root/note").unwrap();
    let draft = it.open(source);
    let _frame = it.host.wire().frame_scope();
    rig.hold_flush(true);
    it.edit(draft, 0, 0, "A").unwrap();
    it.sync(draft).unwrap();
    let job = it.on(|ctx| publish::Call(ctx, draft.h).start_save(0)).unwrap();
    let h = it.calls().open(job, Rights::READ).unwrap();
    assert_eq!(save_status(&it, h).revision, 0);
    assert_eq!(cancel(&it, draft, job), Reply::ok(Out::Bytes(encode(&true))));
    let status = save_finished(&it, h);
    assert_eq!(status.error, "cancelled");
    assert_eq!(status.revision, 0);
    ops::close(&it.calls(), h).unwrap();
    rig.hold_flush(false);
    settle(&it, draft);
    assert_eq!(it.bytes(draft.rd), b"Afirst\n");
    assert_ne!(it.tree(draft).head, it.tree(draft).published);
    assert_eq!(rig.disk("note"), b"first\n");
}

#[test]
fn a_submitted_capture_must_answer_before_the_draft_can_cancel() {
    let rig = Rig::new("draft-cancel-capture");
    let source = reovim_rig::SaveSource::new(b"before\n");
    rig.load("controlled", source.booted()).unwrap();
    let it = Drafts::over(&rig);
    let file = rig.client().resolve("/module/controlled/file").unwrap();
    let draft = it.open(file);
    it.edit(draft, 0, 0, "x").unwrap();
    it.sync(draft).unwrap();
    let _frame = it.host.wire().frame_scope();
    let job = it.on(|ctx| publish::Call(ctx, draft.h).start_save(0)).unwrap();
    let h = it.calls().open(job, Rights::READ).unwrap();

    // Freeze and submit. Only the wire runs until the store sees the write,
    // so the draft still has no answer to its capture request.
    it.host.poll_owned();
    it.host.poll_owned();
    for _ in 0..128 {
        it.host.wire().poll_owned();
        if source.started() {
            break;
        }
    }
    assert!(source.started());
    assert_eq!(save_status(&it, h).revision, 0);
    assert_eq!(cancel(&it, draft, job), Reply::err(Error::Busy));
    assert!(!save_status(&it, h).done);
    source.complete(Ok(()));
    let saved = save_finished(&it, h);
    assert!(saved.error.is_empty(), "{saved:?}");
    assert_eq!(saved.revision, it.tree(draft).published);
    assert_eq!(source.bytes(), b"xbefore\n");
    ops::close(&it.calls(), h).unwrap();
}

#[test]
fn reading_a_stream_in_a_frame_keeps_its_job_for_a_later_cancel() {
    let rig = Rig::new("draft-cancel-after-frame");
    let (it, draft) = stream(&rig);
    let job = it.on(|ctx| publish::Call(ctx, draft.h).start_save(0)).unwrap();
    let h = it.calls().open(job, Rights::READ).unwrap();
    let frame = it.host.wire().frame_scope();
    let started = save_status(&it, h);
    assert!(!started.done);
    assert_eq!(cancel(&it, draft, job), Reply::err(Error::Busy));
    drop(frame);
    assert_eq!(cancel(&it, draft, job), Reply::ok(Out::Bytes(encode(&true))));
    let saved = save_status(&it, h);
    assert!(saved.done);
    assert_eq!(saved.error, "cancelled");
    assert_eq!(saved.revision, started.revision);
    ops::close(&it.calls(), h).unwrap();
}
