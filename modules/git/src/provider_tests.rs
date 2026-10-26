//! Public Resources over a real Kernel, FS-owned resolver and native Git.

use alloc::{rc::Rc, vec, vec::Vec};
use reovim_git_api::{git_open, repository, result};
use reovim_host::process::{Program, Service};
use reovim_kernel_interface::{
    Calls, Error, Handle, Rd, Rights, process::Processes,
};
use reovim_rig::Rig;
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_text_api::bytes;
use std::{
    os::unix::ffi::OsStrExt,
    time::{Duration, Instant},
};

use crate::oracle_tests::Fixture;

pub fn suite(name: &str) -> (Rig, Fixture) {
    suite_with(name, |fixture| {
        Rc::new(Service::new(
            "module.git",
            vec![program(fixture, b"/usr/bin/git")],
            None,
        ))
    })
}

pub fn suite_with(
    name: &str,
    service: impl FnOnce(&Fixture) -> Rc<dyn Processes>,
) -> (Rig, Fixture) {
    let fixture = Fixture::new(name);
    fixture.git(&[b"init", b"--initial-branch=main"]);
    let rig = Rig::new(name);
    rig.unload("fs").unwrap();
    let (fs, directory) = reovim_module_fs::bound(fixture.0.to_str().unwrap());
    rig.load("fs", fs).unwrap();
    rig.load("git", crate::bound(service(&fixture), directory)).unwrap();
    (rig, fixture)
}

pub fn program(fixture: &Fixture, executable: &[u8]) -> Program {
    Program {
        name: "git".into(),
        executable: executable.to_vec(),
        directories: vec![fixture.0.as_os_str().as_bytes().to_vec()],
        environment: vec![
            (b"GIT_CONFIG_NOSYSTEM".to_vec(), b"1".to_vec()),
            (b"GIT_CONFIG_GLOBAL".to_vec(), b"/dev/null".to_vec()),
        ],
        override_keys: vec![b"GIT_CEILING_DIRECTORIES".to_vec()],
        capture_stdout: true,
        capture_stderr: true,
        deadline_ms: 10000,
    }
}

pub fn repository(mut ctx: &dyn Calls) -> (Rd, Handle) {
    let root = cell::resolve(ctx, ROOT, "/module/fs/root").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/git/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let repo = git_open::Call(&mut ctx, h).open(root).unwrap();
    ops::close(ctx, h).unwrap();
    (repo, ctx.open(repo, Rights::READ).unwrap())
}

