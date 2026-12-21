//! A quiet Client need not ask the Server for every part of a save.
mod common;

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant};

use common::Server;
use reovim_kernel_interface::{Calls, Rights};
use reovim_sdk::{cell, decode, ops, store, walk::ROOT};
use reovim_text_api::{SAVE_STATUS_BYTES, bytes, open, publish};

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
        let raw = ops::read(ctx, reader, 0, SAVE_STATUS_BYTES).unwrap();
        let status: publish::Status = decode(&raw).unwrap();
        if status.done {
            assert_eq!(status.error, "");
            assert_eq!(status.revision, revision);
            break;
        }
        assert!(Instant::now() < deadline, "missing write result");
    }
}

// Every stage uses the same destination. The next creation proves that
// the previous worker released it, even when the old directory has moved.
fn copy_job(mut ctx: &dyn Calls) -> reovim_kernel_interface::Handle {
    use reovim_fs_api::creation;

    let dir = cell::resolve(ctx, ROOT, "/module/fs/root/out").unwrap();
    let h = ctx.open(dir, Rights::WRITE).unwrap();
    let file = creation::File { name: "copy".into(), length: 6 };
    let job = creation::Call(&mut ctx, h).begin_new(file).unwrap();
    ops::close(ctx, h).unwrap();
    ctx.open(job, Rights::READ | Rights::WRITE).unwrap()
}

fn discard_copy(
    ctx: &dyn Calls,
    server: &Server,
    index: usize,
) -> std::path::PathBuf {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let dir = server.dir.join("out");
    fs::create_dir(&dir).unwrap();
    let h = copy_job(ctx);
    ops::write(ctx, h, 0, b"old".to_vec()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let name = loop {
        if let Some(Ok(entry)) = dir.read_dir().unwrap().next()
            && fs::read(entry.path()).is_ok_and(|bytes| bytes == b"old")
        {
            break entry.file_name();
        }
        assert!(Instant::now() < deadline, "missing stage {index}");
        std::thread::yield_now();
    };
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    ops::close(ctx, h).unwrap();
    let moved = server.dir.join(index.to_string());
    fs::rename(dir, &moved).unwrap();
    moved.join(name)
}

#[test]
fn exceeding_the_cleanup_limit_logs_only_the_oldest_partial_copy() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let server = Server::start("partial-limit");
    let host = server.host();
    let mut ctx = &host.own() as &dyn Calls;
    let copies: Vec<_> =
        (0..=64).map(|i| discard_copy(ctx, &server, i)).collect();
    let first = copies[0].file_name().unwrap().display();
    let message = format!("cleanup limit reached, left partial copy {first}");
    let log = cell::resolve(ctx, ROOT, "/sys/log").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let entries = reovim_sdk::log::parse(&ops::bytes(ctx, log).unwrap());
        if entries.iter().any(|e| e.level == 4 && e.text() == message) {
            break;
        }
        assert!(Instant::now() < deadline, "no warning for {first}");
        std::thread::yield_now();
    }
    for copy in &copies {
        let dir = copy.parent().unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(fs::read(copy).unwrap(), b"old");
    }
    fs::create_dir(server.dir.join("out")).unwrap();
    let h = copy_job(ctx);
    ops::write(ctx, h, 0, b"newest".to_vec()).unwrap();
    store::staged::Call(&mut ctx, h).seal().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status: store::Status =
            decode(&ops::read(ctx, h, 0, store::STATUS_BYTES).unwrap())
                .unwrap();
        if status.done {
            assert_eq!(status.error, "");
            assert_eq!(status.partial, "");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    ops::close(ctx, h).unwrap();
    assert_eq!(server.disk("out/copy"), b"newest");
    assert_eq!(fs::read(&copies[0]).unwrap(), b"old");
    for copy in &copies[1..] {
        assert!(!copy.try_exists().unwrap());
    }
}
