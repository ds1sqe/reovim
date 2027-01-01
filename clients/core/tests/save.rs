//! Explicit save jobs through the wire, server and retained client draft.

use std::cell::Cell;
use std::rc::Rc;

use reovim_client::Host;
use reovim_client_api::buffers;
use reovim_kernel_interface::{Calls, Error, Handle, Op, Rd, Rights};
use reovim_rig::{Rig, SaveSource};
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use reovim_text_api::{SAVE_RETRY, SAVE_STATUS_BYTES, history, publish, text};

thread_local! { static NOW: Cell<u64> = const { Cell::new(0) }; }

/// Each look at the clock is a millisecond after the one before.
fn clock() -> u64 {
    NOW.set(NOW.get() + 1_000_000);
    NOW.get()
}

fn fixture(
    name: &str,
    bytes: &[u8],
) -> (Rig, Rc<SaveSource>, Rc<Host>, Handle) {
    let rig = Rig::new(name);
    let source = SaveSource::new(bytes);
    rig.load("controlled", source.booted()).unwrap();
    let host = Rc::new(Host::over(rig.client(), clock));
    reovim_client::dev::boot(
        &host,
        Box::new(|_| None),
        reovim_client::Clip::none(),
        "",
        None,
        None,
        "",
    )
    .unwrap();
    let ctx = host.own();
    let mut caller = &ctx as &dyn reovim_kernel_interface::Calls;
    let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let source_rd =
        cell::resolve(&ctx, ROOT, "/module/controlled/file").unwrap();
    let draft = buffers::Call(&mut caller, h).open(source_rd).unwrap();
    ops::close(&ctx, h).unwrap();
    let h = ctx.open(draft, Rights::READ.union(Rights::WRITE)).unwrap();
    (rig, source, host, h)
}

fn edit(host: &Host, h: Handle, value: &str) {
    let ctx = host.own();
    let mut caller = &ctx as &dyn reovim_kernel_interface::Calls;
    text::Call(&mut caller, h)
        .replace(text::Edit { at: 0, len: 0, text: value.into() })
        .unwrap();
}

/// The save names the state that its pending edit made, also where the
/// server numbered on from what another Client typed and undid.
#[test]
fn a_save_of_a_pending_edit_names_the_state_it_made() {
    let (rig, source, host, h) = fixture("save-number", b"before\n");
    let ctx = host.own();
    let mut caller = &ctx as &dyn reovim_kernel_interface::Calls;
    let over = cell::resolve(&ctx, ROOT, "/self/dev/buffers/0/over").unwrap();
    let over = decode(&ops::bytes(&ctx, over).unwrap()).unwrap();
    let mut other = rig.client();
    let theirs = other.open(over, Rights::READ.union(Rights::WRITE)).unwrap();
    for _ in 0..2 {
        let edit = text::Edit { at: 0, len: 0, text: "theirs ".into() };
        text::Call(other.tree(), theirs).replace(edit).unwrap();
        history::Call(other.tree(), theirs).undo().unwrap();
    }
    edit(&host, h, "saved ");
    let job = publish::Call(&mut caller, h).start_save(0).unwrap();
    source.complete(Ok(()));
    let status: publish::Status =
        decode(&ops::bytes(&ctx, job).unwrap()).unwrap();
    assert!(status.done && status.error.is_empty(), "{status:?}");
    let shared = history::Call(other.tree(), theirs).current().unwrap();
    assert_eq!((shared.head, shared.published), (4, 4));
    let shown = history::Call(&mut caller, h).current().unwrap();
    assert_eq!((status.revision, shown), (4, shared));
    assert_eq!(source.bytes(), b"saved before\n");
}

