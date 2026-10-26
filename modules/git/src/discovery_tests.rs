//! Enclosing discovery, grant ceilings and shared native repository leases.

use crate::{
    job::Job,
    memory::Held,
    oracle_tests::Fixture,
    provider_tests::{buffer, complete, program},
};
use alloc::{collections::BTreeMap, rc::Rc, vec, vec::Vec};
use core::cell::{Cell, RefCell};
use reovim_git_api::{git_open, index, repository};
use reovim_host::process::Service;
use reovim_kernel_interface::{Calls, Rights};
use reovim_rig::Rig;
use reovim_sdk::{cell, ops, walk::ROOT};
use std::{
    os::unix::ffi::OsStrExt,
    time::{Duration, Instant},
};

fn suite(fixture: &Fixture, root: &std::path::Path) -> Rig {
    let rig = Rig::new("enclosing-discovery");
    rig.unload("fs").unwrap();
    let (fs, directory) = reovim_module_fs::bound(root.to_str().unwrap());
    rig.load("fs", fs).unwrap();
    let mut grant = program(fixture, b"/usr/bin/git");
    grant.directories = vec![root.as_os_str().as_bytes().to_vec()];
    let service = Rc::new(Service::new("git", vec![grant], None));
    rig.load(
        "git",
        crate::within(
            service,
            directory,
            Rc::new(index::Unsupported),
            Rc::new(reovim_git_api::checkout::Unsupported),
            root.as_os_str().as_bytes().to_vec(),
        ),
    )
    .unwrap();
    rig
}

#[test]
fn nested_directory_paths_are_relative_to_the_opened_directory() {
    let fixture = Fixture::new("git-enclosing-file");
    fixture.git(&[b"init"]);
    std::fs::create_dir(fixture.0.join("nested")).unwrap();
    std::fs::write(fixture.0.join("nested/file"), b"old\n").unwrap();
    fixture.git(&[b"add", b"nested/file"]);
    std::fs::write(fixture.0.join("nested/file"), b"new\n").unwrap();
    let rig = suite(&fixture, &fixture.0);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let root = cell::resolve(ctx, ROOT, "/module/fs/root/nested").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/git/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let repo = git_open::Call(&mut ctx, h).open(root).unwrap();
    let repo = ctx.open(repo, Rights::READ).unwrap();
    let (buffer, source, expected) = buffer(ctx, "nested/file");
    let work = repository::Call(&mut ctx, repo)
        .diff(repository::File { path: b"file".to_vec(), buffer, expected })
        .unwrap();
    let work = ctx.open(work, Rights::READ).unwrap();
    assert_eq!(complete(ctx, work).error, "");
    let text = ops::whole(ctx, work).unwrap();
    assert!(
        text.windows(b"a/nested/file".len())
            .any(|part| part == b"a/nested/file")
    );
    for handle in [work, source, repo, h] {
        ops::close(ctx, handle).unwrap();
    }
}

#[test]
fn an_inner_filesystem_grant_does_not_discover_its_parent_repository() {
    let fixture = Fixture::new("git-enclosing-ceiling");
    fixture.git(&[b"init"]);
    let inner = fixture.0.join("inner");
    std::fs::create_dir(&inner).unwrap();
    let rig = suite(&fixture, &inner);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, repo) = crate::provider_tests::repository(ctx);
    let result = repository::Call(&mut ctx, repo).status().unwrap();
    let result = ctx.open(result, Rights::READ).unwrap();
    assert_eq!(complete(ctx, result).error, "NotRepository");
    ops::close(ctx, result).unwrap();
    ops::close(ctx, repo).unwrap();
}

#[test]
fn directory_aliases_share_the_same_retained_native_scope() {
    let fixture = Fixture::new("git-shared-scope");
    fixture.git(&[b"init"]);
    std::fs::create_dir(fixture.0.join("nested")).unwrap();
    let service = Rc::new(Service::new(
        "git",
        vec![program(&fixture, b"/usr/bin/git")],
        None,
    ));
    let cache = Rc::new(RefCell::new(BTreeMap::new()));
    let rig = Rig::new("git-scope-owner");
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let mut scopes = Vec::new();
    for root in [&fixture.0, &fixture.0.join("nested")] {
        let mut job = Job::new(
            service.clone(),
            root.as_os_str().as_bytes().to_vec(),
            None,
        )
        .scoped(fixture.0.as_os_str().as_bytes(), cache.clone());
        let mut held = Held::new(Rc::new(Cell::new(1 << 20))).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !job.step(ctx, &mut held).map_err(|failure| failure.name).unwrap()
        {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        scopes.push(job.scope().unwrap());
    }
    assert!(Rc::ptr_eq(&scopes[0], &scopes[1]));
    assert_eq!(scopes[0].root, fixture.0.as_os_str().as_bytes());
}
