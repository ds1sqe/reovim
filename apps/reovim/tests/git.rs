//! Public Git work through a real server, with CLI reads of leased results.

mod common;

use std::time::{Duration, Instant};

use common::Server;
use reovim_client::{Carrier, Client, Fault, Host};
use reovim_git_api::{git_open, repository, result};
use reovim_host::{clock, link};
use reovim_kernel_interface::{Calls, Rights};
use reovim_module_text::{bytes, open};
use reovim_sdk::{cell, ops, walk::ROOT};

struct Socket(link::Link);

impl Carrier for Socket {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        link::send(
            &self.0,
            bytes,
            reovim_kernel_interface::wire::MAX_FRAME_BYTES,
        )
        .map_err(|_| Fault::Carrier)?;
        link::recv(&self.0, reovim_kernel_interface::wire::MAX_FRAME_BYTES)
            .map_err(|_| Fault::Carrier)
    }
}

fn ready(mut ctx: &dyn Calls, h: reovim_kernel_interface::Handle) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let state = result::Call(&mut ctx, h).state().unwrap();
        if state.ready {
            assert_eq!(state.error, "");
            break;
        }
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn cli_reads_status_and_hunks_over_an_unsaved_buffer() {
    let server = Server::start("git-smoke");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("/usr/bin/git")
            .current_dir(&server.dir)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        output.stdout
    };
    git(&["init", "--initial-branch=main"]);
    server.file("file", b"old\n");
    git(&["add", "file"]);
    server.file("untracked", b"extra\n");
    let carrier = Socket(link::open(&server.socket).unwrap());
    let client =
        Client::connect(Box::new(carrier), Vec::new(), None, clock::now)
            .unwrap();
    let host = Host::over(client, clock::now);
    let mut ctx = &host.own() as &dyn Calls;
    let root = cell::resolve(ctx, ROOT, "/module/fs/root").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/git/open").unwrap();
    let oh = ctx.open(opener, Rights::WRITE).unwrap();
    let repo = git_open::Call(&mut ctx, oh).open(root).unwrap();
    let rh = ctx.open(repo, Rights::READ).unwrap();
    let status = repository::Call(&mut ctx, rh).status().unwrap();
    let sh = ctx.open(status, Rights::READ).unwrap();
    ready(ctx, sh);
    let shown = server.line(&["cat", &format!("rd:{}", status.0)]);
    assert!(
        shown.starts_with("status ready\nHEAD refs/heads/main \n"),
        "{shown}"
    );
    assert!(shown.contains("A  file\n"), "{shown}");
    assert!(shown.ends_with("?? untracked"), "{shown}");
    let source = cell::resolve(ctx, ROOT, "/module/fs/root/file").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/text/open").unwrap();
    let th = ctx.open(opener, Rights::WRITE).unwrap();
    let buffer = open::Call(&mut ctx, th).open(source).unwrap();
    let bh = ctx.open(buffer, Rights::READ.union(Rights::WRITE)).unwrap();
    let expected = bytes::Call(&mut ctx, bh).snapshot().unwrap().revision;
    let expected = bytes::Call(&mut ctx, bh)
        .replace(bytes::Replace {
            expected,
            edits: vec![bytes::Edit {
                at: 0,
                len: 4,
                bytes: b"unsaved\n".to_vec(),
            }],
        })
        .unwrap();
    let work = repository::Call(&mut ctx, rh)
        .hunks(repository::File { path: b"file".to_vec(), buffer, expected })
        .unwrap();
    let hh = ctx.open(work, Rights::READ).unwrap();
    ready(ctx, hh);
    assert_eq!(server.disk("file"), b"old\n");
    let shown = server.out(&["cat", &format!("rd:{}", work.0)]);
    let patch = shown.strip_prefix("hunks ready\n").unwrap();
    assert_eq!(
        patch,
        concat!(
            "diff --git a/file b/file\n--- a/file\n+++ b/file\n",
            "@@ -1 +1 @@\n-old\n+unsaved\n",
        )
    );
    let hunks = result::Call(&mut ctx, hh)
        .hunks(result::Page { first: 0, count: 256 })
        .unwrap();
    assert_eq!((hunks.items[0].index_len, hunks.items[0].buffer_len), (4, 8));
    for h in [hh, bh, th, sh, rh, oh] {
        ops::close(ctx, h).unwrap();
    }
}

