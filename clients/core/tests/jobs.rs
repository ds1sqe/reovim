//! Typed Client jobs preserve pending, failure and close semantics.

use std::{cell::RefCell, rc::Rc};

use reovim_client::{Host, dev, jobs::Work};
use reovim_client_api::{job, jobs};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_rig::Rig;
use reovim_sdk::{cell, ops};

fn host(rig: &Rig) -> Rc<Host> {
    let host = rig.host();
    dev::boot(
        &host,
        Box::new(|_| None),
        reovim_client::Clip::none(),
        "",
        None,
        None,
        "",
    )
    .unwrap();
    host
}

fn start(mut ctx: &dyn Calls) -> Result<Rd, Error> {
    let home = cell::resolve(ctx, Rd(0), "/self/dev/jobs")?;
    let h = ctx.open(home, Rights::WRITE)?;
    let result = jobs::Call(&mut ctx, h).start(jobs::Request {
        producer: "test".into(),
        input: b"input".to_vec(),
    });
    ops::close(ctx, h)?;
    result
}

type Completion = Rc<RefCell<Option<Result<Vec<u8>, Error>>>>;

struct Pending(Completion);

impl Work for Pending {
    fn poll(&mut self) -> Option<Result<Vec<u8>, Error>> {
        self.0.borrow_mut().take()
    }
}

#[test]
fn unbound_client_refuses_jobs_without_inline_work() {
    let rig = Rig::new("jobs-unbound");
    let host = host(&rig);
    assert_eq!(start(&host.own()), Err(Error::Unsupported));
}

#[test]
fn typed_jobs_retain_completed_results_and_retire_on_close() {
    let rig = Rig::new("jobs-complete");
    let host = host(&rig);
    let result = Completion::default();
    let shared = result.clone();
    host.bind_jobs(Box::new(move |name, input| {
        assert_eq!(name, "test");
        assert_eq!(input, b"input");
        Ok(Box::new(Pending(shared.clone())))
    }))
    .unwrap();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let rd = start(ctx).unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    assert!(!job::Call(&mut ctx, h).poll().unwrap().done);
    result.replace(Some(Ok(b"checked".to_vec())));
    let complete = job::Call(&mut ctx, h).poll().unwrap();
    assert!(complete.done && complete.error.is_empty());
    assert_eq!(complete.output, b"checked");
    assert_eq!(job::Call(&mut ctx, h).poll().unwrap(), complete);
    ops::close(ctx, h).unwrap();
    assert!(ops::info(ctx, rd).is_err());
}

#[test]
fn worker_failure_is_not_a_successful_empty_result() {
    let rig = Rig::new("jobs-failed");
    let host = host(&rig);
    host.bind_jobs(Box::new(|_, _| {
        Ok(Box::new(Pending(Rc::new(RefCell::new(Some(Err(Error::Invalid)))))))
    }))
    .unwrap();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let rd = start(ctx).unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let status = job::Call(&mut ctx, h).poll().unwrap();
    assert!(status.done);
    assert_eq!(status.error, "invalid");
    ops::close(ctx, h).unwrap();
}