pub fn complete(mut ctx: &dyn Calls, h: Handle) -> result::State {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        let state = result::Call(&mut ctx, h).state().unwrap();
        if state.ready {
            return state;
        }
        assert!(Instant::now() < end, "Git result did not complete");
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub fn buffer(mut ctx: &dyn Calls, name: &str) -> (Rd, Handle, u64) {
    let path = alloc::format!("/module/fs/root/{name}");
    let source = cell::resolve(ctx, ROOT, &path).unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/text/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let buffer = reovim_text_api::open::Call(&mut ctx, h).open(source).unwrap();
    ops::close(ctx, h).unwrap();
    let h = ctx.open(buffer, Rights::READ.union(Rights::WRITE)).unwrap();
    let snapshot = bytes::Call(&mut ctx, h).snapshot().unwrap();
    (buffer, h, snapshot.revision)
}

#[test]
fn public_status_pages_and_child_leases_retire_with_the_root() {
    let (rig, fixture) = suite("git-status");
    std::fs::write(fixture.0.join("tracked"), b"old\n").unwrap();
    fixture.git(&[b"add", b"tracked"]);
    std::fs::write(fixture.0.join("untracked"), b"new\n").unwrap();
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (repo, rh) = repository(ctx);
    let work = repository::Call(&mut ctx, rh).status().unwrap();
    let state_rd = ops::lookup(ctx, work, "state").unwrap();
    assert!(matches!(ctx.open(state_rd, Rights::READ), Err(Error::Gone)));
    let h = ctx.open(work, Rights::READ).unwrap();
    let child = ctx.open(state_rd, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "");
    let page = result::Call(&mut ctx, h)
        .status(result::Page { first: 0, count: 256 })
        .unwrap();
    assert_eq!(page.head.reference, b"refs/heads/main");
    assert_eq!(page.head.commit, crate::parse::absent());
    assert_eq!(page.items[0].path, b"tracked");
    assert_eq!((page.items[0].index, page.items[0].worktree), (b'A', b' '));
    assert_eq!(page.items[1].path, b"untracked");
    assert_eq!((page.items[1].index, page.items[1].worktree), (b'?', b'?'));
    assert_eq!(
        result::Call(&mut ctx, h)
            .status(result::Page { first: page.total, count: 1 })
            .unwrap()
            .items,
        [],
    );
    assert_eq!(
        result::Call(&mut ctx, h)
            .status(result::Page { first: page.total + 1, count: 0 }),
        Err(Error::Invalid)
    );
    assert_eq!(
        result::Call(&mut ctx, h).hunks(result::Page { first: 0, count: 1 }),
        Err(Error::Invalid)
    );
    ops::close(ctx, rh).unwrap();
    assert!(ops::info(ctx, repo).is_ok());
    ops::close(ctx, h).unwrap();
    assert!(ops::info(ctx, work).is_err());
    assert!(ops::info(ctx, repo).is_err());
    assert!(ops::read(ctx, child, 0, 64).is_err());
    let _ = ops::close(ctx, child);
}

#[test]
fn public_diff_and_hunks_use_unsaved_bytes_and_keep_completed_pages() {
    let (rig, fixture) = suite("git-unsaved");
    let old = b"top\nkeep\n";
    let new = b"keep\nlast";
    std::fs::write(fixture.0.join("tracked"), old).unwrap();
    fixture.git(&[b"add", b"tracked"]);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, repo) = repository(ctx);
    let (buffer, bh, expected) = buffer(ctx, "tracked");
    let expected = bytes::Call(&mut ctx, bh)
        .replace(bytes::Replace {
            expected,
            edits: vec![bytes::Edit {
                at: 0,
                len: old.len() as u64,
                bytes: new.to_vec(),
            }],
        })
        .unwrap();
    let file = repository::File { path: b"tracked".to_vec(), buffer, expected };
    let diff = repository::Call(&mut ctx, repo).diff(file.clone()).unwrap();
    let dh = ctx.open(diff, Rights::READ).unwrap();
    let state = complete(ctx, dh);
    assert_eq!(state.error, "");
    assert_eq!((state.buffer, state.revision), (buffer, expected));
    let mut patch = Vec::new();
    loop {
        let page = result::Call(&mut ctx, dh)
            .diff(result::Bytes { at: patch.len() as u64, len: 3 })
            .unwrap();
        if page.bytes.is_empty() {
            break;
        }
        patch.extend(page.bytes);
    }
    let hunks = repository::Call(&mut ctx, repo).hunks(file).unwrap();
    let hh = ctx.open(hunks, Rights::READ).unwrap();
    assert_eq!(complete(ctx, hh).error, "");
    let page = result::Call(&mut ctx, hh)
        .hunks(result::Page { first: 0, count: 256 })
        .unwrap();
    assert_eq!((page.items[0].index_line, page.items[0].index_lines), (0, 1));
    assert_eq!((page.items[0].buffer_line, page.items[0].buffer_lines), (0, 0));
    assert_eq!(
        (page.items[1].index_at, page.items[1].buffer_at),
        (old.len() as u64, 5)
    );
    assert_eq!(std::fs::read(fixture.0.join("tracked")).unwrap(), old);
    std::fs::write(fixture.0.join("tracked"), new).unwrap();
    let oracle = fixture.git(&[
        b"diff",
        b"--no-ext-diff",
        b"--no-textconv",
        b"-U0",
        b"--",
        b"tracked",
    ]);
    let oracle: Vec<_> = oracle
        .split_inclusive(|b| *b == b'\n')
        .filter(|line| !line.starts_with(b"index "))
        .flat_map(|line| {
            if line.starts_with(b"@@ ") {
                let end = line
                    .windows(3)
                    .skip(3)
                    .position(|part| part == b" @@")
                    .unwrap()
                    + 6;
                [line[..end].to_vec(), vec![b'\n']].concat()
            } else {
                line.to_vec()
            }
        })
        .collect();
    assert_eq!(patch, oracle);
    bytes::Call(&mut ctx, bh)
        .replace(bytes::Replace {
            expected,
            edits: vec![bytes::Edit {
                at: 0,
                len: 0,
                bytes: b"later\n".to_vec(),
            }],
        })
        .unwrap();
    assert_eq!(
        result::Call(&mut ctx, hh)
            .hunks(result::Page { first: 0, count: 256 })
            .unwrap(),
        page
    );
    for h in [dh, hh, bh, repo] {
        ops::close(ctx, h).unwrap();
    }
}