#[test]
fn completion_publishes_the_snapshot_while_a_later_edit_stays_modified() {
    let (_rig, source, host, h) = fixture("save-revision", b"before\n");
    edit(&host, h, "saved ");
    let ctx = host.own();
    let mut caller = &ctx as &dyn reovim_kernel_interface::Calls;
    let mut call = publish::Call(&mut caller, h);
    assert_eq!(call.start_save(999), Err(Error::Stale));
    let job = call.start_save(0).unwrap();
    let held = ops::watch(&ctx, job).unwrap();
    let before: publish::Status =
        decode(&ops::read(&ctx, held, 0, SAVE_STATUS_BYTES).unwrap()).unwrap();
    assert!(!before.done);
    assert_eq!(source.bytes(), b"before\n");
    let next = publish::Call(&mut caller, h).start_save(0).unwrap();
    let next = ctx.open(next, Rights::READ).unwrap();
    assert!(!status(&host, next).done, "it waits for the first");
    ops::close(&ctx, next).unwrap();
    edit(&host, h, "later ");
    source.complete(Ok(()));
    let after: publish::Status =
        decode(&ops::read(&ctx, held, 0, SAVE_STATUS_BYTES).unwrap()).unwrap();
    assert!(after.done && after.error.is_empty());
    assert_eq!(after.revision, before.revision);
    let tree = history::Call(&mut caller, h).tree().unwrap();
    assert_eq!(tree.published, after.revision);
    assert_ne!(tree.head, tree.published);
    assert_eq!(source.bytes(), b"saved before\n");
    ops::close(&ctx, held).unwrap();
    assert!(ops::info(&ctx, job).is_err(), "closing releases the job");
}

#[test]
fn a_failed_job_retains_both_the_disk_and_modified_revision() {
    let (_rig, source, host, h) = fixture("save-failed", b"before\n");
    edit(&host, h, "changed ");
    let ctx = host.own();
    let mut caller = &ctx as &dyn reovim_kernel_interface::Calls;
    let job = publish::Call(&mut caller, h).start_save(0).unwrap();
    let held = ops::watch(&ctx, job).unwrap();
    source.complete(Err(Error::Denied));
    let status: publish::Status =
        decode(&ops::read(&ctx, held, 0, SAVE_STATUS_BYTES).unwrap()).unwrap();
    assert!(status.done);
    assert_eq!(status.error, "Denied");
    let tree = history::Call(&mut caller, h).tree().unwrap();
    assert_ne!(tree.head, tree.published);
    assert_eq!(source.bytes(), b"before\n");
    let (events, _) = ops::since(&ctx, 0).unwrap();
    assert!(events.iter().any(|event| event.rd == job));
    ops::close(&ctx, held).unwrap();
    publish::Call(&mut caller, h).save().unwrap();
    assert_eq!(source.bytes(), b"changed before\n");
}

#[test]
fn closing_a_running_job_releases_it_without_claiming_the_write_was_undone() {
    let (_rig, source, host, h) = fixture("save-close", b"before\n");
    edit(&host, h, "saved ");
    let ctx = host.own();
    let mut caller = &ctx as &dyn Calls;
    let job = publish::Call(&mut caller, h).start_save(0).unwrap();
    let held = ctx.open(job, Rights::READ).unwrap();
    ops::close(&ctx, held).unwrap();
    assert!(ops::info(&ctx, job).is_err());
    source.complete(Ok(()));
    assert_eq!(source.bytes(), b"saved before\n");
    let tree = history::Call(&mut caller, h).tree().unwrap();
    assert_ne!(tree.head, tree.published, "uncollected is never clean");
}

/// No other draft is of this Buffer, so none can take the job over.
#[test]
fn a_draft_that_closes_during_its_save_closes_the_job() {
    let (_rig, source, host, h) = fixture("save-draft-closed", b"before\n");
    edit(&host, h, "saved ");
    let ctx = host.own();
    let mut caller = &ctx as &dyn reovim_kernel_interface::Calls;
    let job = publish::Call(&mut caller, h).start_save(0).unwrap();
    assert!(source.started());
    let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    let [draft] = ops::children(&ctx, list).unwrap()[..] else { panic!() };
    ops::close(&ctx, h).unwrap();
    let list = ctx.open(list, Rights::WRITE).unwrap();
    buffers::Call(&mut caller, list).close(draft).unwrap();
    assert!(ops::info(&ctx, draft).is_err());
    assert!(ops::info(&ctx, job).is_err());
    source.complete(Ok(()));
    host.poll_owned();
    assert_eq!(source.bytes(), b"saved before\n");
}

