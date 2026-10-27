//! Failed/abandoned admission withdraws ownership without losing uncertainty.

use reovim_host::provider;
use reovim_kernel_interface::execution::ServiceFault;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Handle, Module, Op, Out, Rd,
    Reply, Rights,
};
use reovim_kernel_runtime::{Heap, Kernel, Limits, ROOT};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

fn pump(kernel: &Kernel, mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !ready() {
        kernel.poll_workers(16);
        assert!(Instant::now() < until, "no lifecycle progress");
        thread::sleep(Duration::from_micros(100));
    }
}

#[derive(Default)]
struct Probe {
    owner: Mutex<Option<thread::ThreadId>>,
    dropped: Mutex<Option<thread::ThreadId>>,
    stopped: AtomicBool,
    handle: AtomicU64,
}

struct Failed(Arc<Probe>);
impl Module for Failed {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        *self.0.owner.lock().unwrap() = Some(thread::current().id());
        let rd = ctx.register(DriverId(0), home, Some("withdrawn"))?;
        ctx.report(rd, Flags::READ, &[])?;
        let h = ctx.open(ROOT, Rights::READ)?;
        self.0.handle.store(h.0, Ordering::Release);
        Err(Error::NoSpace)
    }
    fn stop(&self) {
        self.0.stopped.store(true, Ordering::Release);
    }
}
impl Driver for Failed {}
impl Drop for Failed {
    fn drop(&mut self) {
        *self.0.dropped.lock().unwrap() = Some(thread::current().id());
    }
}

#[test]
fn failed_start_withdraws_rows_and_handles_and_drops_on_the_owner() {
    let state = Arc::new(Probe::default());
    let record = state.clone();
    let endpoint = provider::owner(move || {
        let module = Rc::new(Failed(record));
        Booted { module: module.clone(), drivers: vec![module] }
    })
    .unwrap();
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let module = kernel.load_provider("fail", 1, endpoint).unwrap();
    pump(&kernel, || kernel.provider_ready(module).is_err());
    pump(&kernel, || state.dropped.lock().unwrap().is_some());
    assert_eq!(kernel.provider_ready(module), Err(Error::NoSpace));
    assert_eq!(kernel.provider_service_fault(module), None);
    assert_eq!(*state.dropped.lock().unwrap(), *state.owner.lock().unwrap());
    assert!(!state.stopped.load(Ordering::Acquire));
    let caller = kernel.caller_new();
    let h = Handle(state.handle.load(Ordering::Acquire));
    assert_ne!(h.0, 0);
    assert_eq!(
        kernel.submit(caller, 1, Op::Read { h, at: 0, len: 8 }),
        Reply::err(Error::Invalid)
    );
    assert_eq!(kernel.unload("fail"), Err(Error::Invalid));
    pump(&kernel, || !kernel.workers_active());
}

#[test]
fn lost_construction_is_retired_but_keeps_an_uncertain_receipt() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let endpoint = provider::owner(move || {
        count.fetch_add(1, Ordering::AcqRel);
        panic!("constructor entered, outcome lost");
    })
    .unwrap();
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let module = kernel.load_provider("lost", 0, endpoint).unwrap();
    pump(&kernel, || kernel.provider_ready(module).is_err());
    pump(&kernel, || !kernel.workers_active());
    for _ in 0..3 {
        assert_eq!(kernel.provider_ready(module), Err(Error::Closed));
        assert_eq!(
            kernel.provider_service_fault(module),
            Some(ServiceFault::ExecutionLost)
        );
    }
    assert_eq!(calls.load(Ordering::Acquire), 1);
    assert_eq!(kernel.unload("lost"), Err(Error::Invalid));
}

thread_local! {
    static CLOCK_KERNEL: RefCell<Weak<Kernel>> = const {
        RefCell::new(Weak::new())
    };
}

fn checked_clock() -> u64 {
    CLOCK_KERNEL.with(|slot| {
        if let Some(kernel) = slot.borrow().upgrade() {
            assert!(
                kernel.core().is_some(),
                "clock called under metadata borrow"
            );
        }
    });
    7
}

struct ClockModule;
impl Module for ClockModule {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("clock"))?;
        ctx.report(rd, Flags::READ, &[])
    }
}
impl Driver for ClockModule {}

#[test]
fn clock_sampling_can_observe_state_without_reentering_a_metadata_borrow() {
    let kernel =
        Rc::new(Kernel::new(checked_clock, Heap::default, Limits::default()));
    CLOCK_KERNEL.with(|slot| *slot.borrow_mut() = Rc::downgrade(&kernel));
    let endpoint = provider::owner(|| {
        let module = Rc::new(ClockModule);
        Booted { module: module.clone(), drivers: vec![module] }
    })
    .unwrap();
    let module = kernel.load_provider("clock", 1, endpoint).unwrap();
    pump(&kernel, || kernel.provider_ready(module).unwrap());
    let caller = kernel.caller_new();
    let Reply::Ready(Ok(Out::Handle(h))) = kernel.submit(
        caller,
        1,
        Op::Open { rd: reovim_kernel_runtime::LOG, rights: Rights::READ },
    ) else {
        panic!("log")
    };
    assert!(matches!(
        kernel.submit(caller, 2, Op::Read { h, at: 1, len: 4096 }),
        Reply::Ready(Ok(Out::Bytes(_)))
    ));
    assert_eq!(kernel.submit(caller, 3, Op::Close { h }), Reply::ok(Out::Unit));
    assert_eq!(kernel.unload("clock"), Ok(()));
    pump(&kernel, || !kernel.workers_active());
    CLOCK_KERNEL.with(|slot| *slot.borrow_mut() = Weak::new());
}
