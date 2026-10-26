//! Abandoned queries, child handles and pressure release their owners.

use alloc::vec::Vec;
use reovim_git_api::{repository, result};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::{ops, progress};

use crate::provider_tests::{complete, repository, suite};

#[test]
fn unopened_queries_retire_when_the_repository_is_released() {
    let (rig, _fixture) = suite("git-unobserved");
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (repo, rh) = repository(ctx);
    let work = repository::Call(&mut ctx, rh).status().unwrap();
    ops::close(ctx, rh).unwrap();
    assert!(ops::info(ctx, work).is_err());
    assert!(ops::info(ctx, repo).is_err());
    rig.unload("git").unwrap();
    rig.unload("fs").unwrap();
}

#[test]
fn progress_readers_advance_work_without_extending_its_lease() {
    let (rig, fixture) = suite("git-progress");
    std::fs::write(fixture.0.join("file"), b"new\n").unwrap();
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let work = repository::Call(&mut ctx, rh).status().unwrap();
    let h = ctx.open(work, Rights::READ).unwrap();
    let rd = ops::lookup(ctx, work, "progress").unwrap();
    let child = ctx.open(rd, Rights::READ).unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut observed = progress::Progress { done: 0, total: 0 };
    while observed.total == 0 {
        observed =
            reovim_sdk::decode(&ops::read(ctx, child, 0, 16).unwrap()).unwrap();
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(observed.done, observed.total);
    assert_eq!(complete(ctx, h).error, "");
    ops::close(ctx, h).unwrap();
    assert!(ops::read(ctx, child, 0, 16).is_err());
    let _ = ops::close(ctx, child);
    ops::close(ctx, rh).unwrap();
}

#[test]
fn result_admission_recovers_after_last_reader_close() {
    let (rig, _fixture) = suite("git-admission");
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let mut handles = Vec::new();
    for _ in 0..16 {
        let work = repository::Call(&mut ctx, rh).status().unwrap();
        handles.push(ctx.open(work, Rights::READ).unwrap());
    }
    assert_eq!(repository::Call(&mut ctx, rh).status(), Err(Error::NoSpace));
    for h in handles {
        ops::close(ctx, h).unwrap();
    }
    let work = repository::Call(&mut ctx, rh).status().unwrap();
    let h = ctx.open(work, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "");
    let second = ctx.open(work, Rights::READ).unwrap();
    ops::close(ctx, h).unwrap();
    assert_eq!(result::Call(&mut ctx, second).state().unwrap().error, "");
    ops::close(ctx, second).unwrap();
    ops::close(ctx, rh).unwrap();
    rig.unload("git").unwrap();
}