#[test]
fn collecting_an_older_job_cannot_undo_a_later_synchronous_save_marker() {
    let (_rig, source, host, h) = fixture("save-marker-order", b"before\n");
    edit(&host, h, "first ");
    let ctx = host.own();
    let mut caller = &ctx as &dyn Calls;
    let job = publish::Call(&mut caller, h).start_save(0).unwrap();
    let held = ctx.open(job, Rights::READ).unwrap();
    source.complete(Ok(()));
    edit(&host, h, "second ");
    publish::Call(&mut caller, h).save().unwrap();
    let saved = history::Call(&mut caller, h).tree().unwrap();
    assert_eq!(saved.head, saved.published);
    let old: publish::Status =
        decode(&ops::read(&ctx, held, 0, SAVE_STATUS_BYTES).unwrap()).unwrap();
    assert_ne!(old.revision, saved.published);
    let after = history::Call(&mut caller, h).tree().unwrap();
    assert_eq!(after.published, saved.published);
    assert_eq!(source.bytes(), b"second first before\n");
    ops::close(&ctx, held).unwrap();
}

#[test]
fn a_save_keeps_large_existing_buffers_within_their_text_storage_budget() {
    let bytes = b"line\n".repeat(300_000);
    let (_rig, source, host, h) = fixture("save-large", &bytes);
    edit(&host, h, "saved ");
    let ctx = host.own();
    let mut caller = &ctx as &dyn Calls;
    let job = publish::Call(&mut caller, h).start_save(0).unwrap();
    let held = ctx.open(job, Rights::READ).unwrap();
    source.complete(Ok(()));
    let status: publish::Status =
        decode(&ops::read(&ctx, held, 0, SAVE_STATUS_BYTES).unwrap()).unwrap();
    assert!(status.done && status.error.is_empty());
    assert_eq!(source.bytes(), [b"saved ".as_slice(), &bytes].concat());
    let tree = history::Call(&mut caller, h).tree().unwrap();
    assert_eq!(tree.head, tree.published);
    ops::close(&ctx, held).unwrap();
}

fn framed_job(host: &Host, h: Handle) -> (Rd, Handle) {
    let ctx = host.own();
    let mut caller = &ctx as &dyn Calls;
    let job = publish::Call(&mut caller, h).start_save(0).unwrap();
    (job, ctx.open(job, Rights::READ).unwrap())
}

fn status(host: &Host, held: Handle) -> publish::Status {
    decode(&ops::read(&host.own(), held, 0, SAVE_STATUS_BYTES).unwrap())
        .unwrap()
}

fn until(host: &Host, ready: impl Fn() -> bool) {
    for _ in 0..2048 {
        host.poll_owned();
        host.serve();
        if ready() {
            return;
        }
    }
    panic!("save did not reach its controlled completion");
}

#[test]
fn a_framed_job_keeps_its_captured_revision_through_durable_failure() {
    let (_rig, source, host, h) = fixture("save-framed-failure", b"before\n");
    let _frame = host.wire().frame_scope();
    edit(&host, h, "saved ");
    let (_, held) = framed_job(&host, h);
    assert_eq!(status(&host, held).revision, 0);
    until(&host, || source.started() && status(&host, held).revision != 0);
    let captured = status(&host, held);
    assert!(!captured.done);
    edit(&host, h, "later ");
    source.complete(Err(Error::Denied));
    until(&host, || status(&host, held).done);
    let failed = status(&host, held);
    assert_eq!(failed.revision, captured.revision);
    assert_eq!(failed.error, "Denied");
    assert_eq!(source.bytes(), b"before\n");
    ops::close(&host.own(), held).unwrap();
}

#[test]
fn closing_a_framed_job_does_not_undo_its_captured_write() {
    let (_rig, source, host, h) = fixture("save-framed-close", b"before\n");
    let _frame = host.wire().frame_scope();
    edit(&host, h, "saved ");
    let (job, held) = framed_job(&host, h);
    until(&host, || source.started() && status(&host, held).revision != 0);
    ops::close(&host.own(), held).unwrap();
    assert!(ops::info(&host.own(), job).is_err());
    for _ in 0..64 {
        host.poll_owned();
        host.serve();
    }
    source.complete(Ok(()));
    assert_eq!(source.bytes(), b"saved before\n");
    let (_, next) = framed_job(&host, h);
    until(&host, || source.started());
    source.complete(Ok(()));
    until(&host, || status(&host, next).done);
    assert_eq!(status(&host, next).error, "");
    ops::close(&host.own(), next).unwrap();
}

