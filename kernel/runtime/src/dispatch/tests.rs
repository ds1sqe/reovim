//! Immediate Module Calls open uses the original admitted frame.

use alloc::rc::{Rc, Weak};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Handle, Module, ModuleId, Op, Out,
    Rd, Reply, Rights, Token,
};

use crate::{Heap, Kernel, Limits};

#[derive(Default)]
struct SlowOpen {
    kernel: RefCell<Weak<Kernel>>,
    rd: Cell<Option<Rd>>,
    probe: Cell<Option<Rd>>,
    lower_reentry: bool,
    closed: RefCell<Vec<u64>>,
}

impl Module for SlowOpen {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("value"))?;
        ctx.report(rd, Flags::READ, &[])?;
        self.rd.set(Some(rd));
        let probe = ctx.register(DriverId(0), home, Some("probe"))?;
        ctx.report(probe, Flags::READ, &[])?;
        self.probe.set(Some(probe));
        Ok(())
    }
}

impl Driver for SlowOpen {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        if self.probe.get() == Some(rd) {
            return Reply::ok(11);
        }
        if self.rd.get() != Some(rd) {
            return Reply::err(Error::Gone);
        }
        if self.lower_reentry {
            let kernel = self.kernel.borrow().upgrade().unwrap();
            kernel.state.borrow_mut().limits.reentry = 1;
        }
        Reply::Pending(Token(1))
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
        _: u64,
        _: usize,
    ) -> Reply<Vec<u8>> {
        if cookie != 11 {
            return Reply::err(Error::Invalid);
        }
        let opened = ctx.open(self.rd.get().unwrap(), Rights::READ);
        if let Ok(h) = opened {
            let _ = ctx.submit(Op::Close { h });
        }
        match opened {
            Err(Error::Unsupported) => Reply::ok(b"refused".to_vec()),
            Err(error) => Reply::err(error),
            Ok(_) => Reply::err(Error::Invalid),
        }
    }

    fn close(&self, _: &dyn Calls, cookie: u64) -> Reply<()> {
        self.closed.borrow_mut().push(cookie);
        Reply::ok(())
    }
}

fn fixture(lower_reentry: bool) -> (Rc<Kernel>, Rc<SlowOpen>, ModuleId) {
    let kernel = Rc::new(Kernel::new(|| 1, Heap::default, Limits::default()));
    let slow = Rc::new(SlowOpen { lower_reentry, ..SlowOpen::default() });
    *slow.kernel.borrow_mut() = Rc::downgrade(&kernel);
    let id = kernel.load("slow", slow.clone(), vec![slow.clone()]).unwrap();
    (kernel, slow, id)
}

fn refused_open_retires_late_cookie(
    kernel: &Kernel,
    slow: &SlowOpen,
    id: ModuleId,
) {
    assert_eq!(
        kernel.calls(id).open(slow.rd.get().unwrap(), Rights::READ),
        Err(Error::Unsupported)
    );
    assert_eq!(
        kernel.calls(id).done(Token(1), Ok(Out::Handle(Handle(7)))),
        Err(Error::Invalid)
    );
    assert_eq!(*slow.closed.borrow(), vec![7], "late cookie closed once");
    assert_eq!(kernel.unload("slow"), Ok(()));
}

#[test]
fn final_chain_id_still_abandons_immediate_pending_open() {
    let (kernel, slow, id) = fixture(false);
    kernel.workers.next_chain.set(u64::MAX - 1);
    refused_open_retires_late_cookie(&kernel, &slow, id);
}

#[test]
fn lowered_reentry_during_open_still_abandons_pending_open() {
    let (kernel, slow, id) = fixture(true);
    let caller = kernel.caller_new();
    let open = Op::Open { rd: slow.probe.get().unwrap(), rights: Rights::READ };
    let Reply::Ready(Ok(Out::Handle(h))) = kernel.submit(caller, 1, open)
    else {
        panic!("probe open")
    };
    assert_eq!(
        kernel.submit(caller, 2, Op::Read { h, at: 0, len: 64 }),
        Reply::ok(Out::Bytes(b"refused".to_vec()))
    );
    assert_eq!(kernel.submit(caller, 3, Op::Close { h }), Reply::ok(Out::Unit));
    assert_eq!(
        kernel.calls(id).done(Token(1), Ok(Out::Handle(Handle(7)))),
        Err(Error::Invalid)
    );
    assert_eq!(*slow.closed.borrow(), vec![11, 7]);
    kernel.caller_end(caller);
    assert_eq!(kernel.unload("slow"), Ok(()));
}
