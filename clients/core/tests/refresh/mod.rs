//! Refresh uses real Text and FS services through each Client's public draft.

use super::{Draft, Drafts};
use reovim_client_api::draft;
use reovim_kernel_interface::{Calls, Error, Handle, Rights};
use reovim_rig::Rig;
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use reovim_text_api::history;
use std::time::{Duration, Instant};

fn open(drafts: &Drafts) -> Draft {
    let source =
        cell::resolve(&drafts.calls(), ROOT, "/module/fs/root/file").unwrap();
    drafts.open(source)
}

fn setup(name: &str) -> (Rig, Drafts, Draft) {
    let rig = Rig::new(name);
    rig.file("file", b"before\n");
    let drafts = Drafts::over(&rig);
    let draft = open(&drafts);
    (rig, drafts, draft)
}

fn generation(drafts: &Drafts, draft: Draft) -> u64 {
    drafts.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap()
}

fn start(drafts: &Drafts, draft: Draft) -> Handle {
    let expected = generation(drafts, draft);
    let job =
        drafts.on(|ctx| draft::Call(ctx, draft.h).refresh(expected)).unwrap();
    drafts.calls().open(job, Rights::READ).unwrap()
}

fn status(drafts: &Drafts, h: Handle) -> draft::Refresh {
    decode(&ops::read(&drafts.calls(), h, 0, 128).unwrap()).unwrap()
}

fn finish(drafts: &Drafts, h: Handle) -> draft::Refresh {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = status(drafts, h);
        if status.done {
            return status;
        }
        assert!(Instant::now() < deadline, "draft refresh did not settle");
    }
}

#[test]
fn two_clients_share_one_refresh_but_only_the_clean_draft_adopts_it() {
    let (rig, first, a) = setup("draft-source-shared");
    let second = Drafts::over(&rig);
    let b = open(&second);
    assert_eq!(first.points(a, "over"), second.points(b, "over"));
    second.edit(b, 0, 0, "typed ").unwrap();
    rig.file("file", b"after\n");
    let job = start(&first, a);
    let complete = finish(&first, job);
    assert_eq!((complete.error.as_str(), complete.external), ("", false));
    assert_eq!(first.bytes(a.rd), b"after\n");
    assert_eq!(first.tree(a).head, first.tree(a).published);
    let other = start(&second, b);
    let refused = finish(&second, other);
    assert_eq!((refused.error.as_str(), refused.external), ("Stale", true));
    assert_eq!(second.bytes(b.rd), b"typed before\n");
    assert_eq!(second.sync(b), Err(Error::Stale));
    second.edit(b, 0, 0, "more ").unwrap();
    assert_eq!(second.bytes(b.rd), b"more typed before\n");
    assert_eq!(second.sync(b), Err(Error::Stale));
    second.reload(b).unwrap();
    assert_eq!(second.bytes(b.rd), b"after\n");
    let cleared = start(&second, b);
    assert!(!finish(&second, cleared).external);
    first.walk(a, true).unwrap();
    assert_eq!(first.bytes(a.rd), b"before\n");
    ops::close(&first.calls(), job).unwrap();
    for h in [other, cleared] {
        ops::close(&second.calls(), h).unwrap();
    }
}

#[test]
fn unchanged_source_does_not_flush_or_flag_pending_edits() {
    let (_rig, drafts, draft) = setup("draft-source-unchanged");
    drafts.edit(draft, 0, 0, "typed ").unwrap();
    let expected = generation(&drafts, draft);
    let job = start(&drafts, draft);
    let status = finish(&drafts, job);
    assert_eq!((status.error.as_str(), status.external), ("", false));
    assert_eq!(generation(&drafts, draft), expected);
    assert_eq!(drafts.bytes(draft.rd), b"typed before\n");
    assert_eq!(drafts.bytes(drafts.points(draft, "over")), b"before\n");
    drafts.sync(draft).unwrap();
    assert_eq!(drafts.bytes(drafts.points(draft, "over")), b"typed before\n");
    ops::close(&drafts.calls(), job).unwrap();
}

#[test]
fn typing_after_server_install_retains_the_draft_and_flags_the_conflict() {
    let (rig, drafts, draft) = setup("draft-source-typing");
    rig.file("file", &vec![b'x'; 100_000]);
    let job = start(&drafts, draft);
    let server = drafts.points(draft, "over");
    let h = drafts.calls().open(server, Rights::READ).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while drafts.on(|ctx| history::Call(ctx, h).tree()).unwrap().head == 1 {
        assert!(!status(&drafts, job).done);
        assert!(Instant::now() < deadline);
    }
    drafts.edit(draft, 0, 0, "typed ").unwrap();
    let status = finish(&drafts, job);
    assert_eq!((status.error.as_str(), status.external), ("Stale", true));
    assert_eq!(drafts.bytes(draft.rd), b"typed before\n");
    assert_eq!(rig.disk("file"), vec![b'x'; 100_000]);
    ops::close(&drafts.calls(), h).unwrap();
    ops::close(&drafts.calls(), job).unwrap();
}

#[test]
fn deleted_source_retains_clean_content_and_wrong_generations_refuse() {
    let (rig, drafts, draft) = setup("draft-source-deleted");
    assert_eq!(
        drafts.on(|ctx| draft::Call(ctx, draft.h).refresh(0)),
        Err(Error::Invalid)
    );
    assert_eq!(
        drafts.on(|ctx| draft::Call(ctx, draft.h).refresh(999)),
        Err(Error::Stale)
    );
    std::fs::remove_file(rig.dir().join("file")).unwrap();
    let job = start(&drafts, draft);
    let status = finish(&drafts, job);
    assert_ne!(status.error, "");
    assert!(!status.external);
    assert_eq!(drafts.bytes(draft.rd), b"before\n");
    assert_eq!(drafts.sync(draft), Ok(()));
    ops::close(&drafts.calls(), job).unwrap();
}

#[test]
fn closing_the_last_job_reader_cancels_before_source_install() {
    let (rig, drafts, draft) = setup("draft-source-cancel");
    rig.file("file", b"external\n");
    let job = start(&drafts, draft);
    assert!(!status(&drafts, job).done);
    ops::close(&drafts.calls(), job).unwrap();
    assert_eq!(drafts.bytes(draft.rd), b"before\n");
    assert_eq!(drafts.bytes(drafts.points(draft, "over")), b"before\n");
    let retry = start(&drafts, draft);
    assert_eq!(finish(&drafts, retry).error, "");
    assert_eq!(drafts.bytes(draft.rd), b"external\n");
    ops::close(&drafts.calls(), retry).unwrap();
}