#[test]
fn stage_and_reset_select_only_one_hunk_and_fence_stale_buffers() {
    let server = Server::start("git-actions");
    let git = |args: &[&str]| git_output(&server, args);
    git(&["init", "--initial-branch=main"]);
    server.file("file", b"one\nkeep\nthree\n");
    git(&["add", "file"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=t@example.invalid",
        "commit",
        "-m",
        "base",
    ]);
    let carrier = Socket(link::open(&server.socket).unwrap());
    let client =
        Client::connect(Box::new(carrier), Vec::new(), None, clock::now)
            .unwrap();
    let host = Host::over(client, clock::now);
    let mut ctx = &host.own() as &dyn Calls;
    let root = cell::resolve(ctx, ROOT, "/module/fs/root").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/git/open").unwrap();
    let oh = ctx.open(opener, Rights::WRITE).unwrap();
    let repo = git_open::Call(&mut ctx, oh).open(root).unwrap();
    let rh = ctx.open(repo, Rights::READ.union(Rights::WRITE)).unwrap();
    let source = cell::resolve(ctx, ROOT, "/module/fs/root/file").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/text/open").unwrap();
    let th = ctx.open(opener, Rights::WRITE).unwrap();
    let buffer = open::Call(&mut ctx, th).open(source).unwrap();
    let bh = ctx.open(buffer, Rights::READ.union(Rights::WRITE)).unwrap();
    let expected = bytes::Call(&mut ctx, bh).snapshot().unwrap().revision;
    let expected = bytes::Call(&mut ctx, bh)
        .replace(bytes::Replace {
            expected,
            edits: vec![bytes::Edit {
                at: 0,
                len: 15,
                bytes: b"ONE\nkeep\nTHREE\n".to_vec(),
            }],
        })
        .unwrap();
    let work = repository::Call(&mut ctx, rh)
        .hunks(repository::File { path: b"file".to_vec(), buffer, expected })
        .unwrap();
    let hh = ctx.open(work, Rights::READ).unwrap();
    ready(ctx, hh);
    let hunks = result::Call(&mut ctx, hh)
        .hunks(result::Page { first: 0, count: 256 })
        .unwrap()
        .items;
    assert_eq!(hunks.iter().map(|h| h.buffer_line).collect::<Vec<_>>(), [0, 2]);
    let action = repository::Call(&mut ctx, rh)
        .stage(repository::Hunk { result: work, id: hunks[0].id })
        .unwrap();
    let ah = ctx.open(action, Rights::READ).unwrap();
    ready(ctx, ah);
    assert_eq!(git(&["show", ":file"]), b"ONE\nkeep\nthree\n");
    assert_single_staged_hunk(&git(&[
        "diff",
        "--cached",
        "--no-ext-diff",
        "-U0",
    ]));
    assert_eq!(server.disk("file"), b"one\nkeep\nthree\n");
    let work = repository::Call(&mut ctx, rh)
        .hunks(repository::File { path: b"file".to_vec(), buffer, expected })
        .unwrap();
    let next = ctx.open(work, Rights::READ).unwrap();
    ready(ctx, next);
    let hunk = result::Call(&mut ctx, next)
        .hunks(result::Page { first: 0, count: 1 })
        .unwrap()
        .items
        .remove(0);
    let reset = repository::Call(&mut ctx, rh)
        .reset(repository::Hunk { result: work, id: hunk.id })
        .unwrap();
    let reset = ctx.open(reset, Rights::READ).unwrap();
    ready(ctx, reset);
    let snapshot = bytes::Call(&mut ctx, bh).snapshot().unwrap();
    assert_ne!(snapshot.revision, expected);
    let text = bytes::Call(&mut ctx, bh)
        .read(bytes::Read { expected: snapshot.revision, at: 0, len: 15 })
        .unwrap();
    assert_eq!(text, b"ONE\nkeep\nthree\n");
    assert_eq!(git(&["show", ":file"]), text);
    let stale = repository::Call(&mut ctx, rh)
        .stage(repository::Hunk { result: work, id: hunk.id })
        .unwrap();
    let stale = ctx.open(stale, Rights::READ).unwrap();
    assert_stale(ctx, stale);
    for handle in [stale, reset, next, ah, hh, bh, th, rh, oh] {
        ops::close(ctx, handle).unwrap();
    }
}

fn assert_stale(mut ctx: &dyn Calls, handle: reovim_kernel_interface::Handle) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let outcome = result::Call(&mut ctx, handle).state().unwrap();
        if outcome.ready {
            assert_eq!(outcome.error, "Stale");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn assert_single_staged_hunk(bytes: &[u8]) {
    let patch = core::str::from_utf8(bytes).unwrap();
    assert!(patch.contains("@@ -1 +1 @@\n-one\n+ONE\n"), "{patch}");
    assert!(!patch.contains("THREE"));
}

fn git_output(server: &Server, args: &[&str]) -> Vec<u8> {
    let out = std::process::Command::new("/usr/bin/git")
        .current_dir(&server.dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    out.stdout
}