#[test]
fn an_existing_job_switches_to_cached_status_when_a_frame_begins() {
    let (_rig, source, host, h) = fixture("save-enter-frame", b"before\n");
    edit(&host, h, "saved ");
    let (_, held) = framed_job(&host, h);
    assert!(source.started());
    let _frame = host.wire().frame_scope();
    let captured = status(&host, held);
    assert!(!captured.done);
    assert_ne!(captured.revision, 0);
    source.complete(Ok(()));
    until(&host, || status(&host, held).done);
    assert_eq!(status(&host, held).revision, captured.revision);
    assert_eq!(source.bytes(), b"saved before\n");
    ops::close(&host.own(), held).unwrap();
}

#[test]
fn closing_before_capture_leaves_room_for_the_next_explicit_save() {
    let (_rig, source, host, h) = fixture("save-close-admission", b"before\n");
    let _frame = host.wire().frame_scope();
    edit(&host, h, "saved ");
    let (_, first) = framed_job(&host, h);
    ops::close(&host.own(), first).unwrap();
    assert!(!source.started());
    let (_, next) = framed_job(&host, h);
    until(&host, || source.started());
    source.complete(Ok(()));
    until(&host, || status(&host, next).done);
    assert_eq!(status(&host, next).error, "");
    assert_eq!(source.bytes(), b"saved before\n");
    ops::close(&host.own(), next).unwrap();
}

/// The server has not heard yet that the job was closed.
#[test]
fn a_draft_closes_right_behind_the_end_of_its_save() {
    let (_rig, source, host, h) = fixture("save-close-behind", b"before\n");
    let frame = host.wire().frame_scope();
    edit(&host, h, "saved ");
    let (job, held) = framed_job(&host, h);
    until(&host, || source.started());
    source.complete(Ok(()));
    until(&host, || status(&host, held).done);
    let ctx = host.own();
    ops::close(&ctx, held).unwrap();
    assert!(ops::info(&ctx, job).is_err());
    drop(frame);
    let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    let [draft] = ops::children(&ctx, list).unwrap()[..] else { panic!() };
    ops::close(&ctx, h).unwrap();
    let list = ctx.open(list, Rights::WRITE).unwrap();
    let mut caller = &ctx as &dyn Calls;
    assert_eq!(buffers::Call(&mut caller, list).close(draft), Ok(()));
    assert_eq!(source.bytes(), b"saved before\n");
}

#[test]
fn a_peer_history_call_cannot_overtake_an_uncaptured_save() {
    use reovim_kernel_interface::{Op, Reply};
    let (_rig, source, host, h) = fixture("save-history-order", b"before\n");
    let _frame = host.wire().frame_scope();
    edit(&host, h, "saved ");
    let (_, held) = framed_job(&host, h);
    let undo =
        Op::Call { h, api: history::hash(), method: 2, input: Vec::new() };
    assert_eq!(host.own().submit(undo), Reply::err(Error::Busy));
    until(&host, || source.started());
    source.complete(Ok(()));
    until(&host, || status(&host, held).done);
    assert_eq!(source.bytes(), b"saved before\n");
    ops::close(&host.own(), held).unwrap();
}

#[test]
fn an_external_save_supersedes_b_without_changing_bs_status_revision() {
    let (rig, source, host, h) =
        fixture("save-external-publication", b"before\n");
    let own = host.own();
    let over = over(&host);
    let mut oracle = rig.client();
    let _frame = host.wire().frame_scope();
    edit(&host, h, "saved ");
    let (_, held) = framed_job(&host, h);
    until(&host, || source.started() && status(&host, held).revision != 0);
    let captured = status(&host, held).revision;
    source.complete(Ok(()));
    let edit = text::Edit { at: 0, len: 0, text: "external ".into() };
    oracle.call_by_name(over, "replace", reovim_sdk::encode(&edit)).unwrap();
    oracle.call_by_name(over, "save", Vec::new()).unwrap();
    let expected: history::Tree =
        decode(&oracle.call_by_name(over, "tree", Vec::new()).unwrap())
            .unwrap();
    assert_ne!(expected.published, captured);
    until(&host, || status(&host, held).done);
    let done = status(&host, held);
    assert_eq!(done.revision, captured);
    assert_eq!(done.error, "");
    let mut ctx = &own as &dyn Calls;
    let actual = history::Call(&mut ctx, h).tree().unwrap();
    assert_eq!(actual.published, expected.published);
    assert!(actual.nodes.iter().any(|node| node.id == actual.published));
    assert_eq!(actual.head, captured);
    assert_ne!(actual.head, actual.published);
    assert_eq!(source.bytes(), b"external saved before\n");
    ops::close(&own, held).unwrap();
}

