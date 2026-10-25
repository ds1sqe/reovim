//! Explicit save jobs through the wire, server and retained client draft.

use std::rc::Rc;

use reovim_client::Host;
use reovim_client_api::buffers;
use reovim_kernel_interface::{Calls, Error, Handle, Rights};
use reovim_rig::{Rig, SaveSource};
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use reovim_text_api::{history, publish, text};

fn fixture(
    name: &str,
    bytes: &[u8],
) -> (Rig, Rc<SaveSource>, Rc<Host>, Handle) {
    let rig = Rig::new(name);
    let source = SaveSource::new(bytes);
    rig.load("controlled", source.booted()).unwrap();
    let host = rig.host();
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
        decode(&ops::read(&ctx, held, 0, 128).unwrap()).unwrap();
    assert!(!before.done);
    assert_eq!(source.bytes(), b"before\n");
    assert_eq!(publish::Call(&mut caller, h).start_save(0), Err(Error::Busy));
    edit(&host, h, "later ");
    source.complete(Ok(()));
    let after: publish::Status =
        decode(&ops::read(&ctx, held, 0, 128).unwrap()).unwrap();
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
        decode(&ops::read(&ctx, held, 0, 128).unwrap()).unwrap();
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
        decode(&ops::read(&ctx, held, 0, 128).unwrap()).unwrap();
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
        decode(&ops::read(&ctx, held, 0, 128).unwrap()).unwrap();
    assert!(status.done && status.error.is_empty());
    assert_eq!(source.bytes(), [b"saved ".as_slice(), &bytes].concat());
    let tree = history::Call(&mut caller, h).tree().unwrap();
    assert_eq!(tree.head, tree.published);
    ops::close(&ctx, held).unwrap();
}
