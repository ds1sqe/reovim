//! Real Git fixtures cover attached, detached, native paths and SHA-256.

use alloc::{rc::Rc, vec, vec::Vec};
use reovim_git_api::{repository, result};
use reovim_host::process::Service;
use reovim_kernel_interface::{Calls, Handle, Rights};
use reovim_sdk::ops;
use std::{ffi::OsString, os::unix::ffi::OsStringExt};

use crate::{
    oracle_tests::Fixture,
    provider_tests::{complete, program, repository, suite, suite_with},
};

pub fn commit(fixture: &Fixture) {
    fixture.git(&[
        b"-c",
        b"user.name=Fixture",
        b"-c",
        b"user.email=fixture@example.invalid",
        b"commit",
        b"-qm",
        b"fixture",
    ]);
}

fn status(mut ctx: &dyn Calls, repo: Handle) -> result::Status {
    let work = repository::Call(&mut ctx, repo).status().unwrap();
    let h = ctx.open(work, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "");
    let page = result::Call(&mut ctx, h)
        .status(result::Page { first: 0, count: 256 })
        .unwrap();
    let prefix =
        [b"status ready\nHEAD ".as_slice(), &page.head.reference, b" "]
            .concat();
    assert!(ops::read(ctx, h, 0, 65536).unwrap().starts_with(&prefix));
    ops::close(ctx, h).unwrap();
    page
}

#[test]
fn modified_added_deleted_renamed_binary_and_native_paths() {
    let (rig, fixture) = suite("git-status-cases");
    for (path, bytes) in [
        ("modified", b"old\n".as_slice()),
        ("deleted", b"gone\n"),
        ("before", b"rename\n"),
        ("binary", b"a\0b"),
    ] {
        std::fs::write(fixture.0.join(path), bytes).unwrap();
    }
    fixture.git(&[b"add", b"."]);
    commit(&fixture);
    let commit =
        crate::parse::oid(&fixture.git(&[b"rev-parse", b"HEAD"])[..40])
            .unwrap();
    std::fs::write(fixture.0.join("modified"), b"new\n").unwrap();
    std::fs::write(fixture.0.join("binary"), b"a\0c").unwrap();
    std::fs::remove_file(fixture.0.join("deleted")).unwrap();
    fixture.git(&[b"mv", b"before", b"after"]);
    std::fs::write(fixture.0.join("added"), b"added\n").unwrap();
    fixture.git(&[b"add", b"added"]);
    let native = b"raw-\xff\n file";
    std::fs::write(
        fixture.0.join(OsString::from_vec(native.to_vec())),
        b"raw\n",
    )
    .unwrap();
    std::fs::write(fixture.0.join(".gitignore"), b"ignored\n").unwrap();
    std::fs::write(fixture.0.join("ignored"), b"hidden\n").unwrap();
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let page = status(ctx, rh);
    assert_eq!(page.head.reference, b"refs/heads/main");
    assert_eq!(page.head.commit, commit);
    let expected = [
        (b".gitignore".as_slice(), b'?', b'?', b"".as_slice()),
        (b"added", b'A', b' ', b""),
        (b"after", b'R', b' ', b"before"),
        (b"binary", b' ', b'M', b""),
        (b"deleted", b' ', b'D', b""),
        (b"modified", b' ', b'M', b""),
        (native, b'?', b'?', b""),
    ];
    let actual: Vec<_> = page
        .items
        .iter()
        .map(|entry| {
            (
                entry.path.as_slice(),
                entry.index,
                entry.worktree,
                entry.original.as_slice(),
            )
        })
        .collect();
    assert_eq!(actual, expected);
    fixture.git(&[b"checkout", b"--detach", b"HEAD"]);
    let detached = status(ctx, rh);
    assert_eq!(detached.head.reference, []);
    assert_eq!(detached.head.commit, commit);
    ops::close(ctx, rh).unwrap();
}

#[test]
fn sha256_keeps_full_commit_identity() {
    let (rig, fixture) = suite_with("git-sha256", |fixture| {
        std::fs::remove_dir_all(fixture.0.join(".git")).unwrap();
        fixture.git(&[
            b"init",
            b"--initial-branch=main",
            b"--object-format=sha256",
        ]);
        Rc::new(Service::new(
            "module.git",
            vec![program(fixture, b"/usr/bin/git")],
            None,
        ))
    });
    std::fs::write(fixture.0.join("file"), b"sha256\n").unwrap();
    fixture.git(&[b"add", b"file"]);
    commit(&fixture);
    let oid = fixture.git(&[b"rev-parse", b"HEAD"]);
    let expected = crate::parse::oid(oid.strip_suffix(b"\n").unwrap()).unwrap();
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let page = status(ctx, rh);
    assert_eq!(page.head.commit.algorithm, 2);
    assert_eq!(page.head.commit, expected);
    assert_eq!(page.items, []);
    ops::close(ctx, rh).unwrap();
}

#[test]
fn a_branch_named_detached_keeps_its_explicit_reference() {
    let (rig, fixture) = suite("git-head-marker");
    fixture.git(&[b"symbolic-ref", b"HEAD", b"refs/heads/(detached)"]);
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let unborn = status(ctx, rh);
    assert_eq!(unborn.head.reference, b"refs/heads/(detached)");
    assert_eq!(unborn.head.commit, crate::parse::absent());
    std::fs::write(fixture.0.join("file"), b"head\n").unwrap();
    fixture.git(&[b"add", b"file"]);
    commit(&fixture);
    let attached = status(ctx, rh);
    assert_eq!(attached.head.reference, b"refs/heads/(detached)");
    assert_eq!(attached.head.commit.algorithm, 1);
    fixture.git(&[b"checkout", b"--detach", b"HEAD"]);
    let detached = status(ctx, rh);
    assert_eq!(detached.head.reference, []);
    assert_eq!(detached.head.commit, attached.head.commit);
    ops::close(ctx, rh).unwrap();
}
