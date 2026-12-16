//! Abandoned queries, child handles and pressure release their owners.

use alloc::vec::Vec;
use reovim_git_api::{git_memory, repository, result};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::{ops, progress};

use crate::provider_tests::{complete, repository, suite};

#[test]
fn memory_reports_reservations_without_holding_a_result_open() {
    let (rig, _fixture) = suite("git-memory");
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let rd = reovim_sdk::cell::resolve(
        ctx,
        reovim_sdk::walk::ROOT,
        "/module/git/memory",
    )
    .unwrap();
    assert!(ops::info(ctx, rd).unwrap().apis.contains(&git_memory::hash()));
    let usage = |calls: &dyn Calls| {
        let bytes = ops::bytes(calls, rd).unwrap();
        let memory: git_memory::Memory = reovim_sdk::decode(&bytes).unwrap();
        (memory.used, memory.limit)
    };
    assert_eq!(usage(ctx), (1 << 20, 64 << 20));
    assert!(ctx.open(rd, Rights::WRITE).is_err());
    let watch = ops::watch(ctx, rd).unwrap();
    let (_, rh) = repository(ctx);
    let (_, cursor) = ops::since(ctx, 0).unwrap();
    let work = repository::Call(&mut ctx, rh).status().unwrap();
    let (events, cursor) = ops::since(ctx, cursor).unwrap();
    let changed = |e: &reovim_kernel_interface::Event| {
        e.rd == rd && e.kind == reovim_kernel_interface::Kind::Modify
    };
    assert!(events.iter().any(changed));
    let reserved = usage(ctx);
    assert_eq!(reserved, ((1 << 20) + (256 << 10), 64 << 20));
    let (events, cursor) = ops::since(ctx, cursor).unwrap();
    assert!(!events.iter().any(changed));
    let h = ctx.open(work, Rights::READ).unwrap();
    ops::close(ctx, h).unwrap();
    let (events, _) = ops::since(ctx, cursor).unwrap();
    assert!(events.iter().any(changed));
    assert_eq!(usage(ctx), (1 << 20, 64 << 20));
    ops::close(ctx, watch).unwrap();
    ops::close(ctx, rh).unwrap();
}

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

struct Gate {
    native: reovim_host::process::Service,
    entered: alloc::rc::Rc<core::cell::Cell<bool>>,
    data: alloc::rc::Rc<core::cell::Cell<bool>>,
}

struct Waiting {
    entered: alloc::rc::Rc<core::cell::Cell<bool>>,
    data: alloc::rc::Rc<core::cell::Cell<bool>>,
}

impl reovim_kernel_interface::process::Processes for Gate {
    fn spawn(
        &self,
        request: reovim_kernel_interface::process::Request,
    ) -> Result<
        alloc::boxed::Box<dyn reovim_kernel_interface::process::Process>,
        reovim_kernel_interface::process::Error,
    > {
        if request.args.iter().any(|arg| arg == b"status") {
            return Ok(alloc::boxed::Box::new(Waiting {
                entered: self.entered.clone(),
                data: self.data.clone(),
            }));
        }
        self.native.spawn(request)
    }
}

impl reovim_kernel_interface::process::Process for Waiting {
    fn write(
        &mut self,
        _: &[u8],
    ) -> Result<bool, reovim_kernel_interface::process::Error> {
        Ok(true)
    }

    fn close_stdin(
        &mut self,
    ) -> Result<bool, reovim_kernel_interface::process::Error> {
        self.entered.set(true);
        Ok(true)
    }

    fn read(
        &mut self,
        _: reovim_kernel_interface::process::Stream,
        _: u32,
    ) -> Result<
        reovim_kernel_interface::process::Read,
        reovim_kernel_interface::process::Error,
    > {
        use reovim_kernel_interface::process::Read;
        Ok(if self.data.replace(false) {
            Read::Data(b"received bytes".to_vec())
        } else {
            Read::Pending
        })
    }

    fn wait(&mut self) -> reovim_kernel_interface::process::Status {
        reovim_kernel_interface::process::Status::Running
    }

    fn cancel(&mut self) {}
}

#[test]
fn unchanged_pending_polls_emit_no_modify_but_new_io_does() {
    use crate::provider_tests::{program, suite_with};
    use alloc::rc::Rc;
    use core::cell::Cell;
    use reovim_host::process::Service;
    use reovim_kernel_interface::Kind;
    let entered = Rc::new(Cell::new(false));
    let data = Rc::new(Cell::new(false));
    let (rig, _fixture) = suite_with("git-pending-events", |fixture| {
        Rc::new(Gate {
            native: Service::new(
                "git",
                alloc::vec![program(fixture, b"/usr/bin/git")],
                None,
            ),
            entered: entered.clone(),
            data: data.clone(),
        })
    });
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let work = repository::Call(&mut ctx, rh).status().unwrap();
    let h = ctx.open(work, Rights::READ).unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !entered.get() {
        assert!(!result::Call(&mut ctx, h).state().unwrap().ready);
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let rd = ops::lookup(ctx, work, "progress").unwrap();
    let watch = ops::watch(ctx, rd).unwrap();
    let ph = ctx.open(rd, Rights::READ).unwrap();
    let before = ops::read(ctx, ph, 0, 16).unwrap();
    let (_, cursor) = ops::since(ctx, 0).unwrap();
    assert!(!result::Call(&mut ctx, h).state().unwrap().ready);
    assert_eq!(ops::read(ctx, ph, 0, 16).unwrap(), before);
    let (events, cursor) = ops::since(ctx, cursor).unwrap();
    assert!(!events.iter().any(|e| e.kind == Kind::Modify));
    data.set(true);
    assert!(!result::Call(&mut ctx, h).state().unwrap().ready);
    let after: progress::Progress =
        reovim_sdk::decode(&ops::read(ctx, ph, 0, 16).unwrap()).unwrap();
    let before: progress::Progress = reovim_sdk::decode(&before).unwrap();
    assert!(after.done > before.done);
    let (events, _) = ops::since(ctx, cursor).unwrap();
    assert!(events.iter().any(|e| e.rd == rd && e.kind == Kind::Modify));
    for handle in [ph, watch, h, rh] {
        ops::close(ctx, handle).unwrap();
    }
}
