//! A quiet Client need not ask the Server for every part of a save.
mod common;

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant};

use common::Server;
use reovim_kernel_interface::{Calls, Rights};
use reovim_sdk::{cell, decode, ops, store, walk::ROOT};
use reovim_text_api::{bytes, open, publish};

#[test]
fn the_server_writes_the_last_page_while_the_client_is_quiet() {
    let server = Server::start("paged-save");
    let path = server.dir.join("file");
    // A sparse file just beyond the eager read limit.
    let end = (64 << 20) + 1;
    File::create(&path).unwrap().set_len(end).unwrap();
    let host = server.host();
    let mut ctx = &host.own() as &dyn Calls;
    let source = cell::resolve(ctx, ROOT, "/module/fs/root/file").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/text/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let buffer = open::Call(&mut ctx, h).open(source).unwrap();
    let h = ctx.open(buffer, Rights::READ | Rights::WRITE).unwrap();
    let expected = bytes::Call(&mut ctx, h).snapshot().unwrap().revision;
    let revision = bytes::Call(&mut ctx, h)
        .replace(bytes::Replace {
            expected,
            edits: vec![bytes::Edit { at: end, len: 0, bytes: vec![42] }],
        })
        .unwrap();
    let job = publish::Call(&mut ctx, h).start_save(revision).unwrap();
    let reader = ctx.open(job, Rights::READ).unwrap();

    // Even a status read would help the writer. Observe only the file.
    let deadline = Instant::now() + Duration::from_secs(10);
    while path.metadata().unwrap().len() == end {
        assert!(Instant::now() < deadline, "no write without a Client read");
        std::thread::yield_now();
    }
    let mut last = [0];
    File::open(path).unwrap().read_exact_at(&mut last, end).unwrap();
    assert_eq!(last, [42]);
    loop {
        let raw = ops::read(ctx, reader, 0, store::STATUS_BYTES).unwrap();
        let status: publish::Status = decode(&raw).unwrap();
        if status.done {
            assert_eq!(status.error, "");
            assert_eq!(status.revision, revision);
            break;
        }
        assert!(Instant::now() < deadline, "missing write result");
    }
}