#[test]
fn a_closed_observer_never_collects_publication_from_an_inflight_read() {
    for phase in 0..16 {
        closed_read(phase);
    }
}

fn closed_read(phase: usize) {
    let name = format!("save-close-read-{phase}");
    let (_rig, source, host, h) = fixture(&name, b"before\n");
    let _frame = host.wire().frame_scope();
    edit(&host, h, "saved ");
    let (_, held) = framed_job(&host, h);
    until(&host, || source.started() && status(&host, held).revision != 0);
    for _ in 0..phase {
        host.poll_owned();
        host.serve();
    }
    source.complete(Ok(()));
    ops::close(&host.own(), held).unwrap();
    for _ in 0..64 {
        host.poll_owned();
        host.serve();
    }
    let own = host.own();
    let mut ctx = &own as &dyn Calls;
    let tree = history::Call(&mut ctx, h).tree().unwrap();
    assert_ne!(tree.head, tree.published, "uncollected phase {phase}");
    assert_eq!(source.bytes(), b"saved before\n");
}

/// The server's Buffer under the first draft.
fn over(host: &Host) -> Rd {
    let ctx = host.own();
    let draft = cell::resolve(&ctx, ROOT, "/self/dev/buffers/0").unwrap();
    let pointer = ops::lookup(&ctx, draft, "over").unwrap();
    decode(&ops::bytes(&ctx, pointer).unwrap()).unwrap()
}

/// Two editors save one Buffer at the same time.
#[test]
fn a_save_waits_for_the_running_save_of_another_client() {
    for framed in [false, true] {
        let (rig, source, host, h) = fixture("save-two", b"before\n");
        let over = over(&host);
        let first = reovim_sdk::encode(&0u64);
        rig.client().call_by_name(over, "start_save", first).unwrap();
        assert!(source.started());
        let _frame = framed.then(|| host.wire().frame_scope());
        edit(&host, h, "mine ");
        let (_, held) = framed_job(&host, h);
        for _ in 0..64 {
            host.poll_owned();
            host.serve();
            assert!(!status(&host, held).done, "{}", status(&host, held).error);
        }
        source.complete(Ok(()));
        until(&host, || source.started());
        source.complete(Ok(()));
        until(&host, || status(&host, held).done);
        assert_eq!(status(&host, held).error, "");
        assert_eq!(source.bytes(), b"mine before\n");
        ops::close(&host.own(), held).unwrap();
    }
}

/// The link is free between two questions, and few are asked.
#[test]
fn a_save_that_waits_leaves_the_link_to_other_requests() {
    let (rig, source, host, h) = fixture("save-pace", b"before\n");
    let over = over(&host);
    let first = reovim_sdk::encode(&0u64);
    rig.client().call_by_name(over, "start_save", first).unwrap();
    edit(&host, h, "mine ");
    let asked = Rc::new(Cell::new(0));
    let count = asked.clone();
    rig.observe(move |op| {
        let start = matches!(op, Op::Call { api, .. }
            if *api == publish::hash());
        count.set(count.get() + u64::from(start));
    });
    let (_, held) = framed_job(&host, h);
    let (began, mut free) = (NOW.get(), 0);
    let end = began + 40 * SAVE_RETRY;
    while NOW.get() < end {
        host.poll_owned();
        host.serve();
        free += u64::from(host.wire().info(ROOT).is_ok());
        assert!(!status(&host, held).done);
        clock();
    }
    let asked = asked.get();
    assert!((20..=41).contains(&asked), "{asked} questions in 40 pauses");
    assert!(free > 4 * asked, "{free} requests between {asked}");
    source.complete(Ok(()));
    until(&host, || source.started());
    source.complete(Ok(()));
    until(&host, || status(&host, held).done);
    assert_eq!(status(&host, held).error, "");
}
