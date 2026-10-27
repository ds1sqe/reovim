//! Discovery cannot climb above the supplied root or escape its process grant.

use reovim_git_api::{git_open, repository};
use reovim_kernel_interface::{Calls, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::{
    oracle_tests::Fixture,
    provider_tests::{complete, suite},
    status_tests::commit,
};

fn check(mut ctx: &dyn Calls, path: &str, error: &str) {
    let root = cell::resolve(ctx, ROOT, path).unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/git/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let rd = git_open::Call(&mut ctx, h).open(root).unwrap();
    ops::close(ctx, h).unwrap();
    let repo = ctx.open(rd, Rights::READ).unwrap();
    let rd = repository::Call(&mut ctx, repo).status().unwrap();
    let result = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(complete(ctx, result).error, error);
    ops::close(ctx, result).unwrap();
    ops::close(ctx, repo).unwrap();
}

#[test]
fn linked_roots_work_but_subdirectories_bare_and_escapes_refuse() {
    let (rig, fixture) = suite("git-discovery");
    std::fs::write(fixture.0.join("file"), b"old\n").unwrap();
    fixture.git(&[b"add", b"file"]);
    commit(&fixture);
    std::fs::create_dir(fixture.0.join("subdir")).unwrap();
    fixture.git(&[b"worktree", b"add", b"--detach", b"linked", b"HEAD"]);
    fixture.git(&[b"init", b"--bare", b"bare"]);
    let outside = Fixture::new("git-outside");
    outside.git(&[b"init"]);
    std::os::unix::fs::symlink(&outside.0, fixture.0.join("escape")).unwrap();
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    check(ctx, "/module/fs/root", "");
    check(ctx, "/module/fs/root/linked", "");
    check(ctx, "/module/fs/root/subdir", "NotRepository");
    check(ctx, "/module/fs/root/bare", "NotRepository");
    check(ctx, "/module/fs/root/escape", "Denied");
    rig.unload("git").unwrap();
}
